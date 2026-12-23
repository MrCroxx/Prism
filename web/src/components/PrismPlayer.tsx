import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import type Hls from "hls.js";
import {
  Activity,
  ArrowLeft,
  AudioLines,
  Bookmark,
  Check,
  Lock,
  Maximize,
  Maximize2,
  Minimize,
  Minimize2,
  Minus,
  Pause,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  RotateCw,
  RotateCwSquare,
  SkipForward,
  Subtitles,
  Sun,
  Unlock,
  Upload,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import {
  api,
  detectClientCapabilities,
  formatDuration,
  isIosDevice,
  isTouchDevice,
} from "@/api/client";
import type {
  MediaItemDetail,
  PlaybackPlanResponse,
  SubtitleTrack,
  TrickplayManifest,
} from "@/api/types";
import {
  DEFAULT_QUALITY_ID,
  formatSourceQualitySummary,
  getAvailableQualityPresets,
  isValidQualityId,
  QUALITY_PRESETS,
  resolveEffectiveQualityId,
  SUBTITLE_STYLE_VERSION,
  usePlayerStore,
  type DrawerTab,
  type LandscapeRotation,
} from "@/stores/playerStore";
import { useI18n, type TranslationKey } from "@/i18n";
import {
  getLocalProgress,
  resolveResumeSeconds,
  saveLocalProgress,
} from "@/utils/watchProgress";
import { SubtitleOverlay } from "./player/SubtitleOverlay";

interface PrismPlayerProps {
  detail: MediaItemDetail;
  onSubtitleUploaded?: () => void;
}

const RATES = [0.5, 0.75, 1, 1.25, 1.5, 2];

interface GestureHud {
  label: string;
  sublabel?: string;
  previewSec?: number;
}

interface LocalPoint {
  x: number;
  y: number;
  width: number;
  height: number;
}

/**
 * Maps viewport client coordinates into the player's local unrotated coordinate space.
 * Ensures taps, double-taps, seek drags, brightness/volume swipes, and timeline scrubbing
 * all work seamlessly when CSS-rotated 90deg or -90deg for portrait-locked landscape mode.
 */
function toLocalPoint(
  clientX: number,
  clientY: number,
  rect: DOMRect,
  rotation: LandscapeRotation
): LocalPoint {
  if (rotation === 90) {
    return {
      x: clientY - rect.top,
      y: rect.right - clientX,
      width: rect.height,
      height: rect.width,
    };
  }
  if (rotation === -90) {
    return {
      x: rect.bottom - clientY,
      y: clientX - rect.left,
      width: rect.height,
      height: rect.width,
    };
  }
  return {
    x: clientX - rect.left,
    y: clientY - rect.top,
    width: rect.width,
    height: rect.height,
  };
}

function isInteractiveTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  return Boolean(target.closest("button, input, select, label, a, [data-player-control]"));
}

function getViewportSize(): { width: number; height: number } {
  if (typeof window === "undefined") return { width: 1280, height: 720 };
  return {
    width: Math.round(window.innerWidth),
    height: Math.round(window.innerHeight),
  };
}

type WebkitFullscreenDocument = Document & {
  webkitFullscreenElement?: Element | null;
  webkitFullscreenEnabled?: boolean;
  webkitExitFullscreen?: () => Promise<void> | void;
};

type WebkitFullscreenElement = HTMLElement & {
  webkitRequestFullscreen?: () => Promise<void> | void;
};

type WebkitVideoElement = HTMLVideoElement & {
  webkitSupportsFullscreen?: boolean;
  webkitDisplayingFullscreen?: boolean;
  webkitEnterFullscreen?: () => void;
  webkitExitFullscreen?: () => void;
};

function getNativeFullscreenElement(): Element | null {
  if (typeof document === "undefined") return null;
  return (
    document.fullscreenElement ??
    (document as WebkitFullscreenDocument).webkitFullscreenElement ??
    null
  );
}

function canRequestContainerFullscreen(el: HTMLElement | null): boolean {
  if (!el || typeof document === "undefined") return false;
  const wkDoc = document as WebkitFullscreenDocument;
  const wk = el as WebkitFullscreenElement;
  if (typeof el.requestFullscreen === "function" && document.fullscreenEnabled !== false) {
    return true;
  }
  if (
    typeof wk.webkitRequestFullscreen === "function" &&
    wkDoc.webkitFullscreenEnabled !== false
  ) {
    return true;
  }
  return false;
}

function canUseWebkitVideoFullscreen(video: HTMLVideoElement | null): boolean {
  if (!video) return false;
  const wk = video as WebkitVideoElement;
  return typeof wk.webkitEnterFullscreen === "function";
}

function needsServerBurnInForNativeFs(codec: string): boolean {
  const c = codec.toLowerCase();
  return (
    c === "ass" ||
    c === "ssa" ||
    c === "sup" ||
    c === "vobsub" ||
    c === "dvd_subtitle" ||
    c === "hdmv_pgs_subtitle" ||
    c === "pgssub" ||
    c.includes("pgs")
  );
}

async function requestContainerFullscreen(el: HTMLElement): Promise<void> {
  if (typeof el.requestFullscreen === "function") {
    await el.requestFullscreen();
    return;
  }
  const wk = el as WebkitFullscreenElement;
  if (typeof wk.webkitRequestFullscreen === "function") {
    await wk.webkitRequestFullscreen();
  }
}

async function exitContainerFullscreen(): Promise<void> {
  if (document.fullscreenElement && typeof document.exitFullscreen === "function") {
    await document.exitFullscreen().catch(() => {});
    return;
  }
  const wkDoc = document as WebkitFullscreenDocument;
  if (wkDoc.webkitFullscreenElement && typeof wkDoc.webkitExitFullscreen === "function") {
    await Promise.resolve(wkDoc.webkitExitFullscreen()).catch(() => {});
  }
}

/**
 * Safari & Mobile-First Custom Web Player:
 * - Direct Play + CMAF fMP4 HLS via hls.js / ManagedMediaSource + native iOS HLS fallback + auto transcode fallback
 * - Portrait-locked Landscape Mode (CSS 90° / -90° rotation + full coordinate & safe-area mapping)
 * - Clean touch gesture engine (tap controls, double-tap ±10s, horizontal scrub + Trickplay, brightness/volume, 2x long-press, lock)
 * - Client-side ASS (jassub WASM), Blu-ray PGS (Canvas RLE), SRT/VTT + Dual Subtitles + Delay Offset + Styling
 */
