use std::path::{Path, PathBuf};

use prism_core::models::ChapterInfo;

#[derive(Debug, Clone)]
pub struct BlurayPlaylist {
    pub mpls_name: String,
    pub clip_paths: Vec<PathBuf>,
    pub total_duration_ms: i64,
    pub chapters: Vec<ChapterInfo>,
}

/// Pure-Rust Blu-ray MPLS (`BDMV/PLAYLIST/*.mpls`) binary parser.
/// Selects the main feature playlist (longest play duration with existing `.m2ts` clips)
/// and extracts real Blu-ray chapter markers from `PlayListMark`.
pub fn parse_bluray_disc(disc_root: &Path) -> Option<BlurayPlaylist> {
    let playlist_dir = disc_root.join("BDMV").join("PLAYLIST");
    let stream_dir = disc_root.join("BDMV").join("STREAM");
    if !playlist_dir.is_dir() || !stream_dir.is_dir() {
        return None;
    }

    let mut best: Option<BlurayPlaylist> = None;

    if let Ok(entries) = std::fs::read_dir(&playlist_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            let is_mpls = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("mpls"))
                .unwrap_or(false);
            if !is_mpls {
                continue;
            }
            let Ok(bytes) = std::fs::read(&p) else {
                continue;
            };
            let mpls_name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("00000.mpls")
                .to_string();

            if let Some(parsed) = parse_mpls_bytes(&bytes, &stream_dir, mpls_name) {
                if parsed.clip_paths.is_empty() {
                    continue;
                }
                let replace = match &best {
                    None => true,
                    Some(cur) => parsed.total_duration_ms > cur.total_duration_ms,
                };
                if replace {
                    best = Some(parsed);
                }
            }
        }
    }

    best
}

