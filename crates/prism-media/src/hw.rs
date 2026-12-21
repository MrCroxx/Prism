use std::path::Path;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tracing::{debug, info, warn};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HwBackend {
    Nvenc,
    Vaapi,
    Qsv,
    VideoToolbox,
    Cpu,
}

impl HwBackend {
    pub fn display_name(&self) -> &'static str {
        match self {
            HwBackend::Nvenc => "NVIDIA NVENC / CUDA",
            HwBackend::Vaapi => "VA-API (Intel / AMD GPU)",
            HwBackend::Qsv => "Intel Quick Sync (QSV)",
            HwBackend::VideoToolbox => "Apple VideoToolbox",
            HwBackend::Cpu => "CPU Software",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HwEncoderCapabilities {
    pub backend: HwBackend,
    pub display_name: String,
    pub available: bool,
    pub device_path: Option<String>,
    pub h264_encode: bool,
    pub hevc_encode: bool,
    pub hevc_10bit: bool,
    pub av1_encode: bool,
    pub hdr_tonemap: bool,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HardwareProfile {
    pub ffmpeg_version: String,
    pub cpu_threads: usize,
    pub requested_mode: String,
    pub active_backend: HwBackend,
    pub active_device: Option<String>,
    pub backends: Vec<HwEncoderCapabilities>,
}

/// Zero-config startup probe: inspects FFmpeg compiled codecs + actually smoke-tests hardware
/// devices (NVIDIA CUDA/NVENC, VA-API /dev/dri/renderD*, VideoToolbox, CPU) so the user never
/// has to manually toggle codec checkboxes.
pub async fn probe_hardware(requested_mode: &str) -> HardwareProfile {
    let cpu_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    let ffmpeg_version = get_ffmpeg_version().await;
    let encoders_list = get_ffmpeg_encoders().await;
    let filters_list = get_ffmpeg_filters().await;

    let mut backends = Vec::new();

    // 1. NVIDIA NVENC / NVDEC / CUDA (first-class reserved support — auto-activates on NVIDIA hosts)
    let nvenc_cap = probe_nvenc(&encoders_list, &filters_list).await;
    backends.push(nvenc_cap);

    // 2. VA-API (/dev/dri/renderD* — works on Intel iGPU/Arc and AMD RDNA/VCN GPUs)
    let vaapi_cap = probe_vaapi(&encoders_list, &filters_list).await;
    backends.push(vaapi_cap);

    // 3. VideoToolbox (macOS)
    #[cfg(target_os = "macos")]
    {
        let vt_cap = probe_videotoolbox(&encoders_list).await;
        backends.push(vt_cap);
    }

    // 4. CPU Software fallback (always available, auto-tuned to thread count)
    let cpu_cap = HwEncoderCapabilities {
        backend: HwBackend::Cpu,
        display_name: HwBackend::Cpu.display_name().to_string(),
        available: encoders_list.contains("libx264"),
        device_path: None,
        h264_encode: encoders_list.contains("libx264"),
        hevc_encode: encoders_list.contains("libx265"),
        hevc_10bit: encoders_list.contains("libx265"),
        av1_encode: encoders_list.contains("libsvtav1"),
        hdr_tonemap: filters_list.contains("tonemap") || filters_list.contains("libplacebo"),
        notes: format!("Auto-tuned software fallback ({cpu_threads} logical CPU threads)"),
    };
    backends.push(cpu_cap);

    let mode_lower = requested_mode.trim().to_lowercase();
    let preferred_order: Vec<HwBackend> = match mode_lower.as_str() {
        "nvenc" | "nvidia" | "cuda" => vec![HwBackend::Nvenc, HwBackend::Cpu],
        "vaapi" => vec![HwBackend::Vaapi, HwBackend::Cpu],
        "qsv" => vec![HwBackend::Qsv, HwBackend::Vaapi, HwBackend::Cpu],
        "cpu" | "software" => vec![HwBackend::Cpu],
        _ => vec![
            HwBackend::Nvenc,
            HwBackend::VideoToolbox,
            HwBackend::Vaapi,
            HwBackend::Qsv,
            HwBackend::Cpu,
        ],
    };

    let mut active_backend = HwBackend::Cpu;
    let mut active_device = None;
    for candidate in preferred_order {
        if let Some(cap) = backends
            .iter()
            .find(|b| b.backend == candidate && b.available && b.h264_encode)
        {
            active_backend = cap.backend;
            active_device = cap.device_path.clone();
            break;
        }
    }

    info!(
        active = ?active_backend,
        device = ?active_device,
        cpu_threads,
        "hardware acceleration auto-probe complete"
    );

    HardwareProfile {
        ffmpeg_version,
        cpu_threads,
        requested_mode: requested_mode.to_string(),
        active_backend,
        active_device,
        backends,
    }
}

async fn probe_nvenc(encoders: &str, filters: &str) -> HwEncoderCapabilities {
    let has_nvenc_compiled = encoders.contains("h264_nvenc");
    let has_nvidia_dev = Path::new("/dev/nvidia0").exists() || Path::new("/dev/nvidiactl").exists();

    if !has_nvenc_compiled {
        return HwEncoderCapabilities {
            backend: HwBackend::Nvenc,
            display_name: HwBackend::Nvenc.display_name().to_string(),
            available: false,
            device_path: None,
            h264_encode: false,
            hevc_encode: false,
            hevc_10bit: false,
            av1_encode: false,
            hdr_tonemap: false,
            notes: "FFmpeg build lacks NVENC support".to_string(),
        };
    }

    if !has_nvidia_dev {
        return HwEncoderCapabilities {
            backend: HwBackend::Nvenc,
            display_name: HwBackend::Nvenc.display_name().to_string(),
            available: false,
            device_path: None,
            h264_encode: false,
            hevc_encode: false,
            hevc_10bit: false,
            av1_encode: false,
            hdr_tonemap: filters.contains("tonemap_cuda"),
            notes: "Ready & reserved — no NVIDIA GPU passed into this environment".to_string(),
        };
    }

    let h264 = smoke_test_ffmpeg(&[
        "-v", "error", "-f", "lavfi", "-i", "color=c=black:s=256x256:d=0.1", "-frames:v", "1",
        "-c:v", "h264_nvenc", "-f", "null", "-",
    ])
    .await;
    let hevc = encoders.contains("hevc_nvenc")
        && smoke_test_ffmpeg(&[
            "-v", "error", "-f", "lavfi", "-i", "color=c=black:s=256x256:d=0.1", "-frames:v", "1",
            "-c:v", "hevc_nvenc", "-f", "null", "-",
        ])
        .await;
    let av1 = encoders.contains("av1_nvenc")
        && smoke_test_ffmpeg(&[
            "-v", "error", "-f", "lavfi", "-i", "color=c=black:s=256x256:d=0.1", "-frames:v", "1",
            "-c:v", "av1_nvenc", "-f", "null", "-",
        ])
        .await;

    HwEncoderCapabilities {
        backend: HwBackend::Nvenc,
        display_name: HwBackend::Nvenc.display_name().to_string(),
        available: h264,
        device_path: Some("/dev/nvidia0".to_string()),
        h264_encode: h264,
        hevc_encode: hevc,
        hevc_10bit: hevc,
        av1_encode: av1,
        hdr_tonemap: filters.contains("tonemap_cuda") || filters.contains("libplacebo"),
        notes: if h264 {
            "Verified NVIDIA NVENC pipeline active".to_string()
        } else {
            "NVIDIA device detected, but NVENC runtime test failed (check driver/toolkit)".to_string()
        },
    }
}

async fn probe_vaapi(encoders: &str, filters: &str) -> HwEncoderCapabilities {
    let device = find_render_node();
    let Some(dev_path) = device else {
        return HwEncoderCapabilities {
            backend: HwBackend::Vaapi,
            display_name: HwBackend::Vaapi.display_name().to_string(),
            available: false,
            device_path: None,
            h264_encode: false,
            hevc_encode: false,
            hevc_10bit: false,
            av1_encode: false,
            hdr_tonemap: false,
            notes: "No /dev/dri/renderD* device available".to_string(),
        };
    };

    if !encoders.contains("h264_vaapi") {
        return HwEncoderCapabilities {
            backend: HwBackend::Vaapi,
            display_name: HwBackend::Vaapi.display_name().to_string(),
            available: false,
            device_path: Some(dev_path),
            h264_encode: false,
            hevc_encode: false,
            hevc_10bit: false,
            av1_encode: false,
            hdr_tonemap: false,
            notes: "FFmpeg lacks VA-API encoders".to_string(),
        };
    }

    let h264 = smoke_test_ffmpeg(&[
        "-v", "error", "-vaapi_device", &dev_path, "-f", "lavfi", "-i",
        "color=c=black:s=256x256:d=0.1", "-vf", "format=nv12,hwupload", "-frames:v", "1",
        "-c:v", "h264_vaapi", "-f", "null", "-",
    ])
    .await;

    let hevc = encoders.contains("hevc_vaapi")
        && smoke_test_ffmpeg(&[
            "-v", "error", "-vaapi_device", &dev_path, "-f", "lavfi", "-i",
            "color=c=black:s=256x256:d=0.1", "-vf", "format=nv12,hwupload", "-frames:v", "1",
            "-c:v", "hevc_vaapi", "-f", "null", "-",
        ])
        .await;

    let av1 = encoders.contains("av1_vaapi")
        && smoke_test_ffmpeg(&[
            "-v", "error", "-vaapi_device", &dev_path, "-f", "lavfi", "-i",
            "color=c=black:s=256x256:d=0.1", "-vf", "format=nv12,hwupload", "-frames:v", "1",
            "-c:v", "av1_vaapi", "-f", "null", "-",
        ])
        .await;

    HwEncoderCapabilities {
        backend: HwBackend::Vaapi,
        display_name: HwBackend::Vaapi.display_name().to_string(),
        available: h264,
        device_path: Some(dev_path.clone()),
        h264_encode: h264,
        hevc_encode: hevc,
        hevc_10bit: hevc,
        av1_encode: av1,
        hdr_tonemap: filters.contains("tonemap_vaapi") || filters.contains("tonemap_opencl"),
        notes: if h264 {
            format!("Verified VA-API hardware pipeline on {dev_path}")
        } else {
            format!("Device {dev_path} found, but VA-API encode smoke test failed (check /dev/dri permissions or mesa/intel drivers)")
        },
    }
}

#[cfg(target_os = "macos")]
async fn probe_videotoolbox(encoders: &str) -> HwEncoderCapabilities {
    let h264 = encoders.contains("h264_videotoolbox")
        && smoke_test_ffmpeg(&[
            "-v", "error", "-f", "lavfi", "-i", "color=c=black:s=256x256:d=0.1", "-frames:v", "1",
            "-c:v", "h264_videotoolbox", "-f", "null", "-",
        ])
        .await;
    let hevc = encoders.contains("hevc_videotoolbox")
        && smoke_test_ffmpeg(&[
            "-v", "error", "-f", "lavfi", "-i", "color=c=black:s=256x256:d=0.1", "-frames:v", "1",
            "-c:v", "hevc_videotoolbox", "-f", "null", "-",
        ])
        .await;
    HwEncoderCapabilities {
        backend: HwBackend::VideoToolbox,
        display_name: HwBackend::VideoToolbox.display_name().to_string(),
        available: h264,
        device_path: None,
        h264_encode: h264,
        hevc_encode: hevc,
        hevc_10bit: hevc,
        av1_encode: false,
        hdr_tonemap: true,
        notes: "Apple VideoToolbox hardware pipeline".to_string(),
    }
}

fn find_render_node() -> Option<String> {
    let Ok(entries) = std::fs::read_dir("/dev/dri") else {
        return None;
    };
    let mut nodes: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("renderD") {
                Some(e.path().to_string_lossy().to_string())
            } else {
                None
            }
        })
        .collect();
    nodes.sort();
    nodes.into_iter().next()
}

async fn smoke_test_ffmpeg(args: &[&str]) -> bool {
    let res = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    match res {
        Ok(status) => {
            debug!(?args, success = status.success(), "ffmpeg hw smoke test");
            status.success()
        }
        Err(e) => {
            warn!(error = %e, "failed to invoke ffmpeg for hw smoke test");
            false
        }
    }
}

async fn get_ffmpeg_version() -> String {
    let out = Command::new("ffmpeg").arg("-version").output().await;
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .next()
            .unwrap_or("unknown")
            .to_string(),
        _ => "ffmpeg not found".to_string(),
    }
}

async fn get_ffmpeg_encoders() -> String {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

async fn get_ffmpeg_filters() -> String {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-filters"])
        .output()
        .await
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}