export function PrismPlayer({ detail, onSubtitleUploaded }: PrismPlayerProps) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const fullscreenRootRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const timelineRef = useRef<HTMLDivElement | null>(null);
  const longPressPillRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const isMountedRef = useRef<boolean>(true);
  const hasProgressReadyRef = useRef<boolean>(false);
  const hlsRef = useRef<Hls | null>(null);
  const activeSessionRef = useRef<string | null>(null);
  const hideTimerRef = useRef<number | null>(null);
  const hudTimerRef = useRef<number | null>(null);
  const waitingTimerRef = useRef<number | null>(null);
  const suppressWaitingUntilRef = useRef<number>(0);
  const lastSavedRef = useRef<number>(0);
  const playbackReqIdRef = useRef<number>(0);
  const autoFallbackRef = useRef<boolean>(false);
  const isCleaningVideoRef = useRef<boolean>(false);
  const pendingResumeSecRef = useRef<number>(0);
  const wantPlayOnReadyRef = useRef<boolean>(false);
  const wasNativeFsRef = useRef<boolean>(false);
  const lastTouchTimeRef = useRef<number>(0);
  const userTouchedSubRef = useRef<boolean>(false);
  const userTouchedQualityRef = useRef<boolean>(false);
  const isSystemVideoFsRef = useRef<boolean>(false);
  const activeBurnSubIdRef = useRef<string | null>(null);
  const nativeTrackRef = useRef<HTMLTrackElement | null>(null);
  const hlsListenersRef = useRef<{
    hls: Hls;
    onManifest: () => void;
    onError: (
      _ev: unknown,
      data: { fatal?: boolean; type?: string; details?: string; response?: { code?: number } }
    ) => void;
  } | null>(null);

  // Touch gesture refs (stored in local rotated-stage coordinates)
  const touchStartRef = useRef<{
    x: number;
    y: number;
    time: number;
    mode: "none" | "seek" | "brightness" | "volume" | "longpress";
    initVal: number;
    longPressTimer: number | null;
    prevRate: number;
  } | null>(null);
  const pendingGestureSeekRef = useRef<number | null>(null);
  const lastTapRef = useRef<{ time: number; x: number } | null>(null);

  const [viewport, setViewport] = useState(getViewportSize);
  const [fsBox, setFsBox] = useState<{ width: number; height: number } | null>(null);
  const [gestureHud, setGestureHud] = useState<GestureHud | null>(null);
  const [hoverTimeSec, setHoverTimeSec] = useState<number | null>(null);
  const [hoverPct, setHoverPct] = useState<number>(0);
  const [scrubTimeSec, setScrubTimeSec] = useState<number | null>(null);
  const [trickplay, setTrickplay] = useState<TrickplayManifest | null>(null);
  const [localSubs, setLocalSubs] = useState<SubtitleTrack[]>(detail.subtitles);
  const [uploadingSub, setUploadingSub] = useState(false);
  const [subDrawerTab, setSubDrawerTab] = useState<"tracks" | "settings">("tracks");
  const [offsetDraft, setOffsetDraft] = useState("0.0");
  const [isOsContainerFs, setIsOsContainerFs] = useState(false);
  const [isSystemVideoFs, setIsSystemVideoFs] = useState(false);
  const [activeBurnSubId, setActiveBurnSubId] = useState<string | null>(null);
  const [supportsSystemFs, setSupportsSystemFs] = useState(true);

  const {
    playing,
    buffering,
    currentTime,
    duration,
    bufferedEnd,
    volume,
    muted,
    brightness,
    playbackRate,
    locked,
    viewportFullscreen,
    landscapeRotation,
    controlsVisible,
    showStats,
    activeDrawer,
    errorMessage,
    plan,
    qualityId,
    selectedAudioIndex,
    primarySubId,
    secondarySubId,
    subtitleOffsetMs,
    subtitleStyle,
    setPlaying,
    setBuffering,
    setTime,
    setVolume,
    setMuted,
    setBrightness,
    setPlaybackRate,
    setLocked,
    setViewportFullscreen,
    setLandscapeRotation,
    setControlsVisible,
    setShowStats,
    setActiveDrawer,
    setErrorMessage,
    setPlan,
    setQualityId,
    setSelectedAudioIndex,
    setPrimarySubId,
    setSecondarySubId,
    setSubtitleOffsetMs,
    setSubtitleStyle,
    resetForNewItem,
  } = usePlayerStore();

  const isIos = isIosDevice();
  const isTouch = isTouchDevice();
  const isPortraitViewport = viewport.height > viewport.width;
  const isCompactMobile = viewport.width < 640;

  // Apply CSS rotation only when fullscreen AND the device viewport is still portrait
  // (e.g. phone portrait orientation lock is ON). If the user physically unlocks and rotates
  // into true landscape, effectiveRotation automatically drops to 0.
  const effectiveRotation: LandscapeRotation =
    viewportFullscreen && isPortraitViewport ? landscapeRotation : 0;

  const item = detail.summary;
  const audioStreams = detail.streams.filter((s) => s.codec_type === "audio");
  const availableQualityPresets = useMemo(
    () => getAvailableQualityPresets(item.width, item.height, detail.bitrate),
    [item.width, item.height, detail.bitrate]
  );
  const effectiveQualityId = resolveEffectiveQualityId(qualityId, availableQualityPresets);
  const sourceQualitySublabel = useMemo(
    () => formatSourceQualitySummary(item.width, item.height, detail.bitrate),
    [item.width, item.height, detail.bitrate]
  );
  const preferredPresetObj = QUALITY_PRESETS.find((q) => q.id === qualityId) ?? null;
  const totalDurationSec =
    (item.duration_ms ? item.duration_ms / 1000 : 0) || duration || 0;
  const startOffsetSecs = plan?.start_offset_secs ?? 0;
  const absoluteTimeSec =
    plan?.play_method === "direct_play"
      ? currentTime
      : Math.min(totalDurationSec || Infinity, startOffsetSecs + currentTime);
  const displayTimeSec = scrubTimeSec ?? absoluteTimeSec;

  // Track viewport size & orientation changes for bulletproof rotated fullscreen sizing
  useEffect(() => {
    const syncViewport = () => setViewport(getViewportSize());
    window.addEventListener("resize", syncViewport);
    window.addEventListener("orientationchange", syncViewport);
    window.visualViewport?.addEventListener("resize", syncViewport);
    return () => {
      window.removeEventListener("resize", syncViewport);
      window.removeEventListener("orientationchange", syncViewport);
      window.visualViewport?.removeEventListener("resize", syncViewport);
    };
  }, []);

  // Custom viewport fullscreen lifecycle:
  // - Pure black backdrop + theme-color so status bar & safe areas blend seamlessly
  // - Measure the actual `inset: 0` (`100dvh`) root via ResizeObserver so controls are never clipped
  //   under Safari's toolbar and automatically expand edge-to-edge when toolbar is hidden / in PWA.
  useEffect(() => {
    if (!viewportFullscreen) {
      setFsBox(null);
      return;
    }

    const html = document.documentElement;
    const themeMeta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]');
    const prevThemeColor = themeMeta?.getAttribute("content") ?? null;

    html.classList.add("prism-fullscreen-active");
    if (themeMeta) themeMeta.setAttribute("content", "#000000");

    const root = fullscreenRootRef.current;
    const measureRoot = () => {
      if (!root) return;
      const rect = root.getBoundingClientRect();
      if (rect.width > 0 && rect.height > 0) {
        setFsBox({ width: Math.round(rect.width), height: Math.round(rect.height) });
      }
    };
    measureRoot();

    const ro =
      root && typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => measureRoot())
        : null;
    if (root && ro) ro.observe(root);
    window.addEventListener("resize", measureRoot);
    window.addEventListener("orientationchange", measureRoot);
    window.visualViewport?.addEventListener("resize", measureRoot);

    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", measureRoot);
      window.removeEventListener("orientationchange", measureRoot);
      window.visualViewport?.removeEventListener("resize", measureRoot);
      html.classList.remove("prism-fullscreen-active");
      if (themeMeta && prevThemeColor !== null) {
        themeMeta.setAttribute("content", prevThemeColor);
      }
    };
  }, [viewportFullscreen]);

  const isSystemFullscreen = isOsContainerFs || isSystemVideoFs;
  const isCustomFullscreen = viewportFullscreen && !isOsContainerFs;

  useEffect(() => {
    setSupportsSystemFs(
      canRequestContainerFullscreen(fullscreenRootRef.current) ||
        canUseWebkitVideoFullscreen(videoRef.current)
    );
  }, [item.id]);

  useEffect(() => {
    const onFsChange = () => {
      const isNativeFs = Boolean(getNativeFullscreenElement());
      setIsOsContainerFs(isNativeFs);
      if (isNativeFs) {
        wasNativeFsRef.current = true;
      } else if (wasNativeFsRef.current) {
        wasNativeFsRef.current = false;
        setViewportFullscreen(false);
        setLandscapeRotation(0);
        try {
          (screen.orientation as unknown as { unlock?: () => void }).unlock?.();
        } catch {
          // optional
        }
      }
    };
    document.addEventListener("fullscreenchange", onFsChange);
    document.addEventListener("webkitfullscreenchange", onFsChange);
    return () => {
      document.removeEventListener("fullscreenchange", onFsChange);
      document.removeEventListener("webkitfullscreenchange", onFsChange);
    };
  }, [setLandscapeRotation, setViewportFullscreen]);

  const clearNativeSubtitleTrack = useCallback((video?: HTMLVideoElement | null) => {
    const track = nativeTrackRef.current;
    if (track) {
      try {
        track.track.mode = "disabled";
      } catch {
        // ignore
      }
      track.remove();
      nativeTrackRef.current = null;
    }
    const v = video ?? videoRef.current;
    if (v) {
      for (let i = 0; i < v.textTracks.length; i++) {
        try {
          v.textTracks[i].mode = "disabled";
        } catch {
          // ignore
        }
      }
    }
  }, []);

  // Sync a single HTTP WebVTT <track> element for iOS/Safari native AVPlayerViewController fullscreen.
  // Text/dual subtitles render natively via `/api/v1/subtitles/{id}?format=vtt&secondary_id=...&offset_ms=...`;
  // when primary is PGS/VobSub/ASS (burned into video by server), only an optional secondary text track is attached.
  const syncNativeSubtitleTrack = useCallback(
    (
      video: HTMLVideoElement,
      primaryTrack: SubtitleTrack | null,
      secondaryTrack: SubtitleTrack | null,
      activePlan: PlaybackPlanResponse | null,
      subOffsetMs: number,
      show: boolean
    ) => {
      if (!show) {
        clearNativeSubtitleTrack(video);
        return;
      }

      const primaryIsBurned = primaryTrack
        ? needsServerBurnInForNativeFs(primaryTrack.codec)
        : false;
      const baseOffset =
        activePlan?.play_method === "direct_play" ? 0 : (activePlan?.start_offset_secs ?? 0);
      const trackOffsetMs = Math.round(-baseOffset * 1000 - subOffsetMs);

      let trackUrl: string | null = null;
      let label = "Subtitles";
      let srclang = "und";

      if (primaryTrack && !primaryIsBurned) {
        const params = new URLSearchParams({
          format: "vtt",
          offset_ms: String(trackOffsetMs),
        });
        if (secondaryTrack && secondaryTrack.id !== primaryTrack.id) {
          params.set("secondary_id", secondaryTrack.id);
        }
        trackUrl = `/api/v1/subtitles/${encodeURIComponent(primaryTrack.id)}?${params.toString()}`;
        label = primaryTrack.title || formatLanguageName(primaryTrack.language) || "Subtitles";
        srclang = (primaryTrack.language || "und").slice(0, 10);
      } else if (primaryIsBurned && secondaryTrack) {
        const params = new URLSearchParams({
          format: "vtt",
          offset_ms: String(trackOffsetMs),
        });
        trackUrl = `/api/v1/subtitles/${encodeURIComponent(secondaryTrack.id)}?${params.toString()}`;
        label = secondaryTrack.title || formatLanguageName(secondaryTrack.language) || "Subtitles";
        srclang = (secondaryTrack.language || "und").slice(0, 10);
      }

      if (!trackUrl) {
        clearNativeSubtitleTrack(video);
        return;
      }

      const existing = nativeTrackRef.current;
      if (existing && existing.parentElement === video && existing.getAttribute("src") === trackUrl) {
        try {
          existing.track.mode = "showing";
        } catch {
          // ignore
        }
        return;
      }

      clearNativeSubtitleTrack(video);
      const track = document.createElement("track");
      track.kind = "subtitles";
      track.label = label;
      track.srclang = srclang;
      track.default = true;
      track.src = trackUrl;
      video.appendChild(track);
      nativeTrackRef.current = track;
      try {
        track.track.mode = "showing";
      } catch {
        // ignore
      }
    },
    [clearNativeSubtitleTrack]
  );

  // Configure non-standard mobile inline playback attributes on <video> (Safari / WeChat / QQ / Android WebViews)
  useEffect(() => {
    const v = videoRef.current;
    if (!v) return;
    v.setAttribute("playsinline", "true");
    v.setAttribute("webkit-playsinline", "true");
    v.setAttribute("x5-playsinline", "true");
    v.setAttribute("x5-video-player-type", "h5-page");
    // Required by iOS 17+ Safari ManagedMediaSource so AirPlay/RemotePlayback doesn't block MSE
    if ("disableRemotePlayback" in v) {
      (v as HTMLVideoElement & { disableRemotePlayback: boolean }).disableRemotePlayback = true;
    }
  }, []);

  useEffect(() => {
    setLocalSubs(detail.subtitles);
    if (userTouchedSubRef.current) return;

    const currentPrimary = usePlayerStore.getState().primarySubId;
    const preferredId = item.progress?.preferred_sub_id ?? null;
    const validPreferred =
      preferredId && detail.subtitles.some((s) => s.id === preferredId) ? preferredId : null;

    if (validPreferred) {
      if (currentPrimary !== validPreferred) {
        setPrimarySubId(validPreferred);
      }
      return;
    }

    const smartSub = pickSmartDefaultSubtitle(detail.subtitles);
    const nextId = smartSub?.id ?? null;
    if (nextId !== currentPrimary) {
      setPrimarySubId(nextId);
    }
  }, [detail.subtitles, item.progress?.preferred_sub_id, setPrimarySubId]);

  const showTransientHud = useCallback((hud: GestureHud, durationMs = 700) => {
    if (hudTimerRef.current) window.clearTimeout(hudTimerRef.current);
    setGestureHud(hud);
    hudTimerRef.current = window.setTimeout(() => {
      setGestureHud(null);
      hudTimerRef.current = null;
    }, durationMs);
  }, []);

  const stopCurrentSession = useCallback(
    (opts?: { video?: HTMLVideoElement | null; forUnmount?: boolean }) => {
      const hls = hlsRef.current;
      if (hls) {
        hlsRef.current = null;
        hlsListenersRef.current = null;
        try {
          hls.stopLoad();
          hls.detachMedia();
        } catch {
          // ignore
        }
        try {
          hls.destroy();
        } catch {
          // ignore
        }
      }
      const video = opts?.video ?? videoRef.current;
      clearNativeSubtitleTrack(video);
      if (video) {
        isCleaningVideoRef.current = true;
        if (opts?.forUnmount) {
          // Silence immediately so Safari/WebKit never leaks buffered audio frames during teardown
          video.muted = true;
        }
        try {
          video.pause();
        } catch {
          // ignore
        }
        try {
          if ("srcObject" in video && video.srcObject) {
            video.srcObject = null;
          }
        } catch {
          // ignore
        }
        video.removeAttribute("src");
        while (video.firstChild) {
          video.removeChild(video.firstChild);
        }
        try {
          video.load();
        } catch {
          // ignore
        }
        if (!opts?.forUnmount) {
          window.setTimeout(() => {
            isCleaningVideoRef.current = false;
          }, 0);
        }
      }
      const sid = activeSessionRef.current;
      if (sid) {
        activeSessionRef.current = null;
        void api.stopSession(sid).catch(() => {});
      }
    },
    [clearNativeSubtitleTrack]
  );

  const scheduleHideControls = useCallback(() => {
    if (hideTimerRef.current) window.clearTimeout(hideTimerRef.current);
    setControlsVisible(true);
    hideTimerRef.current = window.setTimeout(() => {
      if (
        videoRef.current &&
        !videoRef.current.paused &&
        !usePlayerStore.getState().activeDrawer
      ) {
        setControlsVisible(false);
      }
    }, 3200);
  }, [setControlsVisible]);

  const clearWaitingSpinner = useCallback(() => {
    if (waitingTimerRef.current) {
      window.clearTimeout(waitingTimerRef.current);
      waitingTimerRef.current = null;
    }
    setBuffering(false);
  }, [setBuffering]);

  const setLongPressUi = useCallback((active: boolean) => {
    const pill = longPressPillRef.current;
    if (pill) {
      pill.dataset.active = active ? "true" : "false";
    }
  }, []);

  const persistProgress = useCallback(
    (force = false, videoOverride?: HTMLVideoElement | null, overrideAbsSec?: number) => {
      const video = videoOverride ?? videoRef.current;
      const st = usePlayerStore.getState();

      let absSec: number;
      if (overrideAbsSec !== undefined && Number.isFinite(overrideAbsSec)) {
        absSec = Math.max(0, overrideAbsSec);
      } else {
        if (!video || !Number.isFinite(video.currentTime)) return;
        // Never overwrite saved progress before playback plan attaches or initial resume seek completes
        if (!st.plan || pendingResumeSecRef.current > 0) return;
        absSec =
          st.plan.play_method === "direct_play"
            ? video.currentTime
            : (st.plan.start_offset_secs ?? 0) + video.currentTime;
        // Opening a previously watched video and leaving before pressing Play must not wipe progress to 0
        if (!hasProgressReadyRef.current && absSec < 1) return;
      }

      const now = Date.now();
      if (!force && now - lastSavedRef.current < 5000) return;
      lastSavedRef.current = now;

      const durMs = Math.round(
        item.duration_ms ??
          (video && Number.isFinite(video.duration) ? video.duration * 1000 : 0)
      );
      const posMs = Math.max(0, Math.round(absSec * 1000));
      const completed = durMs > 0 && posMs / durMs >= 0.94;
      const updatedAtIso = new Date(now).toISOString();

      // Persist synchronously to localStorage & React Query cache so immediate Back/Forward
      // or re-entry ALWAYS resumes from the exact last timestamp without waiting for network.
      saveLocalProgress(item.id, {
        position_ms: posMs,
        duration_ms: durMs,
        completed,
      });

      qc.setQueryData<MediaItemDetail>(["item", item.id], (prev) => {
        if (!prev) return prev;
        return {
          ...prev,
          summary: {
            ...prev.summary,
            progress: {
              position_ms: posMs,
              duration_ms: durMs,
              completed,
              subtitle_offset_ms: st.subtitleOffsetMs,
              preferred_audio_track: st.selectedAudioIndex,
              preferred_sub_id: st.primarySubId,
              updated_at: updatedAtIso,
            },
          },
        };
      });

      void api
        .saveProgress(item.id, {
          position_ms: posMs,
          duration_ms: durMs,
          completed,
          subtitle_offset_ms: st.subtitleOffsetMs,
          preferred_audio_track: st.selectedAudioIndex,
          preferred_sub_id: st.primarySubId,
        })
        .then(() => {
          if (force) {
            void qc.invalidateQueries({ queryKey: ["continue-watching"] });
            void qc.invalidateQueries({ queryKey: ["browse"] });
          }
        })
        .catch(() => {});
    },
    [item.duration_ms, item.id, qc]
  );

  const persistProgressRef = useRef(persistProgress);
  persistProgressRef.current = persistProgress;

  // Stable ref callback (`[]` deps so React only invokes it on mount & real DOM unmount):
  // React 18/19 sets `videoRef.current = null` BEFORE passive useEffect cleanups run, so tearing
  // down synchronously on detach guarantees paused/muted/cleared `<video>` on Back/Forward navigation.
  const bindVideoRef = useCallback(
    (el: HTMLVideoElement | null) => {
      const prev = videoRef.current;
      if (!el && prev) {
        isMountedRef.current = false;
        playbackReqIdRef.current += 1;
        wantPlayOnReadyRef.current = false;
        persistProgressRef.current(true, prev);
        stopCurrentSession({ video: prev, forUnmount: true });
      }
      if (el) {
        isMountedRef.current = true;
      }
      videoRef.current = el;
    },
    [stopCurrentSession]
  );

  // Also halt playback on Safari/mobile bfcache `pagehide` so background audio never leaks
  useEffect(() => {
    const onPageHide = () => {
      const v = videoRef.current;
      if (v) {
        persistProgress(true, v);
        stopCurrentSession({ video: v, forUnmount: true });
      }
    };
    window.addEventListener("pagehide", onPageHide);
    return () => window.removeEventListener("pagehide", onPageHide);
  }, [persistProgress, stopCurrentSession]);

  const attemptVideoPlay = useCallback(
    (video: HTMLVideoElement, reportError: boolean) => {
      if (!isMountedRef.current || !video.isConnected) return;
      const p = video.play();
      if (!p) return;
      void p.catch((err: unknown) => {
        setBuffering(false);
        setPlaying(false);
        setControlsVisible(true);
        const name = err instanceof DOMException ? err.name : "";
        // Autoplay/gesture-expiry rejections are normal on mobile; let user tap Play instead of showing an error
        if (name === "NotAllowedError" || name === "AbortError") return;
        if (reportError) {
          setErrorMessage(`Playback error: ${String(err)}`);
        }
      });
    },
    [setBuffering, setControlsVisible, setErrorMessage, setPlaying]
  );

  // Negotiate and attach playback stream (Direct Play, CMAF HLS via hls.js / MMS, or native iOS HLS)
  const startPlayback = useCallback(
    async (opts: {
      startSec?: number;
      quality?: string;
      audioIdx?: number | null;
      autoplay?: boolean;
      forceTranscode?: boolean;
      preferNativeHls?: boolean;
      burnSubId?: string | null;
      burnSubOffsetMs?: number | null;
      preserveNativeFs?: boolean;
    }) => {
      const video = videoRef.current;
      if (!video) return;

      const reqId = ++playbackReqIdRef.current;
      const preserveNativeFs = Boolean(opts.preserveNativeFs);
      const prevSessionId = activeSessionRef.current;

      // When swapping to a burn-in HLS stream inside iOS AVPlayerViewController, keep the current
      // <video> element alive until the new manifest is ready so Safari stays in native fullscreen.
      if (!preserveNativeFs) {
        stopCurrentSession();
        activeBurnSubIdRef.current = opts.burnSubId ?? null;
        setActiveBurnSubId(opts.burnSubId ?? null);
        setTime(0, totalDurationSec, 0);
      }

      wantPlayOnReadyRef.current = Boolean(opts.autoplay);
      setBuffering(true);
      setErrorMessage(null);

      const rawQId = opts.quality ?? usePlayerStore.getState().qualityId;
      const effQId = resolveEffectiveQualityId(rawQId, availableQualityPresets);
      const preset =
        availableQualityPresets.find((q) => q.id === effQId) ??
        QUALITY_PRESETS.find((q) => q.id === DEFAULT_QUALITY_ID) ??
        QUALITY_PRESETS[0];
      const audioIdx =
        opts.audioIdx !== undefined
          ? opts.audioIdx
          : usePlayerStore.getState().selectedAudioIndex;
      const caps = {
        ...detectClientCapabilities(),
        max_height: preset.maxHeight,
        max_bitrate_bps: preset.maxBitrateBps,
        audio_stream_index: audioIdx,
        start_time_secs: opts.startSec ?? 0,
        force_transcode: opts.forceTranscode ?? false,
        burn_sub_id: opts.burnSubId ?? null,
        burn_sub_offset_ms: opts.burnSubId ? (opts.burnSubOffsetMs ?? 0) : null,
      };

      try {
        const resp: PlaybackPlanResponse = await api.planPlayback(item.id, caps);
        if (
          !isMountedRef.current ||
          !video.isConnected ||
          reqId !== playbackReqIdRef.current
        ) {
          if (resp.session_id) void api.stopSession(resp.session_id).catch(() => {});
          return;
        }

        activeBurnSubIdRef.current = opts.burnSubId ?? null;
        setActiveBurnSubId(opts.burnSubId ?? null);
        setPlan(resp);
        activeSessionRef.current = resp.session_id;
        if (preserveNativeFs && prevSessionId && prevSessionId !== resp.session_id) {
          void api.stopSession(prevSessionId).catch(() => {});
        }

        if (resp.play_method === "direct_play") {
          const targetStart = opts.startSec ?? 0;
          pendingResumeSecRef.current = targetStart;
          if (targetStart > 0) {
            setTime(targetStart, totalDurationSec, 0);
          }
          video.src = resp.stream_url;
          video.load();
          if (targetStart > 0) {
            const onMeta = () => {
              if (reqId === playbackReqIdRef.current) {
                try {
                  video.currentTime = targetStart;
                } catch {
                  // iOS may defer seek until play()
                }
              }
              video.removeEventListener("loadedmetadata", onMeta);
            };
            video.addEventListener("loadedmetadata", onMeta);
          }
          if (opts.autoplay || wantPlayOnReadyRef.current) {
            attemptVideoPlay(video, false);
          } else {
            setBuffering(false);
          }
          return;
        }

        const requestedStart = opts.startSec ?? 0;
        const rawRelStart = requestedStart - resp.start_offset_secs;
        // When DirectStream snaps to a preceding keyframe (e.g. 4-10s earlier on long-GOP x265),
        // start playback directly at the requested timestamp inside seg_00000.m4s while keeping
        // `resp.start_offset_secs` anchored to the true keyframe so A/V and subtitles stay locked.
        const initialRelStart =
          rawRelStart > 0.15 && rawRelStart < 30 ? rawRelStart : 0;
        if (initialRelStart > 0) {
          setTime(initialRelStart, totalDurationSec, 0);
        }
        pendingResumeSecRef.current = 0;
        const canNativeHls = Boolean(video.canPlayType("application/vnd.apple.mpegurl"));
        const useNativeHlsNow =
          Boolean(opts.preferNativeHls) || (preserveNativeFs && canNativeHls && !hlsRef.current);

        if (!useNativeHlsNow) {
          // Dynamically load hls.js (~500KB) ONLY when actually streaming HLS (Direct Play skips it!)
          const { default: HlsCtor } = await import("hls.js");
          if (
            !isMountedRef.current ||
            !video.isConnected ||
            reqId !== playbackReqIdRef.current
          ) {
            return;
          }

          if (HlsCtor.isSupported()) {
            const mobile = isIos || isTouch;
            let netRetries = 0;
            let mediaRetries = 0;

            const reuseExistingHls = Boolean(preserveNativeFs && hlsRef.current);
            const hls = reuseExistingHls
              ? hlsRef.current!
              : new HlsCtor({
                  preferManagedMediaSource: true,
                  enableWorker: true,
                  lowLatencyMode: false,
                  startPosition: initialRelStart,
                  backBufferLength: 30,
                  maxBufferLength: mobile ? 30 : 45,
                  maxMaxBufferLength: mobile ? 60 : 90,
                  xhrSetup: (xhr) => {
                    xhr.withCredentials = true;
                  },
                });

            if (reuseExistingHls) {
              const prevListeners = hlsListenersRef.current;
              if (prevListeners && prevListeners.hls === hls) {
                hls.off(HlsCtor.Events.MANIFEST_PARSED, prevListeners.onManifest);
                hls.off(HlsCtor.Events.ERROR, prevListeners.onError as never);
              }
              hls.config.startPosition = initialRelStart;
              hls.stopLoad();
            } else {
              hlsRef.current = hls;
            }

            const onManifest = () => {
              if (reqId !== playbackReqIdRef.current) return;
              setBuffering(false);
              if (opts.autoplay || wantPlayOnReadyRef.current) {
                attemptVideoPlay(video, false);
              }
            };

            const onError = (_ev: unknown, data: { fatal?: boolean; type?: string; details?: string; response?: { code?: number } }) => {
              if (reqId !== playbackReqIdRef.current) return;

              // Rolling cache pruned an older segment (HTTP 410 Gone) when user sought far backwards:
              // seamlessly open a fresh seek session at the current target timestamp without downgrading!
              if (data.response?.code === 410) {
                const targetSec = Math.max(0, resp.start_offset_secs + (video.currentTime || 0));
                void startPlayback({
                  startSec: targetSec,
                  quality: rawQId,
                  audioIdx,
                  autoplay: Boolean(opts.autoplay || !video.paused),
                  forceTranscode: opts.forceTranscode,
                  burnSubId: opts.burnSubId,
                  burnSubOffsetMs: opts.burnSubOffsetMs,
                  preserveNativeFs,
                });
                return;
              }

              if (!data.fatal) return;

              if (data.type === HlsCtor.ErrorTypes.NETWORK_ERROR && netRetries < 2) {
                netRetries += 1;
                hls.startLoad();
                return;
              }
              if (data.type === HlsCtor.ErrorTypes.MEDIA_ERROR && mediaRetries < 2) {
                mediaRetries += 1;
                hls.recoverMediaError();
                return;
              }

              // Automatic recovery: if remux failed to decode on mobile, retry with full transcode
              if (
                !autoFallbackRef.current &&
                resp.play_method !== "transcode" &&
                !opts.forceTranscode
              ) {
                autoFallbackRef.current = true;
                void startPlayback({
                  startSec: opts.startSec ?? 0,
                  quality: rawQId,
                  audioIdx,
                  autoplay: Boolean(opts.autoplay || !video.paused),
                  forceTranscode: true,
                  burnSubId: opts.burnSubId,
                  burnSubOffsetMs: opts.burnSubOffsetMs,
                  preserveNativeFs,
                });
                return;
              }

              // Secondary fallback on iOS Safari: try native AVFoundation HLS if ManagedMediaSource failed
              if (isIos && canNativeHls && !opts.preferNativeHls) {
                void startPlayback({
                  startSec: opts.startSec ?? 0,
                  quality: rawQId,
                  audioIdx,
                  autoplay: Boolean(opts.autoplay || !video.paused),
                  forceTranscode: opts.forceTranscode,
                  preferNativeHls: true,
                  burnSubId: opts.burnSubId,
                  burnSubOffsetMs: opts.burnSubOffsetMs,
                  preserveNativeFs,
                });
                return;
              }

              setBuffering(false);
              setErrorMessage(`Playback failed (${data.details}). Try switching quality or retrying.`);
            };

            hlsListenersRef.current = { hls, onManifest, onError };
            hls.on(HlsCtor.Events.MANIFEST_PARSED, onManifest);
            hls.on(HlsCtor.Events.ERROR, onError as never);
            hls.loadSource(resp.stream_url);
            if (!reuseExistingHls) {
              hls.attachMedia(video);
            }
            return;
          }
        }

        if (canNativeHls) {
          pendingResumeSecRef.current = initialRelStart;
          video.src = resp.stream_url;
          if (!preserveNativeFs) {
            video.load();
          }
          if (opts.autoplay || wantPlayOnReadyRef.current) {
            attemptVideoPlay(video, false);
          } else {
            setBuffering(false);
          }
        } else {
          setBuffering(false);
          setErrorMessage("Your browser does not support HLS/MSE playback.");
        }
      } catch (err) {
        if (reqId !== playbackReqIdRef.current) return;
        setBuffering(false);
        setErrorMessage(`Failed to start playback: ${String(err)}`);
      }
    },
    [
      attemptVideoPlay,
      availableQualityPresets,
      isIos,
      isTouch,
      item.id,
      setBuffering,
      setErrorMessage,
      setPlan,
      setTime,
      stopCurrentSession,
      totalDurationSec,
    ]
  );

  const startPlaybackRef = useRef(startPlayback);
  startPlaybackRef.current = startPlayback;

  // Listen for iOS/macOS Safari native <video> fullscreen lifecycle (`webkitbeginfullscreen` / `webkitendfullscreen`)
  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;

    const onBegin = () => {
      isSystemVideoFsRef.current = true;
      setIsSystemVideoFs(true);
    };

    const onEnd = () => {
      isSystemVideoFsRef.current = false;
      setIsSystemVideoFs(false);
      clearNativeSubtitleTrack(video);

      if (activeBurnSubIdRef.current !== null) {
        activeBurnSubIdRef.current = null;
        setActiveBurnSubId(null);
        const st = usePlayerStore.getState();
        const curAbs =
          st.plan?.play_method === "direct_play"
            ? video.currentTime
            : (st.plan?.start_offset_secs ?? 0) + video.currentTime;
        void startPlaybackRef.current({
          startSec: curAbs,
          autoplay: !video.paused,
          burnSubId: null,
        });
      }
    };

    video.addEventListener("webkitbeginfullscreen", onBegin);
    video.addEventListener("webkitendfullscreen", onEnd);
    return () => {
      video.removeEventListener("webkitbeginfullscreen", onBegin);
      video.removeEventListener("webkitendfullscreen", onEnd);
    };
  }, [clearNativeSubtitleTrack, item.id]);

  // Keep native WebVTT <track> updated while inside iOS/Safari native video fullscreen
  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    if (!isSystemVideoFs) {
      clearNativeSubtitleTrack(video);
      return;
    }
    const pri = localSubs.find((s) => s.id === primarySubId) ?? null;
    const sec = localSubs.find((s) => s.id === secondarySubId) ?? null;
    syncNativeSubtitleTrack(video, pri, sec, plan, subtitleOffsetMs, true);
  }, [
    clearNativeSubtitleTrack,
    isSystemVideoFs,
    localSubs,
    plan,
    primarySubId,
    secondarySubId,
    subtitleOffsetMs,
    syncNativeSubtitleTrack,
  ]);

  // Initial load: restore user preferences, smart-select subtitle, start playback, load trickplay
  useEffect(() => {
    const capturedVideo = videoRef.current;
    isMountedRef.current = true;
    hasProgressReadyRef.current = false;
    userTouchedSubRef.current = false;
    userTouchedQualityRef.current = false;
    resetForNewItem();
    autoFallbackRef.current = false;
    isSystemVideoFsRef.current = false;
    setIsSystemVideoFs(false);
    activeBurnSubIdRef.current = null;
    setActiveBurnSubId(null);

    const cachedPrefs = qc.getQueryData<Record<string, unknown>>(["preferences"]);
    const cachedQuality = isValidQualityId(cachedPrefs?.qualityId) ? cachedPrefs.qualityId : null;
    if (cachedQuality && cachedQuality !== usePlayerStore.getState().qualityId) {
      setQualityId(cachedQuality);
    }
    const initialQualityId = cachedQuality ?? usePlayerStore.getState().qualityId;

    const resumeSec = resolveResumeSeconds(
      item.progress,
      getLocalProgress(item.id),
      item.duration_ms
    );

    void api
      .getPreferences()
      .then((prefs) => {
        if (!isMountedRef.current || !prefs) return;
        qc.setQueryData(["preferences"], prefs);
        if (typeof prefs.subtitleStyle === "object" && prefs.subtitleStyle !== null) {
          const saved = { ...(prefs.subtitleStyle as Record<string, unknown>) };
          const savedVer = typeof saved.styleVersion === "number" ? saved.styleVersion : 1;
          // Migrate legacy v1 default `bgOpacity: 0.45` (auto-saved when users tweaked fontSize/margin)
          // to border-only `bgOpacity: 0`, while preserving user's fontSizePx / bottomMarginPx / color.
          if (savedVer < SUBTITLE_STYLE_VERSION && saved.bgOpacity === 0.45) {
            saved.bgOpacity = 0;
            saved.outline = true;
            saved.styleVersion = SUBTITLE_STYLE_VERSION;
            void api.setPreferences({ subtitleStyle: saved }).catch(() => {});
          }
          setSubtitleStyle(saved as Partial<typeof subtitleStyle>);
        }
        if (
          !userTouchedQualityRef.current &&
          isValidQualityId(prefs.qualityId) &&
          prefs.qualityId !== initialQualityId
        ) {
          const prevEff = resolveEffectiveQualityId(initialQualityId, availableQualityPresets);
          const nextEff = resolveEffectiveQualityId(prefs.qualityId, availableQualityPresets);
          setQualityId(prefs.qualityId);
          if (nextEff !== prevEff) {
            const v = videoRef.current;
            const st = usePlayerStore.getState();
            const curAbs =
              v && st.plan
                ? st.plan.play_method === "direct_play"
                  ? v.currentTime
                  : (st.plan.start_offset_secs ?? 0) + v.currentTime
                : resumeSec;
            void startPlayback({
              startSec: curAbs,
              quality: prefs.qualityId,
              audioIdx: st.selectedAudioIndex ?? item.progress?.preferred_audio_track ?? null,
              autoplay: Boolean(wantPlayOnReadyRef.current || (v && !v.paused)),
            });
          }
        }
      })
      .catch(() => {});

    if (item.progress?.subtitle_offset_ms) {
      setSubtitleOffsetMs(item.progress.subtitle_offset_ms);
    }
    if (
      item.progress?.preferred_audio_track !== undefined &&
      item.progress?.preferred_audio_track !== null
    ) {
      setSelectedAudioIndex(item.progress.preferred_audio_track);
    }
    const preferredSubId = item.progress?.preferred_sub_id ?? null;
    const hasValidPreferredSub =
      Boolean(preferredSubId) && detail.subtitles.some((s) => s.id === preferredSubId);
    if (hasValidPreferredSub && preferredSubId) {
      setPrimarySubId(preferredSubId);
    } else if (detail.subtitles.length > 0) {
      const smartSub = pickSmartDefaultSubtitle(detail.subtitles);
      if (smartSub) setPrimarySubId(smartSub.id);
    }

    void startPlayback({
      startSec: resumeSec,
      quality: initialQualityId,
      audioIdx: item.progress?.preferred_audio_track ?? null,
      autoplay: false,
    });

    // Defer trickplay sprite request so initial playback startup gets full disk/network priority
    const trickplayTimer = window.setTimeout(() => {
      void api
        .getTrickplay(item.id)
        .then((m) => setTrickplay(m))
        .catch(() => setTrickplay(null));
    }, 2500);

    return () => {
      window.clearTimeout(trickplayTimer);
      isMountedRef.current = false;
      playbackReqIdRef.current += 1;
      wantPlayOnReadyRef.current = false;
      if (hideTimerRef.current) window.clearTimeout(hideTimerRef.current);
      if (hudTimerRef.current) window.clearTimeout(hudTimerRef.current);
      if (waitingTimerRef.current) window.clearTimeout(waitingTimerRef.current);
      const targetVideo = videoRef.current ?? capturedVideo;
      persistProgress(true, targetVideo);
      stopCurrentSession({ video: targetVideo, forUnmount: true });
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [item.id]);

  // Media Session API (iOS Lock Screen, macOS Control Center, AirPods)
  useEffect(() => {
    if (!("mediaSession" in navigator)) return;
    navigator.mediaSession.metadata = new MediaMetadata({
      title: item.display_title,
      artist: item.year ? `${item.year}` : "Prism",
      artwork: item.has_poster
        ? [{ src: `/api/v1/items/${encodeURIComponent(item.id)}/poster`, sizes: "512x512" }]
        : item.has_thumb
          ? [{ src: `/api/v1/items/${encodeURIComponent(item.id)}/thumb`, sizes: "640x360" }]
          : [],
    });
    navigator.mediaSession.setActionHandler("play", () => {
      if (videoRef.current) attemptVideoPlay(videoRef.current, false);
    });
    navigator.mediaSession.setActionHandler("pause", () => videoRef.current?.pause());
    navigator.mediaSession.setActionHandler("seekbackward", () =>
      seekToAbsolute(absoluteTimeSec - 10)
    );
    navigator.mediaSession.setActionHandler("seekforward", () =>
      seekToAbsolute(absoluteTimeSec + 10)
    );
    return () => {
      try {
        navigator.mediaSession.playbackState = "none";
        navigator.mediaSession.metadata = null;
        navigator.mediaSession.setActionHandler("play", null);
        navigator.mediaSession.setActionHandler("pause", null);
        navigator.mediaSession.setActionHandler("seekbackward", null);
        navigator.mediaSession.setActionHandler("seekforward", null);
      } catch {
        // ignore
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [item.id, item.display_title]);

  const seekToAbsolute = useCallback(
    (targetSec: number) => {
      const video = videoRef.current;
      if (!video) return;
      const clamped = Math.max(0, Math.min(totalDurationSec || Infinity, targetSec));
      hasProgressReadyRef.current = true;

      if (!plan || plan.play_method === "direct_play") {
        pendingResumeSecRef.current = 0;
        video.currentTime = clamped;
        persistProgress(true, video, clamped);
        return;
      }

      const relTarget = clamped - plan.start_offset_secs;
      const hlsBufferedEnd =
        video.buffered.length > 0 ? video.buffered.end(video.buffered.length - 1) : 0;
      const hlsDuration = Number.isFinite(video.duration) ? video.duration : 0;
      const hlsAvailableEnd = Math.max(hlsBufferedEnd, hlsDuration - 1);

      if (relTarget >= 0 && relTarget <= hlsAvailableEnd) {
        video.currentTime = relTarget;
        persistProgress(true, video, clamped);
      } else {
        persistProgress(true, video, clamped);
        void startPlayback({ startSec: clamped, autoplay: !video.paused });
      }
    },
    [persistProgress, plan, startPlayback, totalDurationSec]
  );

  const togglePlay = useCallback(() => {
    const video = videoRef.current;
    if (!video) return;
    if (!usePlayerStore.getState().plan) {
      wantPlayOnReadyRef.current = true;
      setBuffering(true);
      return;
    }
    if (video.paused) {
      wantPlayOnReadyRef.current = true;
      attemptVideoPlay(video, true);
    } else {
      wantPlayOnReadyRef.current = false;
      video.pause();
      persistProgress(true);
    }
    scheduleHideControls();
  }, [attemptVideoPlay, persistProgress, scheduleHideControls, setBuffering]);

  const isLandscapeVideo = useCallback(() => {
    const v = videoRef.current;
    const w = v?.videoWidth || item.width || 16;
    const h = v?.videoHeight || item.height || 9;
    return w >= h * 0.95;
  }, [item.height, item.width]);

  const exitFullscreen = useCallback(async () => {
    const video = videoRef.current as WebkitVideoElement | null;
    if (video?.webkitDisplayingFullscreen) {
      try {
        video.webkitExitFullscreen?.();
      } catch {
        // ignore
      }
    }
    if (getNativeFullscreenElement()) {
      await exitContainerFullscreen();
    }
    try {
      (screen.orientation as unknown as { unlock?: () => void }).unlock?.();
    } catch {
      // optional
    }
    wasNativeFsRef.current = false;
    setIsOsContainerFs(false);
    setViewportFullscreen(false);
    setLandscapeRotation(0);
  }, [setLandscapeRotation, setViewportFullscreen]);

  // Custom Fullscreen (自制全屏):
  // Always uses Prism's full-bleed viewport overlay (and forced 90° CSS landscape on portrait phones)
  // without invoking OS fullscreen APIs, keeping custom controls, gestures, and client-side PGS/ASS/dual subs.
  const enterCustomFullscreen = useCallback(
    async (forceRotateLandscape = false) => {
      if (getNativeFullscreenElement()) {
        wasNativeFsRef.current = false;
        setIsOsContainerFs(false);
        await exitContainerFullscreen();
      }
      const wantLandscape = forceRotateLandscape || isLandscapeVideo();
      setViewportFullscreen(true);
      setLandscapeRotation(isPortraitViewport && wantLandscape ? 90 : 0);
      scheduleHideControls();
    },
    [
      isLandscapeVideo,
      isPortraitViewport,
      scheduleHideControls,
      setLandscapeRotation,
      setViewportFullscreen,
    ]
  );

  const toggleCustomFullscreen = useCallback(async () => {
    if (isCustomFullscreen) {
      await exitFullscreen();
    } else {
      await enterCustomFullscreen(false);
    }
  }, [enterCustomFullscreen, exitFullscreen, isCustomFullscreen]);

  // System Fullscreen (系统全屏):
  // - Desktop / Android / iPadOS / macOS Safari: OS Fullscreen API on the player container so picture,
  //   controls, and ALL subtitles (PGS/VobSub/ASS/SRT/dual) render identically with zero transcode.
  // - iPhone Safari / iOS WebKit: synchronous `video.webkitEnterFullscreen()` (native AVPlayerViewController)
  //   with HTTP WebVTT <track> for text/dual subs and seamless server burn-in HLS for PGS/VobSub/ASS.
  const toggleSystemFullscreen = useCallback(() => {
    const root = fullscreenRootRef.current;
    const video = videoRef.current;

    if (getNativeFullscreenElement()) {
      void exitFullscreen();
      return;
    }

    if (video && (video as WebkitVideoElement).webkitDisplayingFullscreen) {
      try {
        (video as WebkitVideoElement).webkitExitFullscreen?.();
      } catch {
        // ignore
      }
      return;
    }

    if (root && canRequestContainerFullscreen(root)) {
      void (async () => {
        try {
          const wantLandscape = isLandscapeVideo();
          await requestContainerFullscreen(root);
          wasNativeFsRef.current = true;
          setIsOsContainerFs(true);
          setViewportFullscreen(true);
          let lockedLandscape = false;
          if (wantLandscape) {
            try {
              await (
                screen.orientation as unknown as { lock?: (o: string) => Promise<void> }
              ).lock?.("landscape");
              lockedLandscape = true;
            } catch {
              // Portrait-locked phone: CSS 90deg landscape rotation handles it cleanly
            }
          }
          const stillPortrait = window.innerHeight > window.innerWidth;
          setLandscapeRotation(!lockedLandscape && stillPortrait && wantLandscape ? 90 : 0);
          scheduleHideControls();
        } catch {
          await enterCustomFullscreen(false);
        }
      })();
      return;
    }

    if (video && canUseWebkitVideoFullscreen(video)) {
      const st = usePlayerStore.getState();
      const curPrimary = localSubs.find((s) => s.id === st.primarySubId) ?? null;
      const curSecondary = localSubs.find((s) => s.id === st.secondarySubId) ?? null;
      const needBurnIn = curPrimary ? needsServerBurnInForNativeFs(curPrimary.codec) : false;

      if (st.viewportFullscreen) {
        setViewportFullscreen(false);
        setLandscapeRotation(0);
      }

      syncNativeSubtitleTrack(video, curPrimary, curSecondary, st.plan, st.subtitleOffsetMs, true);

      try {
        (video as WebkitVideoElement).webkitEnterFullscreen?.();
      } catch {
        clearNativeSubtitleTrack(video);
        void enterCustomFullscreen(false);
        return;
      }

      if (needBurnIn && curPrimary) {
        const curAbs =
          st.plan?.play_method === "direct_play"
            ? video.currentTime
            : (st.plan?.start_offset_secs ?? 0) + video.currentTime;
        void startPlayback({
          startSec: curAbs,
          autoplay: true,
          burnSubId: curPrimary.id,
          burnSubOffsetMs: st.subtitleOffsetMs,
          preserveNativeFs: true,
        });
      }
      return;
    }

    void enterCustomFullscreen(false);
  }, [
    clearNativeSubtitleTrack,
    enterCustomFullscreen,
    exitFullscreen,
    isLandscapeVideo,
    localSubs,
    scheduleHideControls,
    setLandscapeRotation,
    setViewportFullscreen,
    startPlayback,
    syncNativeSubtitleTrack,
  ]);

  // Dedicated Landscape Mode / Flip button:
  // - When inline on portrait phone: enters rotated landscape custom fullscreen immediately
  // - When already in rotated landscape fullscreen: flips 90° ↔ -90° (notch left vs right)
  const handleLandscapeButton = useCallback(() => {
    if (!viewportFullscreen) {
      void enterCustomFullscreen(true);
      return;
    }
    if (effectiveRotation === 90) {
      setLandscapeRotation(-90);
    } else if (effectiveRotation === -90) {
      setLandscapeRotation(90);
    } else if (isPortraitViewport) {
      setLandscapeRotation(90);
    }
    scheduleHideControls();
  }, [
    effectiveRotation,
    enterCustomFullscreen,
    isPortraitViewport,
    scheduleHideControls,
    setLandscapeRotation,
    viewportFullscreen,
  ]);

  // Desktop MPV-style keyboard shortcuts + Escape to exit viewport/rotated fullscreen
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
      if (e.key === "Escape" && viewportFullscreen) {
        e.preventDefault();
        void exitFullscreen();
      } else if (e.code === "Space" || e.key === "k") {
        e.preventDefault();
        togglePlay();
      } else if (e.key === "ArrowLeft") {
        e.preventDefault();
        seekToAbsolute(absoluteTimeSec - 10);
      } else if (e.key === "ArrowRight") {
        e.preventDefault();
        seekToAbsolute(absoluteTimeSec + 10);
      } else if (e.key === "f") {
        e.preventDefault();
        toggleSystemFullscreen();
      } else if (e.key === "m") {
        e.preventDefault();
        const v = videoRef.current;
        if (v) {
          v.muted = !v.muted;
          setMuted(v.muted);
        }
      } else if (e.key === "i") {
        setShowStats(!showStats);
      } else if (e.key === "[") {
        setSubtitleOffsetMs(subtitleOffsetMs - 100);
      } else if (e.key === "]") {
        setSubtitleOffsetMs(subtitleOffsetMs + 100);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    absoluteTimeSec,
    exitFullscreen,
    seekToAbsolute,
    setMuted,
    setShowStats,
    setSubtitleOffsetMs,
    showStats,
    subtitleOffsetMs,
    toggleSystemFullscreen,
    togglePlay,
    viewportFullscreen,
  ]);

  // ---------------- Mobile Touch Gesture Engine (Rotation-Aware) ----------------
  const onStageTouchStart = (e: React.TouchEvent<HTMLDivElement>) => {
    lastTouchTimeRef.current = Date.now();
    if (activeDrawer || e.touches.length !== 1 || isInteractiveTarget(e.target)) return;

    const rect = stageRef.current?.getBoundingClientRect();
    if (!rect) return;

    if (locked) {
      scheduleHideControls();
      return;
    }

    const touch = e.touches[0];
    const pt = toLocalPoint(touch.clientX, touch.clientY, rect, effectiveRotation);
    const prevRate = videoRef.current?.playbackRate ?? playbackRate;

    const longPressTimer = window.setTimeout(() => {
      const v = videoRef.current;
      if (
        touchStartRef.current &&
        touchStartRef.current.mode === "none" &&
        v &&
        !v.paused &&
        !v.ended
      ) {
        touchStartRef.current.mode = "longpress";
        // Suppress transient audio-clock resync `waiting` ticks and update a pre-mounted GPU pill
        // directly (zero React re-render, zero backdrop-blur video overlay demotion!)
        suppressWaitingUntilRef.current = Date.now() + 500;
        v.playbackRate = 2.0;
        setLongPressUi(true);
      }
    }, 280);

    pendingGestureSeekRef.current = null;
    touchStartRef.current = {
      x: pt.x,
      y: pt.y,
      time: Date.now(),
      mode: "none",
      initVal: absoluteTimeSec,
      longPressTimer,
      prevRate,
    };
  };

  const onStageTouchMove = (e: React.TouchEvent<HTMLDivElement>) => {
    const ts = touchStartRef.current;
    const rect = stageRef.current?.getBoundingClientRect();
    if (!ts || !rect || locked || e.touches.length !== 1) return;

    const touch = e.touches[0];
    const pt = toLocalPoint(touch.clientX, touch.clientY, rect, effectiveRotation);
    const dx = pt.x - ts.x;
    const dy = pt.y - ts.y;

    if (ts.mode === "none" && (Math.abs(dx) > 14 || Math.abs(dy) > 14)) {
      if (ts.longPressTimer) {
        window.clearTimeout(ts.longPressTimer);
        ts.longPressTimer = null;
      }
      if (Math.abs(dx) > Math.abs(dy)) {
        ts.mode = "seek";
        ts.initVal = absoluteTimeSec;
      } else if (ts.x < pt.width / 2) {
        ts.mode = "brightness";
        ts.initVal = brightness;
      } else if (!isIos) {
        // iOS Safari keeps video.volume read-only (hardware buttons only)
        ts.mode = "volume";
        ts.initVal = volume;
      } else {
        ts.mode = "brightness";
        ts.initVal = brightness;
      }
    }

    if (ts.mode === "seek") {
      const deltaSec = (dx / pt.width) * Math.min(240, Math.max(60, totalDurationSec * 0.25));
      const target = Math.max(0, Math.min(totalDurationSec || Infinity, ts.initVal + deltaSec));
      pendingGestureSeekRef.current = target;
      const sign = deltaSec >= 0 ? "+" : "";
      setGestureHud({
        label: formatDuration(target * 1000),
        sublabel: `${sign}${Math.round(deltaSec)}s`,
        previewSec: target,
      });
    } else if (ts.mode === "brightness") {
      const next = Math.max(0.2, Math.min(1, ts.initVal - dy / (pt.height * 0.75)));
      setBrightness(next);
      setGestureHud({ label: t("player.brightnessHud", { pct: Math.round(next * 100) }) });
    } else if (ts.mode === "volume") {
      const next = Math.max(0, Math.min(1, ts.initVal - dy / (pt.height * 0.75)));
      setVolume(next);
      if (videoRef.current) {
        videoRef.current.volume = next;
        videoRef.current.muted = next === 0;
        setMuted(next === 0);
      }
      setGestureHud({ label: t("player.volumeHud", { pct: Math.round(next * 100) }) });
    }
  };

  const finishStageTouch = (cancelled: boolean) => {
    lastTouchTimeRef.current = Date.now();
    const ts = touchStartRef.current;
    touchStartRef.current = null;
    if (!ts) return;

    if (ts.longPressTimer) {
      window.clearTimeout(ts.longPressTimer);
    }

    if (ts.mode === "longpress") {
      suppressWaitingUntilRef.current = Date.now() + 400;
      if (videoRef.current) videoRef.current.playbackRate = ts.prevRate;
      setLongPressUi(false);
      return;
    }

    if (ts.mode === "seek") {
      const target = pendingGestureSeekRef.current;
      pendingGestureSeekRef.current = null;
      setGestureHud(null);
      if (!cancelled && target !== null) {
        seekToAbsolute(target);
      }
      return;
    }

    if (ts.mode === "brightness" || ts.mode === "volume") {
      setGestureHud(null);
      return;
    }

    if (cancelled) return;

    // Single tap toggles controls; double tap left/center/right seeks ±10s or toggles play
    const now = Date.now();
    const rect = stageRef.current?.getBoundingClientRect();
    const localWidth = rect
      ? effectiveRotation === 0
        ? rect.width
        : rect.height
      : 1;

    if (
      lastTapRef.current &&
      now - lastTapRef.current.time < 260 &&
      Math.abs(ts.x - lastTapRef.current.x) < 72
    ) {
      lastTapRef.current = null;
      const relX = ts.x / Math.max(1, localWidth);
      if (relX < 0.35) {
        seekToAbsolute(absoluteTimeSec - 10);
        showTransientHud({ label: "-10s" }, 600);
      } else if (relX > 0.65) {
        seekToAbsolute(absoluteTimeSec + 10);
        showTransientHud({ label: "+10s" }, 600);
      } else {
        togglePlay();
      }
    } else {
      lastTapRef.current = { time: now, x: ts.x };
      if (controlsVisible) {
        setControlsVisible(false);
      } else {
        scheduleHideControls();
      }
    }
  };

  // ---------------- Timeline Pointer Scrubbing (Touch + Mouse + Rotated Mode) ----------------
  const computeTimelineRatio = (clientX: number, clientY: number): number => {
    const bar = timelineRef.current;
    if (!bar) return 0;
    const rect = bar.getBoundingClientRect();
    const pt = toLocalPoint(clientX, clientY, rect, effectiveRotation);
    return Math.max(0, Math.min(1, pt.x / Math.max(1, pt.width)));
  };

  const onTimelinePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    const ratio = computeTimelineRatio(e.clientX, e.clientY);
    const sec = ratio * totalDurationSec;
    setHoverPct(ratio * 100);
    setScrubTimeSec(sec);
    setControlsVisible(true);
  };

  const onTimelinePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const ratio = computeTimelineRatio(e.clientX, e.clientY);
    const sec = ratio * totalDurationSec;
    setHoverPct(ratio * 100);
    if (scrubTimeSec !== null) {
      e.stopPropagation();
      setScrubTimeSec(sec);
    } else if (e.pointerType === "mouse") {
      setHoverTimeSec(sec);
    }
  };

  const onTimelinePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (scrubTimeSec === null) return;
    e.stopPropagation();
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    const target = scrubTimeSec;
    setScrubTimeSec(null);
    seekToAbsolute(target);
    scheduleHideControls();
  };

  const onTimelinePointerCancel = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    setScrubTimeSec(null);
  };

  const toggleDrawer = (tab: DrawerTab) => {
    setActiveDrawer(activeDrawer === tab ? null : tab);
    setControlsVisible(true);
  };

  const saveStylePrefs = (patch: Partial<typeof subtitleStyle>) => {
    const versionedPatch = { ...patch, styleVersion: SUBTITLE_STYLE_VERSION };
    setSubtitleStyle(versionedPatch);
    const merged = { ...usePlayerStore.getState().subtitleStyle, ...versionedPatch };
    const existingPrefs = qc.getQueryData<Record<string, unknown>>(["preferences"]) ?? {};
    qc.setQueryData(["preferences"], { ...existingPrefs, subtitleStyle: merged });
    void api.setPreferences({ subtitleStyle: merged }).catch(() => {});
  };

  const progressPct =
    totalDurationSec > 0 ? Math.min(100, (displayTimeSec / totalDurationSec) * 100) : 0;
  const bufferedAbs =
    plan?.play_method === "direct_play" ? bufferedEnd : startOffsetSecs + bufferedEnd;
  const bufferedPct =
    totalDurationSec > 0 ? Math.min(100, (bufferedAbs / totalDurationSec) * 100) : 0;

  const qualityBadge =
    effectiveQualityId === "auto"
      ? t("player.original")
      : effectiveQualityId.startsWith("4k")
        ? "4K"
        : effectiveQualityId.startsWith("1080p")
          ? "1080P"
          : effectiveQualityId.startsWith("720p")
            ? "720P"
            : effectiveQualityId.startsWith("480p")
              ? "480P"
              : t("player.quality");

  const playMethodBadge =
    plan?.play_method === "direct_play"
      ? "Direct"
      : plan?.play_method === "direct_stream"
        ? "Remux"
        : plan
          ? `Transcode (${plan.decision.hw_backend.toUpperCase()})`
          : "Loading";

  // Rotated stage geometry: measures full-bleed `100lvh` root so video & controls cover edge-to-edge
  const rotatedWidth = fsBox?.height ?? viewport.height;
  const rotatedHeight = fsBox?.width ?? viewport.width;
  const stageStyle: CSSProperties =
    effectiveRotation !== 0
      ? {
          position: "absolute",
          top: "50%",
          left: "50%",
          width: `${rotatedWidth}px`,
          height: `${rotatedHeight}px`,
          transform: `translate(-50%, -50%) rotate(${effectiveRotation}deg)`,
          transformOrigin: "center center",
          WebkitTouchCallout: "none",
          WebkitUserSelect: "none",
        }
      : {
          WebkitTouchCallout: "none",
          WebkitUserSelect: "none",
        };

  // Safe-area padding mapped to visual edges so notch / Dynamic Island / Home Indicator never overlap buttons
  const topBarSafeStyle: CSSProperties | undefined =
    effectiveRotation === 90
      ? {
          paddingLeft: "max(16px, env(safe-area-inset-top, 0px))",
          paddingRight: "max(16px, env(safe-area-inset-bottom, 0px))",
          paddingTop: "max(12px, env(safe-area-inset-right, 0px))",
        }
      : effectiveRotation === -90
        ? {
            paddingLeft: "max(16px, env(safe-area-inset-bottom, 0px))",
            paddingRight: "max(16px, env(safe-area-inset-top, 0px))",
            paddingTop: "max(12px, env(safe-area-inset-left, 0px))",
          }
        : viewportFullscreen
          ? {
              paddingLeft: "max(16px, env(safe-area-inset-left, 0px))",
              paddingRight: "max(16px, env(safe-area-inset-right, 0px))",
              paddingTop: "max(12px, env(safe-area-inset-top, 0px))",
            }
          : undefined;

  const bottomBarSafeStyle: CSSProperties | undefined =
    effectiveRotation === 90
      ? {
          paddingLeft: "max(16px, env(safe-area-inset-top, 0px))",
          paddingRight: "max(16px, env(safe-area-inset-bottom, 0px))",
          paddingBottom: "max(12px, env(safe-area-inset-left, 0px))",
        }
      : effectiveRotation === -90
        ? {
            paddingLeft: "max(16px, env(safe-area-inset-bottom, 0px))",
            paddingRight: "max(16px, env(safe-area-inset-top, 0px))",
            paddingBottom: "max(12px, env(safe-area-inset-right, 0px))",
          }
        : viewportFullscreen
          ? {
              paddingLeft: "max(16px, env(safe-area-inset-left, 0px))",
              paddingRight: "max(16px, env(safe-area-inset-right, 0px))",
              paddingBottom: "max(12px, env(safe-area-inset-bottom, 0px))",
            }
          : undefined;

  useEffect(() => {
    setOffsetDraft((subtitleOffsetMs / 1000).toFixed(1));
  }, [subtitleOffsetMs]);

  const commitOffsetDraft = useCallback(
    (raw: string) => {
      const trimmed = raw.trim().replace(/s$/i, "");
      if (trimmed === "" || trimmed === "-" || trimmed === "+") {
        setOffsetDraft((subtitleOffsetMs / 1000).toFixed(1));
        return;
      }
      const parsedSec = Number(trimmed);
      if (Number.isFinite(parsedSec)) {
        const clampedMs = Math.max(-600_000, Math.min(600_000, Math.round(parsedSec * 1000)));
        setSubtitleOffsetMs(clampedMs);
        setOffsetDraft((clampedMs / 1000).toFixed(1));
      } else {
        setOffsetDraft((subtitleOffsetMs / 1000).toFixed(1));
      }
    },
    [setSubtitleOffsetMs, subtitleOffsetMs]
  );

  const secondaryEligibleSubs = localSubs.filter((s) => {
    if (s.id === primarySubId) return false;
    const c = s.codec.toLowerCase();
    return c !== "sup" && c !== "vobsub" && c !== "dvd_subtitle" && !c.includes("pgs");
  });

  // Use a bottom sheet only when inline on narrow portrait phones (16:9 box is ~215px tall);
  // in fullscreen / landscape / desktop, use a Bilibili-style right-aligned full-height gradient overlay.
  const useMobileBottomSheet = !viewportFullscreen && isCompactMobile;
  const previewTime = scrubTimeSec ?? hoverTimeSec;
  const chromeVisible = !activeDrawer && (controlsVisible || !playing || scrubTimeSec !== null);

  const drawerTitle =
    activeDrawer === "subtitles"
      ? t("player.subtitles")
      : activeDrawer === "audio"
        ? t("player.audio")
        : activeDrawer === "quality"
          ? t("player.quality")
          : activeDrawer === "chapters"
            ? t("player.chapters")
            : "";

  const drawerContent = activeDrawer && (
    <div
      className="flex-1 space-y-4 overflow-y-auto px-4 pb-5 pt-2"
      style={{ WebkitOverflowScrolling: "touch" }}
    >
      {activeDrawer === "quality" && (
        <div className="space-y-3">
          <div className="divide-y divide-white/8 overflow-hidden rounded-xl border border-white/10 bg-white/[0.04]">
            {availableQualityPresets.map((q) => {
              const active = effectiveQualityId === q.id;
              const displayLabel = q.id === "auto" ? t("player.original") : q.label;
              const displaySublabel =
                q.id === "auto"
                  ? sourceQualitySublabel ?? t("player.uncapped")
                  : q.sublabel;
              return (
                <button
                  key={q.id}
                  type="button"
                  onClick={() => {
                    const prevEffective = effectiveQualityId;
                    userTouchedQualityRef.current = true;
                    setQualityId(q.id);
                    const existingPrefs =
                      qc.getQueryData<Record<string, unknown>>(["preferences"]) ?? {};
                    qc.setQueryData(["preferences"], { ...existingPrefs, qualityId: q.id });
                    void api.setPreferences({ qualityId: q.id }).catch(() => {});
                    setActiveDrawer(null);
                    if (q.id !== prevEffective) {
                      void startPlayback({
                        startSec: absoluteTimeSec,
                        quality: q.id,
                        autoplay: playing,
                      });
                    }
                  }}
                  className={`flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition ${
                    active
                      ? "bg-indigo-500/20 font-medium text-white"
                      : "text-zinc-200 hover:bg-white/[0.06]"
                  }`}
                >
                  <span className="flex min-w-0 items-baseline gap-2 truncate">
                    <span className="truncate">{displayLabel}</span>
                    {displaySublabel && (
                      <span className="text-[10px] font-normal tabular-nums text-zinc-400">
                        {displaySublabel}
                      </span>
                    )}
                  </span>
                  <span className="flex h-4 w-4 shrink-0 items-center justify-center">
                    {active && <Check className="h-3.5 w-3.5 text-indigo-300" />}
                  </span>
                </button>
              );
            })}
          </div>

          {qualityId !== "auto" && effectiveQualityId === "auto" && preferredPresetObj && (
            <div className="flex items-center justify-between gap-2 rounded-xl border border-white/10 bg-white/[0.03] px-3 py-2 text-[11px] text-zinc-400">
              <span className="leading-snug">
                {t("player.qualityCeilingHint", { limit: preferredPresetObj.label })}
              </span>
              <button
                type="button"
                onClick={() => {
                  userTouchedQualityRef.current = true;
                  setQualityId("auto");
                  const existingPrefs =
                    qc.getQueryData<Record<string, unknown>>(["preferences"]) ?? {};
                  qc.setQueryData(["preferences"], { ...existingPrefs, qualityId: "auto" });
                  void api.setPreferences({ qualityId: "auto" }).catch(() => {});
                }}
                className="shrink-0 rounded-md bg-white/10 px-2 py-1 text-[10px] font-medium text-indigo-200 transition hover:bg-white/18 hover:text-white"
              >
                {t("player.switchToUnlimited")}
              </button>
            </div>
          )}
        </div>
      )}

      {activeDrawer === "audio" && (
        <div className="divide-y divide-white/8 overflow-hidden rounded-xl border border-white/10 bg-white/[0.04]">
          {audioStreams.map((a) => {
            const active =
              selectedAudioIndex === a.index ||
              (selectedAudioIndex === null && plan?.decision.selected_audio_stream === a.index);
            return (
              <button
                key={a.index}
                type="button"
                onClick={() => {
                  setSelectedAudioIndex(a.index);
                  setActiveDrawer(null);
                  void startPlayback({
                    startSec: absoluteTimeSec,
                    audioIdx: a.index,
                    autoplay: playing,
                  });
                }}
                className={`flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition ${
                  active
                    ? "bg-indigo-500/20 font-medium text-white"
                    : "text-zinc-200 hover:bg-white/[0.06]"
                }`}
              >
                <span className="min-w-0 flex-1 truncate">
                  {a.title ||
                    formatLanguageName(a.language) ||
                    t("player.audioTrackFallback", { index: a.index })}
                </span>
                <div className="flex shrink-0 items-center gap-2">
                  <span className="text-[11px] uppercase text-zinc-400">
                    {a.codec_name}
                    {a.channels ? ` ${a.channels}ch` : ""}
                  </span>
                  <span className="flex h-4 w-4 items-center justify-center">
                    {active && <Check className="h-3.5 w-3.5 text-indigo-300" />}
                  </span>
                </div>
              </button>
            );
          })}
        </div>
      )}

      {activeDrawer === "chapters" && (
        <div className="divide-y divide-white/8 overflow-hidden rounded-xl border border-white/10 bg-white/[0.04]">
          {detail.chapters.map((ch) => (
            <button
              key={ch.index}
              type="button"
              onClick={() => {
                seekToAbsolute(ch.start_ms / 1000);
                setActiveDrawer(null);
              }}
              className="flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left text-xs text-zinc-200 transition hover:bg-white/[0.06]"
            >
              <span className="min-w-0 flex-1 truncate">
                {ch.title || t("player.chapterFallback", { index: ch.index + 1 })}
              </span>
              <span className="shrink-0 tabular-nums text-[11px] text-zinc-400">
                {formatDuration(ch.start_ms)}
              </span>
            </button>
          ))}
        </div>
      )}

      {activeDrawer === "subtitles" && (
        <div className="space-y-3">
          {/* Segmented Tab Switcher */}
          <div className="grid grid-cols-2 rounded-xl bg-white/8 p-1 ring-1 ring-white/10">
            <button
              type="button"
              onClick={() => setSubDrawerTab("tracks")}
              className={`rounded-lg py-1.5 text-xs font-medium transition ${
                subDrawerTab === "tracks"
                  ? "bg-indigo-500/35 text-white shadow-sm ring-1 ring-indigo-400/50"
                  : "text-zinc-400 hover:text-zinc-200"
              }`}
            >
              {t("player.tabTracks")}
            </button>
            <button
              type="button"
              onClick={() => setSubDrawerTab("settings")}
              className={`rounded-lg py-1.5 text-xs font-medium transition ${
                subDrawerTab === "settings"
                  ? "bg-indigo-500/35 text-white shadow-sm ring-1 ring-indigo-400/50"
                  : "text-zinc-400 hover:text-zinc-200"
              }`}
            >
              {t("player.tabSyncStyle")}
            </button>
          </div>

          {subDrawerTab === "tracks" && (
            <div className="space-y-3">
              {/* Primary Subtitle Scrollable Vertical List */}
              <div className="space-y-1.5">
                <div className="flex items-center justify-between px-1">
                  <span className="text-[11px] font-medium text-zinc-400">
                    {t("player.primarySub")}
                  </span>
                  {localSubs.length > 0 && (
                    <span className="tabular-nums text-[10px] text-zinc-500">
                      {t("player.trackCount", { count: localSubs.length })}
                    </span>
                  )}
                </div>
                <div
                  className={`divide-y divide-white/8 overflow-y-auto overscroll-contain rounded-xl border border-white/10 bg-white/[0.04] ${
                    secondaryEligibleSubs.length > 0 ? "max-h-[196px]" : "max-h-[300px]"
                  }`}
                  style={{ WebkitOverflowScrolling: "touch" }}
                >
                  <button
                    type="button"
                    onClick={() => {
                      userTouchedSubRef.current = true;
                      setPrimarySubId(null);
                    }}
                    className={`flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition ${
                      primarySubId === null
                        ? "bg-indigo-500/20 font-medium text-white"
                        : "text-zinc-300 hover:bg-white/[0.06]"
                    }`}
                  >
                    <span className="truncate">{t("player.subOff")}</span>
                    <span className="flex h-4 w-4 shrink-0 items-center justify-center">
                      {primarySubId === null && <Check className="h-3.5 w-3.5 text-indigo-300" />}
                    </span>
                  </button>
                  {localSubs.map((s) => {
                    const active = primarySubId === s.id;
                    const meta = getSubTrackDisplay(s, t);
                    const subtitleMeta = [meta.sourceBadge, meta.codec].filter(Boolean).join(" · ");
                    return (
                      <button
                        key={s.id}
                        type="button"
                        title={meta.title}
                        onClick={() => {
                          userTouchedSubRef.current = true;
                          setPrimarySubId(s.id);
                        }}
                        className={`flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition ${
                          active
                            ? "bg-indigo-500/20 font-medium text-white"
                            : "text-zinc-200 hover:bg-white/[0.06]"
                        }`}
                      >
                        <span className="min-w-0 flex-1 truncate">{meta.title}</span>
                        <div className="flex shrink-0 items-center gap-2">
                          <span className="text-[11px] text-zinc-400">{subtitleMeta}</span>
                          <span className="flex h-4 w-4 items-center justify-center">
                            {active && <Check className="h-3.5 w-3.5 text-indigo-300" />}
                          </span>
                        </div>
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Secondary Subtitle Scrollable Vertical List (same UI as Primary) */}
              {secondaryEligibleSubs.length > 0 && (
                <div className="space-y-1.5">
                  <div className="flex items-center justify-between px-1">
                    <span className="text-[11px] font-medium text-zinc-400">
                      {t("player.secondarySub")}
                    </span>
                    <span className="tabular-nums text-[10px] text-zinc-500">
                      {t("player.trackCount", { count: secondaryEligibleSubs.length })}
                    </span>
                  </div>
                  <div
                    className="max-h-[196px] divide-y divide-white/8 overflow-y-auto overscroll-contain rounded-xl border border-white/10 bg-white/[0.04]"
                    style={{ WebkitOverflowScrolling: "touch" }}
                  >
                    <button
                      type="button"
                      onClick={() => setSecondarySubId(null)}
                      className={`flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition ${
                        secondarySubId === null
                          ? "bg-indigo-500/20 font-medium text-white"
                          : "text-zinc-300 hover:bg-white/[0.06]"
                      }`}
                    >
                      <span className="truncate">{t("player.secondarySubOff")}</span>
                      <span className="flex h-4 w-4 shrink-0 items-center justify-center">
                        {secondarySubId === null && (
                          <Check className="h-3.5 w-3.5 text-indigo-300" />
                        )}
                      </span>
                    </button>
                    {secondaryEligibleSubs.map((s) => {
                      const active = secondarySubId === s.id;
                      const meta = getSubTrackDisplay(s, t);
                      const subtitleMeta = [meta.sourceBadge, meta.codec]
                        .filter(Boolean)
                        .join(" · ");
                      return (
                        <button
                          key={s.id}
                          type="button"
                          title={meta.title}
                          onClick={() => setSecondarySubId(s.id)}
                          className={`flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left text-xs transition ${
                            active
                              ? "bg-indigo-500/20 font-medium text-white"
                              : "text-zinc-200 hover:bg-white/[0.06]"
                          }`}
                        >
                          <span className="min-w-0 flex-1 truncate">{meta.title}</span>
                          <div className="flex shrink-0 items-center gap-2">
                            <span className="text-[11px] text-zinc-400">{subtitleMeta}</span>
                            <span className="flex h-4 w-4 items-center justify-center">
                              {active && <Check className="h-3.5 w-3.5 text-indigo-300" />}
                            </span>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              {/* Upload Subtitle */}
              <label className="flex cursor-pointer items-center justify-center gap-1.5 rounded-xl border border-dashed border-white/18 bg-white/[0.03] py-2.5 text-xs text-zinc-300 transition hover:border-indigo-400/70 hover:bg-white/[0.06] hover:text-white">
                <Upload className="h-3.5 w-3.5" />
                {uploadingSub ? t("player.uploadingSub") : t("player.uploadSub")}
                <input
                  type="file"
                  accept=".ass,.ssa,.srt,.vtt,.sub,.sup"
                  className="hidden"
                  disabled={uploadingSub}
                  onChange={async (e) => {
                    const file = e.target.files?.[0];
                    if (!file) return;
                    setUploadingSub(true);
                    try {
                      const track = await api.uploadSubtitle(item.id, file);
                      userTouchedSubRef.current = true;
                      setLocalSubs((prev) => [...prev, track]);
                      setPrimarySubId(track.id);
                      onSubtitleUploaded?.();
                    } finally {
                      setUploadingSub(false);
                      e.target.value = "";
                    }
                  }}
                />
              </label>
            </div>
          )}

          {subDrawerTab === "settings" && (
            <div className="space-y-3">
              {/* Timing Offset Card: Direct numeric input + fine/coarse nudge buttons */}
              <div className="space-y-2.5 rounded-xl border border-white/10 bg-white/[0.04] p-3">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-medium text-zinc-200">
                    {t("player.timeOffset")}
                  </span>
                  <button
                    type="button"
                    disabled={subtitleOffsetMs === 0}
                    onClick={() => setSubtitleOffsetMs(0)}
                    className={`rounded-md px-2 py-0.5 text-[11px] transition ${
                      subtitleOffsetMs !== 0
                        ? "bg-white/10 text-indigo-200 hover:bg-white/18"
                        : "cursor-default text-zinc-600"
                    }`}
                  >
                    {t("common.reset")}
                  </button>
                </div>

                {/* Primary input row: [-] [ editable seconds ] [+] */}
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => setSubtitleOffsetMs(subtitleOffsetMs - 100)}
                    className="flex h-9 w-10 shrink-0 items-center justify-center rounded-lg bg-white/10 text-zinc-100 active:bg-white/25 hover:bg-white/15"
                    title={t("player.earlierHint")}
                  >
                    <Minus className="h-3.5 w-3.5" />
                  </button>
                  <div className="relative flex h-9 flex-1 items-center rounded-lg border border-white/15 bg-black/40 px-2.5 focus-within:border-indigo-400/70">
                    <input
                      type="text"
                      inputMode="decimal"
                      aria-label={t("player.offsetAria")}
                      value={offsetDraft}
                      onChange={(e) => setOffsetDraft(e.target.value)}
                      onBlur={(e) => commitOffsetDraft(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          commitOffsetDraft(e.currentTarget.value);
                          e.currentTarget.blur();
                        } else if (e.key === "ArrowUp") {
                          e.preventDefault();
                          setSubtitleOffsetMs(subtitleOffsetMs + 100);
                        } else if (e.key === "ArrowDown") {
                          e.preventDefault();
                          setSubtitleOffsetMs(subtitleOffsetMs - 100);
                        }
                      }}
                      className="w-full bg-transparent text-center font-mono text-xs font-medium tabular-nums text-white outline-none"
                    />
                    <span className="shrink-0 pl-1 font-mono text-[11px] text-zinc-400">
                      {t("player.secUnit")}
                    </span>
                  </div>
                  <button
                    type="button"
                    onClick={() => setSubtitleOffsetMs(subtitleOffsetMs + 100)}
                    className="flex h-9 w-10 shrink-0 items-center justify-center rounded-lg bg-white/10 text-zinc-100 active:bg-white/25 hover:bg-white/15"
                    title={t("player.laterHint")}
                  >
                    <Plus className="h-3.5 w-3.5" />
                  </button>
                </div>

                {/* Coarse quick steppers */}
                <div className="grid grid-cols-4 gap-1.5">
                  {[-1000, -500, 500, 1000].map((delta) => (
                    <button
                      key={delta}
                      type="button"
                      onClick={() => setSubtitleOffsetMs(subtitleOffsetMs + delta)}
                      className="rounded-lg bg-white/8 py-1.5 font-mono text-[11px] font-medium tabular-nums text-zinc-200 active:bg-white/25 hover:bg-white/15"
                    >
                      {delta > 0 ? `+${delta / 1000}s` : `${delta / 1000}s`}
                    </button>
                  ))}
                </div>
              </div>

              {/* Appearance Card: Unified right-aligned 128px control column */}
              <div className="divide-y divide-white/8 rounded-xl border border-white/10 bg-white/[0.04] px-3">
                <StepperRow
                  label={t("player.fontSize")}
                  value={`${subtitleStyle.fontSizePx}px`}
                  onDec={() =>
                    saveStylePrefs({ fontSizePx: Math.max(1, subtitleStyle.fontSizePx - 2) })
                  }
                  onInc={() => saveStylePrefs({ fontSizePx: subtitleStyle.fontSizePx + 2 })}
                />
                <div className="flex h-11 items-center justify-between gap-2">
                  <span className="text-xs text-zinc-300">{t("player.outline")}</span>
                  <div className="grid h-8 w-[128px] grid-cols-2 rounded-lg bg-white/10 p-0.5">
                    <button
                      type="button"
                      onClick={() => saveStylePrefs({ outline: false })}
                      className={`rounded-md text-xs font-medium transition ${
                        !subtitleStyle.outline
                          ? "bg-zinc-700 text-white shadow-sm"
                          : "text-zinc-400 hover:text-zinc-200"
                      }`}
                    >
                      {t("common.off")}
                    </button>
                    <button
                      type="button"
                      onClick={() => saveStylePrefs({ outline: true })}
                      className={`rounded-md text-xs font-medium transition ${
                        subtitleStyle.outline
                          ? "bg-indigo-500/50 text-white shadow-sm"
                          : "text-zinc-400 hover:text-zinc-200"
                      }`}
                    >
                      {t("common.on")}
                    </button>
                  </div>
                </div>
                <StepperRow
                  label={t("player.bgBox")}
                  value={
                    subtitleStyle.bgOpacity <= 0.01
                      ? t("common.none")
                      : `${Math.round(subtitleStyle.bgOpacity * 100)}%`
                  }
                  onDec={() =>
                    saveStylePrefs({
                      bgOpacity: Math.max(
                        0,
                        Math.round((subtitleStyle.bgOpacity - 0.15) * 100) / 100
                      ),
                    })
                  }
                  onInc={() =>
                    saveStylePrefs({
                      bgOpacity: Math.min(
                        1,
                        Math.round((subtitleStyle.bgOpacity + 0.15) * 100) / 100
                      ),
                    })
                  }
                />
                <StepperRow
                  label={t("player.bottomMargin")}
                  value={`${subtitleStyle.bottomMarginPx}px`}
                  onDec={() =>
                    saveStylePrefs({
                      bottomMarginPx: Math.max(16, subtitleStyle.bottomMarginPx - 8),
                    })
                  }
                  onInc={() =>
                    saveStylePrefs({
                      bottomMarginPx: Math.min(140, subtitleStyle.bottomMarginPx + 8),
                    })
                  }
                />
              </div>

              {/* Screen Brightness Card (same aligned control width) */}
              <div className="rounded-xl border border-white/10 bg-white/[0.04] px-3">
                <StepperRow
                  label={
                    <span className="inline-flex items-center gap-1.5">
                      <Sun className="h-3.5 w-3.5 text-zinc-400" /> {t("player.brightness")}
                    </span>
                  }
                  value={`${Math.round(brightness * 100)}%`}
                  onDec={() => setBrightness(Math.round((brightness - 0.1) * 100) / 100)}
                  onInc={() => setBrightness(Math.round((brightness + 0.1) * 100) / 100)}
                />
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );

  return (
    <>
      <div
        ref={fullscreenRootRef}
        className={
          viewportFullscreen
            ? "prism-fullscreen-root select-none"
            : "relative -mx-4 aspect-video w-[calc(100%+2rem)] overflow-hidden bg-black shadow-2xl shadow-black/75 select-none sm:mx-0 sm:w-full sm:rounded-2xl sm:border sm:border-zinc-700/85 sm:ring-1 sm:ring-white/10"
        }
      >
        <div
          ref={stageRef}
          style={stageStyle}
          onContextMenu={(e) => e.preventDefault()}
          onMouseMove={() => {
            if (Date.now() - lastTouchTimeRef.current > 500) {
              scheduleHideControls();
            }
          }}
          onTouchStart={onStageTouchStart}
          onTouchMove={onStageTouchMove}
          onTouchEnd={() => finishStageTouch(false)}
          onTouchCancel={() => finishStageTouch(true)}
          className={`relative flex h-full w-full items-center justify-center overflow-hidden bg-black ${
            activeDrawer ? "touch-auto" : "touch-none"
          }`}
        >
          <video
            ref={bindVideoRef}
            playsInline
            controls={false}
            preload="metadata"
            onClick={() => {
              // Ignore synthetic clicks fired right after touch events on mobile
              if (Date.now() - lastTouchTimeRef.current < 500) return;
              if (!locked && !activeDrawer) togglePlay();
            }}
            onDoubleClick={() => {
              if (Date.now() - lastTouchTimeRef.current < 500) return;
              if (!locked && !activeDrawer) toggleSystemFullscreen();
            }}
            onLoadedMetadata={(e) => {
              const v = e.currentTarget;
              const pending = pendingResumeSecRef.current;
              if (pending > 0 && v.currentTime < 1.5) {
                try {
                  v.currentTime = pending;
                } catch {
                  // iOS may defer seek until play()
                }
              }
              if (Number.isFinite(v.duration) && v.duration > 0) {
                setTime(Math.max(v.currentTime, pending), v.duration, 0);
              }
              if (v.paused) clearWaitingSpinner();
            }}
            onLoadedData={() => clearWaitingSpinner()}
            onCanPlay={() => clearWaitingSpinner()}
            onTimeUpdate={(e) => {
              const v = e.currentTarget;
              if (!v.paused && pendingResumeSecRef.current === 0 && v.currentTime > 0.2) {
                hasProgressReadyRef.current = true;
              }
              const bufEnd =
                v.buffered.length > 0 ? v.buffered.end(v.buffered.length - 1) : 0;
              const displayPos =
                pendingResumeSecRef.current > 0 && v.currentTime < 1.5
                  ? pendingResumeSecRef.current
                  : v.currentTime;
              setTime(displayPos, v.duration || totalDurationSec, bufEnd);
              persistProgress(false);
            }}
            onPlay={() => {
              setPlaying(true);
            }}
            onPlaying={(e) => {
              const v = e.currentTarget;
              // Re-apply initial resume offset if iOS Safari ignored pre-play seek
              if (pendingResumeSecRef.current > 1 && v.currentTime < 1.5) {
                const target = pendingResumeSecRef.current;
                pendingResumeSecRef.current = 0;
                try {
                  v.currentTime = target;
                } catch {
                  // ignore
                }
              } else {
                pendingResumeSecRef.current = 0;
              }
              hasProgressReadyRef.current = true;
              setPlaying(true);
              clearWaitingSpinner();
            }}
            onPause={() => {
              setPlaying(false);
              clearWaitingSpinner();
              persistProgress(true);
            }}
            onWaiting={() => {
              if (!videoRef.current || videoRef.current.paused) return;
              if (waitingTimerRef.current) return;
              const now = Date.now();
              const delayMs = Math.max(260, suppressWaitingUntilRef.current - now);
              waitingTimerRef.current = window.setTimeout(() => {
                waitingTimerRef.current = null;
                const v = videoRef.current;
                if (v && !v.paused && v.readyState < 3) {
                  setBuffering(true);
                }
              }, delayMs);
            }}
            onError={(e) => {
              if (isCleaningVideoRef.current) return;
              const mediaErr = e.currentTarget.error;
              if (!mediaErr) return;

              // If Direct Play failed on mobile (unsupported codec/profile/tag), auto-fallback to server transcode
              if (
                !autoFallbackRef.current &&
                plan &&
                plan.play_method !== "transcode"
              ) {
                autoFallbackRef.current = true;
                void startPlayback({
                  startSec: absoluteTimeSec,
                  autoplay: true,
                  forceTranscode: true,
                });
                return;
              }

              setBuffering(false);
              setPlaying(false);
              setErrorMessage(
                `Video error (code ${mediaErr.code}): unable to decode stream on this browser.`
              );
            }}
            className="h-full w-full object-contain"
            style={{ filter: brightness < 1 ? `brightness(${brightness})` : undefined }}
          />

          {/* Unified Client-Side Subtitle Layer (hidden during native video fullscreen or server burn-in) */}
          {!isSystemVideoFs && !activeBurnSubId && (
            <SubtitleOverlay
              videoRef={videoRef}
              itemId={item.id}
              subtitles={localSubs}
              primarySubId={primarySubId}
              secondarySubId={secondarySubId}
              absoluteTimeSec={absoluteTimeSec}
              startOffsetSecs={plan?.play_method === "direct_play" ? 0 : startOffsetSecs}
              offsetMs={subtitleOffsetMs}
              stylePrefs={subtitleStyle}
            />
          )}

          {/* Buffering spinner */}
          {buffering && !errorMessage && (
            <div className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center">
              <div className="h-11 w-11 animate-spin rounded-full border-2 border-indigo-400 border-t-transparent" />
            </div>
          )}

          {/* Center Play / Pause button (kept mounted to avoid DOM churn on gesture HUD) */}
          {!locked && !activeDrawer && !buffering && !errorMessage && (
            <div
              className={`pointer-events-none absolute inset-0 z-20 flex items-center justify-center transition-opacity duration-200 ${
                !gestureHud && (!playing || controlsVisible) ? "opacity-100" : "opacity-0"
              }`}
            >
              <button
                type="button"
                data-player-control="true"
                onClick={(e) => {
                  e.stopPropagation();
                  togglePlay();
                }}
                aria-label={playing ? "Pause" : "Play"}
                className={`flex h-14 w-14 items-center justify-center rounded-full border border-white/30 bg-zinc-900/88 text-white shadow-[0_8px_32px_rgba(0,0,0,0.8)] ring-1 ring-black/50 transition active:scale-95 hover:bg-zinc-800/95 ${
                  !gestureHud && (!playing || controlsVisible)
                    ? "pointer-events-auto"
                    : "pointer-events-none"
                }`}
              >
                {playing ? (
                  <Pause className="h-6 w-6" />
                ) : (
                  <Play className="h-6 w-6 translate-x-0.5 fill-current" />
                )}
              </button>
            </div>
          )}

          {/* Pre-mounted GPU-promoted 2.0x Long-Press Pill (toggled via ref: zero React re-render & zero backdrop-blur) */}
          <div
            ref={longPressPillRef}
            data-active="false"
            className="pointer-events-none absolute left-1/2 top-4 z-30 -translate-x-1/2 -translate-y-1 opacity-0 transition-[opacity,transform] duration-150 will-change-[opacity,transform] data-[active=true]:translate-y-0 data-[active=true]:opacity-100"
          >
            <div className="flex items-center gap-1.5 rounded-full border border-white/20 bg-zinc-900/92 px-3.5 py-1 text-xs font-semibold tabular-nums text-white shadow-xl shadow-black/75">
              <span className="text-indigo-300">2.0x</span>
              <span className="font-normal text-zinc-300">{t("player.speedPlaying")}</span>
            </div>
          </div>

          {/* Center Gesture HUD (no backdrop-blur so hardware video overlay never stalls during seek/brightness) */}
          {gestureHud && (
            <div className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center">
              <div className="flex flex-col items-center gap-2 rounded-2xl border border-white/20 bg-zinc-900/94 px-5 py-3 text-white shadow-2xl shadow-black/80 ring-1 ring-black/40">
                {gestureHud.previewSec !== undefined && trickplay && (
                  <TrickplayPreview manifest={trickplay} timeSec={gestureHud.previewSec} />
                )}
                <div className="text-base font-semibold tabular-nums">{gestureHud.label}</div>
                {gestureHud.sublabel && (
                  <div className="text-xs text-indigo-300">{gestureHud.sublabel}</div>
                )}
              </div>
            </div>
          )}

          {/* Stats for Nerds Floating HUD */}
          {showStats && plan && (
            <div
              data-player-control="true"
              className="pointer-events-auto absolute left-4 top-16 z-30 w-68 max-w-[85%] rounded-xl border border-white/20 bg-zinc-900/94 p-3 text-[11px] text-zinc-200 shadow-2xl shadow-black/80 backdrop-blur-md"
            >
              <div className="mb-1.5 flex items-center justify-between font-semibold text-white">
                <span>{t("player.stats.title")}</span>
                <button type="button" onClick={() => setShowStats(false)}>
                  <X className="h-3.5 w-3.5 text-zinc-400 hover:text-white" />
                </button>
              </div>
              <dl className="grid grid-cols-2 gap-y-1 text-zinc-300">
                <dt className="text-zinc-500">{t("player.stats.playMethod")}</dt>
                <dd className="font-medium text-indigo-300">{playMethodBadge}</dd>
                <dt className="text-zinc-500">{t("player.stats.video")}</dt>
                <dd>
                  {plan.decision.target_video_codec.toUpperCase()}{" "}
                  {plan.decision.video_copy
                    ? "(Copy)"
                    : `(${plan.decision.hw_backend.toUpperCase()})`}
                </dd>
                <dt className="text-zinc-500">{t("player.stats.audio")}</dt>
                <dd>
                  {plan.decision.target_audio_codec.toUpperCase()}{" "}
                  {plan.decision.audio_copy ? "(Copy)" : "(Transcode)"}
                </dd>
                <dt className="text-zinc-500">{t("player.stats.hdrTonemap")}</dt>
                <dd>{plan.decision.hdr_tonemap ? "Mobius (BT.709)" : item.hdr_format || "SDR"}</dd>
                <dt className="text-zinc-500">{t("player.stats.resolution")}</dt>
                <dd className="tabular-nums">
                  {videoRef.current && videoRef.current.videoWidth > 0
                    ? `${videoRef.current.videoWidth}×${videoRef.current.videoHeight}`
                    : `${item.width ?? "?"}×${item.height ?? "?"}`}
                  {videoRef.current &&
                    videoRef.current.videoWidth > 0 &&
                    item.height &&
                    videoRef.current.videoHeight !== item.height && (
                      <span className="text-zinc-500"> (src {item.width}×{item.height})</span>
                    )}
                </dd>
                <dt className="text-zinc-500">{t("player.stats.bitrate")}</dt>
                <dd className="tabular-nums">
                  {plan.decision.video_copy
                    ? detail.bitrate
                      ? `${(detail.bitrate / 1_000_000).toFixed(1)} Mbps (orig)`
                      : t("player.original")
                    : plan.decision.target_bitrate_bps
                      ? `CRF · ≤${(plan.decision.target_bitrate_bps / 1_000_000).toFixed(0)} Mbps`
                      : "CRF 16 · Uncapped"}
                </dd>
                <dt className="text-zinc-500">{t("player.stats.subOffset")}</dt>
                <dd className="tabular-nums">{subtitleOffsetMs} ms</dd>
              </dl>
              {plan.decision.reasons.length > 0 && (
                <div className="mt-2 border-t border-white/10 pt-1.5 text-[10px] text-zinc-400">
                  {plan.decision.reasons.join(" · ")}
                </div>
              )}
            </div>
          )}

          {/* Error banner with one-tap transcode retry */}
          {errorMessage && (
            <div
              data-player-control="true"
              className="absolute inset-x-4 top-16 z-30 flex items-center justify-between gap-3 rounded-xl border border-amber-500/45 bg-zinc-900/95 px-3.5 py-2.5 text-xs text-amber-200 shadow-xl shadow-black/70 backdrop-blur-md"
            >
              <span className="min-w-0 flex-1">{errorMessage}</span>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  autoFallbackRef.current = true;
                  void startPlayback({
                    startSec: absoluteTimeSec,
                    autoplay: true,
                    forceTranscode: true,
                  });
                }}
                className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-amber-500/20 px-2.5 py-1 text-xs font-medium text-amber-100 hover:bg-amber-500/35"
              >
                <RefreshCw className="h-3.5 w-3.5" />
                {t("player.retryTranscode")}
              </button>
            </div>
          )}

          {/* Screen Lock Pill when locked */}
          {locked && controlsVisible && (
            <div
              data-player-control="true"
              className="absolute left-5 top-1/2 z-30 -translate-y-1/2"
              style={
                effectiveRotation === 90
                  ? { left: "max(20px, env(safe-area-inset-top, 0px))" }
                  : effectiveRotation === -90
                    ? { left: "max(20px, env(safe-area-inset-bottom, 0px))" }
                    : undefined
              }
            >
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  setLocked(false);
                }}
                aria-label="Unlock screen"
                className="flex h-10 w-10 items-center justify-center rounded-full border border-white/25 bg-zinc-900/90 text-white shadow-xl shadow-black/75 backdrop-blur-md hover:bg-zinc-800"
              >
                <Unlock className="h-4 w-4" />
              </button>
            </div>
          )}

          {/* Main Custom Controls Chrome */}
          {!locked && (
            <div
              className={`pointer-events-none absolute inset-0 z-20 flex flex-col justify-between transition-opacity duration-200 ${
                chromeVisible ? "opacity-100" : "opacity-0"
              }`}
            >
              {/* Top Bar */}
              <div
                data-player-control="true"
                style={topBarSafeStyle}
                className={`flex items-center justify-between gap-2 border-b border-white/15 bg-zinc-950/82 px-3 py-2.5 shadow-[0_6px_24px_rgba(0,0,0,0.55)] backdrop-blur-md sm:px-4 sm:py-3 ${
                  chromeVisible ? "pointer-events-auto" : "pointer-events-none"
                }`}
              >
                <div className="flex min-w-0 items-center gap-2">
                  {viewportFullscreen && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        void exitFullscreen();
                      }}
                      className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-white hover:bg-white/15"
                      aria-label="Exit fullscreen"
                    >
                      <ArrowLeft className="h-5 w-5" />
                    </button>
                  )}
                  <div className="flex min-w-0 items-center gap-2">
                    <div className="truncate text-xs font-medium text-white sm:text-sm">
                      {item.display_title}
                    </div>
                    {item.hdr_format && (
                      <span className="shrink-0 rounded bg-amber-500/20 px-1.5 py-0.5 text-[10px] font-medium text-amber-200">
                        {item.hdr_format}
                      </span>
                    )}
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                  {/* Rotate / Landscape mode icon button (portrait inline & rotated landscape) */}
                  {(isPortraitViewport || effectiveRotation !== 0) && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        handleLandscapeButton();
                      }}
                      className={`flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15 ${
                        effectiveRotation !== 0
                          ? "bg-indigo-500/30 text-indigo-200 ring-1 ring-indigo-400/40"
                          : "text-zinc-200"
                      }`}
                      aria-label={effectiveRotation !== 0 ? "Flip landscape" : "Landscape mode"}
                      title={effectiveRotation !== 0 ? "Flip landscape" : "Landscape mode"}
                    >
                      {effectiveRotation !== 0 ? (
                        <RefreshCw className="h-4 w-4" />
                      ) : (
                        <RotateCwSquare className="h-4 w-4" />
                      )}
                    </button>
                  )}

                  {viewportFullscreen && (
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        setLocked(true);
                      }}
                      className="flex h-8 w-8 items-center justify-center rounded-lg text-zinc-200 hover:bg-white/15"
                      title={t("player.lockScreen")}
                    >
                      <Lock className="h-4 w-4" />
                    </button>
                  )}

                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      setShowStats(!showStats);
                    }}
                    className={`flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15 ${
                      showStats ? "bg-indigo-500/30 text-indigo-300" : "text-zinc-200"
                    }`}
                    title="Stats for Nerds (i)"
                  >
                    <Activity className="h-4 w-4" />
                  </button>
                </div>
              </div>

              {/* Bottom Controls */}
              <div
                data-player-control="true"
                style={bottomBarSafeStyle}
                className={`flex flex-col gap-1 border-t border-white/15 bg-zinc-950/86 px-3 pb-2.5 pt-1 shadow-[0_-8px_28px_rgba(0,0,0,0.65)] backdrop-blur-md sm:gap-1.5 sm:px-4 sm:pb-3 ${
                  chromeVisible ? "pointer-events-auto" : "pointer-events-none"
                }`}
              >
                {/* Seek Timeline with Pointer/Touch Dragging & Chapter Markers */}
                <div
                  ref={timelineRef}
                  data-player-control="true"
                  className="group relative flex h-7 cursor-pointer items-center touch-none"
                  onPointerDown={onTimelinePointerDown}
                  onPointerMove={onTimelinePointerMove}
                  onPointerUp={onTimelinePointerUp}
                  onPointerCancel={onTimelinePointerCancel}
                  onPointerLeave={() => {
                    if (scrubTimeSec === null) setHoverTimeSec(null);
                  }}
                >
                  {previewTime !== null && (
                    <div
                      className="pointer-events-none absolute bottom-8 z-30 flex -translate-x-1/2 flex-col items-center gap-1 rounded-lg border border-white/15 bg-black/90 p-1.5 shadow-xl"
                      style={{ left: `${Math.max(10, Math.min(90, hoverPct))}%` }}
                    >
                      {trickplay && <TrickplayPreview manifest={trickplay} timeSec={previewTime} />}
                      <span className="text-[11px] font-medium tabular-nums text-white">
                        {formatDuration(previewTime * 1000)}
                      </span>
                    </div>
                  )}

                  <div className="relative h-1.5 w-full rounded-full bg-white/25 ring-1 ring-white/10 transition-all group-hover:h-2">
                    <div
                      className="absolute inset-y-0 left-0 rounded-full bg-white/45"
                      style={{ width: `${bufferedPct}%` }}
                    />
                    <div
                      className="absolute inset-y-0 left-0 rounded-full bg-indigo-400"
                      style={{ width: `${progressPct}%` }}
                    />
                    {/* Scrub thumb indicator */}
                    <div
                      className="pointer-events-none absolute top-1/2 h-3.5 w-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-white shadow-md shadow-black/70 ring-2 ring-indigo-400"
                      style={{ left: `${progressPct}%` }}
                    />
                    {/* Chapter tick marks */}
                    {totalDurationSec > 0 &&
                      detail.chapters.map((ch) => {
                        const pct = (ch.start_ms / 1000 / totalDurationSec) * 100;
                        if (pct <= 0.5 || pct >= 99.5) return null;
                        return (
                          <div
                            key={ch.index}
                            className="pointer-events-none absolute inset-y-0 w-0.5 bg-white/80"
                            style={{ left: `${pct}%` }}
                          />
                        );
                      })}
                  </div>
                </div>

                {/* Single-Row Clean Action Bar */}
                <div className="flex items-center justify-between gap-1 text-white">
                  <div className="flex min-w-0 items-center gap-1 sm:gap-2">
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        togglePlay();
                      }}
                      className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg hover:bg-white/15"
                      aria-label={playing ? "Pause" : "Play"}
                    >
                      {playing ? (
                        <Pause className="h-4.5 w-4.5" />
                      ) : (
                        <Play className="h-4.5 w-4.5 fill-current" />
                      )}
                    </button>

                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        seekToAbsolute(absoluteTimeSec - 10);
                      }}
                      className="hidden h-8 w-8 shrink-0 items-center justify-center rounded-lg hover:bg-white/15 sm:flex"
                      title="-10s"
                    >
                      <RotateCcw className="h-4 w-4" />
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        seekToAbsolute(absoluteTimeSec + 10);
                      }}
                      className="hidden h-8 w-8 shrink-0 items-center justify-center rounded-lg hover:bg-white/15 sm:flex"
                      title="+10s"
                    >
                      <RotateCw className="h-4 w-4" />
                    </button>

                    {detail.next_item_id && (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          void navigate({
                            to: "/watch/$itemId",
                            params: { itemId: detail.next_item_id! },
                          });
                        }}
                        className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg hover:bg-white/15"
                        title="Next"
                      >
                        <SkipForward className="h-4 w-4" />
                      </button>
                    )}

                    <span className="truncate text-[11px] font-medium tabular-nums text-zinc-200 sm:text-xs">
                      {formatDuration(displayTimeSec * 1000)} /{" "}
                      {formatDuration(totalDurationSec * 1000)}
                    </span>
                  </div>

                  <div className="flex shrink-0 items-center gap-0.5 sm:gap-1">
                    {/* Speed */}
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        const v = videoRef.current;
                        if (!v) return;
                        const next = RATES[(RATES.indexOf(playbackRate) + 1) % RATES.length];
                        v.playbackRate = next;
                        setPlaybackRate(next);
                      }}
                      className={`flex h-8 items-center justify-center rounded-lg px-2 text-xs font-medium tabular-nums transition hover:bg-white/15 ${
                        playbackRate !== 1 ? "text-indigo-300" : "text-zinc-200 hover:text-white"
                      }`}
                      title={t("player.speed")}
                      aria-label={t("player.speed")}
                    >
                      {playbackRate}x
                    </button>

                    {/* Chapters Drawer */}
                    {detail.chapters.length > 0 && (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          toggleDrawer("chapters");
                        }}
                        className={`flex h-8 w-8 items-center justify-center rounded-lg transition hover:bg-white/15 ${
                          activeDrawer === "chapters"
                            ? "bg-white/15 text-indigo-300"
                            : "text-zinc-200 hover:text-white"
                        }`}
                        title={t("player.chapters")}
                        aria-label={t("player.chapters")}
                      >
                        <Bookmark className="h-[18px] w-[18px]" />
                      </button>
                    )}

                    {/* Video Quality Drawer */}
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleDrawer("quality");
                      }}
                      className={`flex h-8 items-center justify-center rounded-lg px-2 text-xs font-medium transition hover:bg-white/15 ${
                        activeDrawer === "quality"
                          ? "bg-white/15 text-indigo-300"
                          : effectiveQualityId !== "auto"
                            ? "text-indigo-300"
                            : "text-zinc-200 hover:text-white"
                      }`}
                      title={t("player.quality")}
                      aria-label={t("player.quality")}
                    >
                      {qualityBadge}
                    </button>

                    {/* Audio Track Drawer */}
                    {audioStreams.length > 1 && (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          toggleDrawer("audio");
                        }}
                        className={`flex h-8 w-8 items-center justify-center rounded-lg transition hover:bg-white/15 ${
                          activeDrawer === "audio"
                            ? "bg-white/15 text-indigo-300"
                            : "text-zinc-200 hover:text-white"
                        }`}
                        title={t("player.audio")}
                        aria-label={t("player.audio")}
                      >
                        <AudioLines className="h-[18px] w-[18px]" />
                      </button>
                    )}

                    {/* Subtitles Drawer */}
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleDrawer("subtitles");
                      }}
                      className={`flex h-8 w-8 items-center justify-center rounded-lg transition hover:bg-white/15 ${
                        activeDrawer === "subtitles"
                          ? "bg-white/15 text-indigo-300"
                          : primarySubId
                            ? "text-indigo-300"
                            : "text-zinc-200 hover:text-white"
                      }`}
                      title={t("player.subtitles")}
                      aria-label={t("player.subtitles")}
                    >
                      <Subtitles className="h-[18px] w-[18px]" />
                    </button>

                    {/* Volume / Mute (desktop) */}
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        const v = videoRef.current;
                        if (!v) return;
                        v.muted = !v.muted;
                        setMuted(v.muted);
                      }}
                      className="hidden h-8 w-8 items-center justify-center rounded-lg text-zinc-200 transition hover:bg-white/15 hover:text-white sm:flex"
                      title={t("player.mute")}
                      aria-label={t("player.mute")}
                    >
                      {muted || volume === 0 ? (
                        <VolumeX className="h-[18px] w-[18px]" />
                      ) : (
                        <Volume2 className="h-[18px] w-[18px]" />
                      )}
                    </button>

                    {/* Custom Fullscreen (自制全屏: viewport overlay / forced landscape on portrait mobile) */}
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        void toggleCustomFullscreen();
                      }}
                      className={`flex h-8 w-8 items-center justify-center rounded-lg transition hover:bg-white/15 ${
                        isCustomFullscreen
                          ? "bg-white/15 text-indigo-300"
                          : "text-zinc-200 hover:text-white"
                      }`}
                      aria-label={
                        isCustomFullscreen
                          ? t("player.exitCustomFullscreen")
                          : t("player.customFullscreen")
                      }
                      title={
                        isCustomFullscreen
                          ? t("player.exitCustomFullscreen")
                          : t("player.customFullscreen")
                      }
                    >
                      {isCustomFullscreen ? (
                        <Minimize2 className="h-[17px] w-[17px]" />
                      ) : (
                        <Maximize2 className="h-[17px] w-[17px]" />
                      )}
                    </button>

                    {/* System Fullscreen (系统全屏: OS fullscreen on desktop/Android/iPad, native AVPlayer + synced/burned subtitles on iOS) */}
                    {supportsSystemFs && (
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          toggleSystemFullscreen();
                        }}
                        className={`flex h-8 w-8 items-center justify-center rounded-lg transition hover:bg-white/15 ${
                          isSystemFullscreen
                            ? "bg-white/15 text-indigo-300"
                            : "text-zinc-200 hover:text-white"
                        }`}
                        aria-label={
                          isSystemFullscreen
                            ? t("player.exitSystemFullscreen")
                            : t("player.systemFullscreen")
                        }
                        title={
                          isSystemFullscreen
                            ? t("player.exitSystemFullscreen")
                            : t("player.systemFullscreen")
                        }
                      >
                        {isSystemFullscreen ? (
                          <Minimize className="h-[18px] w-[18px]" />
                        ) : (
                          <Maximize className="h-[18px] w-[18px]" />
                        )}
                      </button>
                    )}
                  </div>
                </div>
              </div>
            </div>
          )}

          {/* Right-Aligned Elevated Drawer Overlay (Fullscreen / Landscape / Desktop) */}
          {activeDrawer && !useMobileBottomSheet && (
            <div
              data-player-control="true"
              onClick={() => setActiveDrawer(null)}
              onTouchStart={(e) => e.stopPropagation()}
              onTouchMove={(e) => e.stopPropagation()}
              onTouchEnd={(e) => e.stopPropagation()}
              className="absolute inset-0 z-30 flex justify-end bg-black/45"
            >
              <div
                onClick={(e) => e.stopPropagation()}
                style={
                  effectiveRotation === 90
                    ? {
                        paddingRight: "max(12px, env(safe-area-inset-bottom, 0px))",
                        paddingTop: "max(8px, env(safe-area-inset-right, 0px))",
                        paddingBottom: "max(8px, env(safe-area-inset-left, 0px))",
                      }
                    : effectiveRotation === -90
                      ? {
                          paddingRight: "max(12px, env(safe-area-inset-top, 0px))",
                          paddingTop: "max(8px, env(safe-area-inset-left, 0px))",
                          paddingBottom: "max(8px, env(safe-area-inset-right, 0px))",
                        }
                      : viewportFullscreen
                        ? {
                            paddingRight: "max(12px, env(safe-area-inset-right, 0px))",
                            paddingTop: "max(8px, env(safe-area-inset-top, 0px))",
                            paddingBottom: "max(8px, env(safe-area-inset-bottom, 0px))",
                          }
                        : undefined
                }
                className="flex h-full w-[62%] min-w-[270px] max-w-[400px] flex-col border-l border-white/18 bg-zinc-900/95 text-xs text-zinc-100 shadow-[-16px_0_40px_rgba(0,0,0,0.8)] backdrop-blur-xl"
              >
                <div className="flex items-center justify-between border-b border-white/12 px-4 py-3">
                  <span className="text-sm font-semibold text-white">{drawerTitle}</span>
                  <button
                    type="button"
                    onClick={() => setActiveDrawer(null)}
                    aria-label="Close"
                    className="flex h-7 w-7 items-center justify-center rounded-lg text-zinc-400 hover:bg-white/10 hover:text-white"
                  >
                    <X className="h-4 w-4" />
                  </button>
                </div>
                {drawerContent}
              </div>
            </div>
          )}
        </div>
      </div>

      {/* Inline Portrait Mobile Panel (single-scroll, no native pickers) */}
      {activeDrawer && useMobileBottomSheet && (
        <div
          className="fixed inset-0 z-50 flex flex-col justify-end bg-black/65 backdrop-blur-[2px]"
          onClick={() => setActiveDrawer(null)}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            className="flex max-h-[64dvh] w-full flex-col overflow-hidden rounded-t-2xl border-t border-white/20 bg-zinc-900/98 text-xs text-zinc-100 shadow-[0_-12px_40px_rgba(0,0,0,0.85)] backdrop-blur-xl safe-bottom"
          >
            <div className="flex justify-center pt-2">
              <div className="h-1 w-10 rounded-full bg-white/25" />
            </div>
            <div className="flex items-center justify-between border-b border-white/12 px-4 py-2.5">
              <span className="text-sm font-semibold text-white">{drawerTitle}</span>
              <button
                type="button"
                onClick={() => setActiveDrawer(null)}
                aria-label="Close"
                className="flex h-7 w-7 items-center justify-center rounded-lg text-zinc-400 hover:bg-white/10 hover:text-white"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
            {drawerContent}
          </div>
        </div>
      )}
    </>
  );
}