pub fn parse_mpls_bytes(
    data: &[u8],
    stream_dir: &Path,
    mpls_name: String,
) -> Option<BlurayPlaylist> {
    if data.len() < 40 {
        return None;
    }
    if &data[0..4] != b"MPLS" {
        return None;
    }

    let playlist_start = read_u32(data, 8)? as usize;
    let marks_start = read_u32(data, 12)? as usize;

    // Parse PlayList section
    if playlist_start + 10 > data.len() {
        return None;
    }
    let play_item_count = read_u16(data, playlist_start + 6)? as usize;
    let mut cursor = playlist_start + 10;

    #[derive(Clone)]
    struct PlayItem {
        clip_path: PathBuf,
        in_time: u32,
        cumulative_start_ms: i64,
    }

    let mut items = Vec::with_capacity(play_item_count);
    let mut total_ms: i64 = 0;

    for _ in 0..play_item_count {
        let item_len = read_u16(data, cursor)? as usize;
        let item_start = cursor + 2;
        if item_start + item_len > data.len() || item_len < 22 {
            break;
        }

        let clip_id = std::str::from_utf8(&data[item_start..item_start + 5])
            .ok()?
            .trim();
        let in_time = read_u32(data, item_start + 12)?;
        let out_time = read_u32(data, item_start + 16)?;
        let dur_ticks = out_time.saturating_sub(in_time) as i64;
        // Blu-ray presentation timestamps run at 45 kHz
        let dur_ms = (dur_ticks * 1000) / 45_000;

        let clip_path = stream_dir.join(format!("{clip_id}.m2ts"));
        items.push(PlayItem {
            clip_path,
            in_time,
            cumulative_start_ms: total_ms,
        });
        total_ms += dur_ms;
        cursor = item_start + item_len;
    }

    // Filter out playlists pointing to missing clips (for real discs)
    let existing_clips: Vec<PathBuf> = items
        .iter()
        .filter(|i| i.clip_path.is_file())
        .map(|i| i.clip_path.clone())
        .collect();

    // Parse PlayListMark section for Blu-ray chapters (mark_type == 1 is Entry Mark / Chapter)
    let mut chapter_starts: Vec<i64> = Vec::new();
    if marks_start > 0 && marks_start + 6 <= data.len() {
        let mark_count = read_u16(data, marks_start + 4)? as usize;
        let mut mcur = marks_start + 6;
        for _ in 0..mark_count {
            if mcur + 14 > data.len() {
                break;
            }
            let mark_type = data[mcur + 1];
            let play_item_ref = read_u16(data, mcur + 2)? as usize;
            let mark_timestamp = read_u32(data, mcur + 4)?;
            if mark_type == 1 {
                if let Some(pi) = items.get(play_item_ref) {
                    let offset_ticks = mark_timestamp.saturating_sub(pi.in_time) as i64;
                    let start_ms = pi.cumulative_start_ms + (offset_ticks * 1000) / 45_000;
                    if start_ms >= 0 && start_ms <= total_ms {
                        chapter_starts.push(start_ms);
                    }
                }
            }
            mcur += 14;
        }
    }

    chapter_starts.sort_unstable();
    chapter_starts.dedup();

    let mut chapters = Vec::with_capacity(chapter_starts.len());
    for (idx, &start_ms) in chapter_starts.iter().enumerate() {
        let end_ms = chapter_starts
            .get(idx + 1)
            .copied()
            .unwrap_or(total_ms);
        chapters.push(ChapterInfo {
            index: idx as i32,
            title: Some(format!("Chapter {}", idx + 1)),
            start_ms,
            end_ms,
        });
    }

    Some(BlurayPlaylist {
        mpls_name,
        clip_paths: existing_clips,
        total_duration_ms: total_ms,
        chapters,
    })
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let slice: [u8; 2] = data.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(slice))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let slice: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(slice))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_mpls_with_chapters() {
        let dir = std::env::temp_dir().join(format!("prism_bd_{}", uuid::Uuid::new_v4()));
        let stream_dir = dir.join("BDMV").join("STREAM");
        std::fs::create_dir_all(&stream_dir).unwrap();
        std::fs::write(stream_dir.join("00001.m2ts"), b"dummy").unwrap();

        // Build minimal valid MPLS0200 with 1 play item (100 seconds) and 2 chapter marks
        let mut buf = vec![0u8; 256];
        buf[0..8].copy_from_slice(b"MPLS0200");
        // playlist_start = 40
        buf[8..12].copy_from_slice(&40u32.to_be_bytes());
        // marks_start = 100
        buf[12..16].copy_from_slice(&100u32.to_be_bytes());

        // PlayList at 40: len(4), reserved(2), play_item_count=1(2), sub_path_count=0(2)
        buf[46..48].copy_from_slice(&1u16.to_be_bytes());
        // PlayItem at 50: item_len=24(2), clip="00001"(5), codec="M2TS"(4), reserved(3), in=45000(4), out=4545000(4)
        buf[50..52].copy_from_slice(&24u16.to_be_bytes());
        buf[52..57].copy_from_slice(b"00001");
        buf[57..61].copy_from_slice(b"M2TS");
        buf[64..68].copy_from_slice(&45_000u32.to_be_bytes()); // 1s
        buf[68..72].copy_from_slice(&4_545_000u32.to_be_bytes()); // 101s -> 100s duration

        // PlayListMark at 100: len(4), mark_count=2(2)
        buf[104..106].copy_from_slice(&2u16.to_be_bytes());
        // Mark 0 at 106: reserved(1), type=1(1), ref=0(2), pts=45000(4) -> 0ms
        buf[107] = 1;
        buf[108..110].copy_from_slice(&0u16.to_be_bytes());
        buf[110..114].copy_from_slice(&45_000u32.to_be_bytes());
        // Mark 1 at 120: type=1, ref=0, pts=2295000 (51s -> 50s offset)
        buf[121] = 1;
        buf[122..124].copy_from_slice(&0u16.to_be_bytes());
        buf[124..128].copy_from_slice(&2_295_000u32.to_be_bytes());

        let parsed = parse_mpls_bytes(&buf, &stream_dir, "00001.mpls".into()).unwrap();
        assert_eq!(parsed.clip_paths.len(), 1);
        assert_eq!(parsed.total_duration_ms, 100_000);
        assert_eq!(parsed.chapters.len(), 2);
        assert_eq!(parsed.chapters[0].start_ms, 0);
        assert_eq!(parsed.chapters[1].start_ms, 50_000);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