function StepperRow({
  label,
  value,
  onDec,
  onInc,
}: {
  label: React.ReactNode;
  value: string;
  onDec: () => void;
  onInc: () => void;
}) {
  return (
    <div className="flex h-11 items-center justify-between gap-2">
      <span className="text-xs text-zinc-300">{label}</span>
      <div className="flex h-8 w-[128px] items-center justify-between rounded-lg bg-white/10 p-0.5">
        <button
          type="button"
          onClick={onDec}
          className="flex h-7 w-8 items-center justify-center rounded-md text-zinc-100 active:bg-white/25 hover:bg-white/15"
        >
          <Minus className="h-3.5 w-3.5" />
        </button>
        <span className="flex-1 text-center text-xs font-medium tabular-nums text-zinc-100">
          {value}
        </span>
        <button
          type="button"
          onClick={onInc}
          className="flex h-7 w-8 items-center justify-center rounded-md text-zinc-100 active:bg-white/25 hover:bg-white/15"
        >
          <Plus className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}

function TrickplayPreview({
  manifest,
  timeSec,
}: {
  manifest: TrickplayManifest;
  timeSec: number;
}) {
  const idx = Math.max(
    0,
    Math.min(manifest.count - 1, Math.floor(timeSec / manifest.interval_secs))
  );
  const col = idx % manifest.columns;
  const row = Math.floor(idx / manifest.columns);
  return (
    <div
      className="overflow-hidden rounded border border-white/15 bg-zinc-900"
      style={{
        width: `${manifest.thumb_width}px`,
        height: `${manifest.thumb_height}px`,
        backgroundImage: `url(${manifest.sprite_url})`,
        backgroundPosition: `-${col * manifest.thumb_width}px -${row * manifest.thumb_height}px`,
        backgroundSize: `${manifest.columns * manifest.thumb_width}px ${manifest.rows * manifest.thumb_height}px`,
      }}
    />
  );
}

function getSubTrackDisplay(
  s: SubtitleTrack,
  t: (key: TranslationKey, vars?: Record<string, string | number>) => string
): {
  title: string;
  codec: string;
  sourceBadge: string | null;
} {
  const codec = s.codec.toUpperCase();
  const sourceBadge =
    s.source === "external"
      ? t("player.subExternalBadge")
      : s.source === "uploaded"
        ? t("player.subUploadedBadge")
        : null;
  const fallbackName =
    s.source === "external"
      ? t("player.subExternalFallback")
      : s.source === "uploaded"
        ? t("player.subUploadedFallback")
        : t("player.subEmbeddedFallback");
  const langLabel = formatLanguageName(s.language);
  const title = s.title || langLabel || fallbackName;
  return { title, codec, sourceBadge };
}

function formatLanguageName(lang: string | null | undefined): string | null {
  if (!lang) return null;
  const l = lang.toLowerCase();
  if (l === "zh-hans" || l === "zh-cn") return "简体中文";
  if (l === "zh-hant" || l === "zh-tw" || l === "zh-hk") return "繁体中文";
  if (l === "zh" || l === "chi" || l === "zho") return "中文";
  if (l === "en" || l === "eng") return "English";
  if (l === "ja" || l === "jpn") return "日本語";
  if (l === "ko" || l === "kor") return "한국어";
  return lang;
}

function pickSmartDefaultSubtitle(subs: SubtitleTrack[]): SubtitleTrack | null {
  if (subs.length === 0) return null;

  const score = (s: SubtitleTrack) => {
    let sc = 0;
    const isSidecar = s.source === "external" || s.source === "uploaded";
    const lang = (s.language ?? "").toLowerCase();
    const title = (s.title ?? "").toLowerCase();
    const codec = s.codec.toLowerCase();

    // Sidecar external/uploaded subtitles always take priority over embedded tracks
    if (s.source === "uploaded") {
      sc += 1200;
    } else if (s.source === "external") {
      sc += 1000;
    }

    const isZhHans =
      lang.includes("zh-hans") ||
      lang.includes("zh-cn") ||
      title.includes("简") ||
      title.includes("chs") ||
      /(^|[\s._\-[\]()])(sc|jpsc|scjp|gb)($|[\s._\-[\]()])/i.test(title);
    const isZhHant =
      lang.includes("zh-hant") ||
      lang.includes("zh-tw") ||
      lang.includes("zh-hk") ||
      title.includes("繁") ||
      title.includes("cht") ||
      /(^|[\s._\-[\]()])(tc|jptc|tcjp|big5)($|[\s._\-[\]()])/i.test(title);
    const isZh =
      lang.includes("zh") ||
      lang.includes("chi") ||
      title.includes("中") ||
      title.includes("双语") ||
      title.includes("雙語");

    if (isZhHans) {
      sc += 100;
    } else if (isZh) {
      sc += 90;
    } else if (isZhHant) {
      sc += 80;
    } else if (isSidecar && !lang) {
      // Exact filename match (e.g. `Movie.srt` with no lang tag) is usually the user's primary sub
      sc += 70;
    } else if (isSidecar) {
      if (lang === "en" || lang.startsWith("en-")) sc += 30;
      else if (lang === "ja" || lang.startsWith("ja-")) sc += 20;
      else sc += 10;
    }

    if (codec === "ass" || codec === "ssa") {
      sc += 25;
    } else if (sc > 0) {
      if (codec === "srt" || codec === "vtt" || codec === "sub") sc += 15;
      else if (
        codec === "sup" ||
        codec === "vobsub" ||
        codec === "dvd_subtitle" ||
        codec === "hdmv_pgs_subtitle" ||
        codec === "pgssub"
      ) {
        sc += 5;
      }
    }

    if (s.is_default) sc += 20;
    if (s.is_forced) sc -= 50;

    return sc;
  };

  const sorted = [...subs].sort((a, b) => score(b) - score(a));
  return score(sorted[0]) > 0 ? sorted[0] : null;
}
