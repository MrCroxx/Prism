import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate } from "@tanstack/react-router";
import Hls from "hls.js";
import {
  Activity,
  Bookmark,
  Expand,
  Gauge,
  Lock,
  Maximize,
  Minimize,
  Pause,
  Play,
  RotateCcw,
  RotateCw,
  SkipForward,
  SlidersHorizontal,
  Subtitles,
  Sun,
  Unlock,
  Upload,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";
import { api, detectClientCapabilities, formatDuration } from "@/api/client";
import type {
  MediaItemDetail,
  PlaybackPlanResponse,
  SubtitleTrack,
  TrickplayManifest,
} from "@/api/types";
import {
  QUALITY_PRESETS,
  usePlayerStore,
  type DrawerTab,
} from "@/stores/playerStore";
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

/**
 * Safari & Mobile-First Custom Web Player:
 * - Uses hls.js with ManagedMediaSource (iOS 17.1+ / iPadOS / macOS Safari) + Direct Play
 * - NEVER hands over to Safari's native player UI (`controls={false}`, `playsInline`, no `webkitEnterFullscreen`)
 * - Full mobile touch gestures: brightness, volume, horizontal scrub + Trickplay preview, double-tap ±10s, long-press 2x speed, screen lock
 * - Client-side ASS (jassub WASM), Blu-ray PGS (Canvas RLE), SRT/VTT + Dual Subtitles + Delay Offset + Styling
 * - Chapter markers, Track/Quality drawers, Stats for Nerds, Media Session API
 */
export function PrismPlayer({ detail, onSubtitleUploaded }: PrismPlayerProps) {
  const navigate = useNavigate();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const hlsRef = useRef<Hls | null>(null);
  const activeSessionRef = useRef<string | null>(null);
  const hideTimerRef = useRef<number | null>(null);
  const lastSavedRef = useRef<number>(0);

  // Touch gesture refs
  const touchStartRef = useRef<{
    x: number;
    y: number;
    time: number;
    mode: "none" | "seek" | "brightness" | "volume" | "longpress";
    initVal: number;
    longPressTimer: number | null;
    prevRate: number;
  } | null>(null);
  const lastTapRef = useRef<{ time: number; x: number } | null>(null);

  const [gestureHud, setGestureHud] = useState<GestureHud | null>(null);
  const [hoverTimeSec, setHoverTimeSec] = useState<number | null>(null);
  const [hoverPct, setHoverPct] = useState<number>(0);
  const [trickplay, setTrickplay] = useState<TrickplayManifest | null>(null);
  const [localSubs, setLocalSubs] = useState<SubtitleTrack[]>(detail.subtitles);
  const [uploadingSub, setUploadingSub] = useState(false);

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
    aspectMode,
    locked,
    viewportFullscreen,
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
    cycleAspectMode,
    setLocked,
    setViewportFullscreen,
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

  const item = detail.summary;
  const audioStreams = detail.streams.filter((s) => s.codec_type === "audio");
  const totalDurationSec =
    (item.duration_ms ? item.duration_ms / 1000 : 0) || duration || 0;
  const startOffsetSecs = plan?.start_offset_secs ?? 0;
  const absoluteTimeSec =
    plan?.play_method === "direct_play"
      ? currentTime
      : Math.min(totalDurationSec || Infinity, startOffsetSecs + currentTime);

  useEffect(() => {
    setLocalSubs(detail.subtitles);
  }, [detail.subtitles]);

  const stopCurrentSession = useCallback(() => {
    if (hlsRef.current) {
      hlsRef.current.destroy();
      hlsRef.current = null;
    }
    const sid = activeSessionRef.current;
    if (sid) {
      activeSessionRef.current = null;
      void api.stopSession(sid).catch(() => {});
    }
  }, []);

  const scheduleHideControls = useCallback(() => {
    if (hideTimerRef.current) window.clearTimeout(hideTimerRef.current);
    setControlsVisible(true);
    hideTimerRef.current = window.setTimeout(() => {
      if (videoRef.current && !videoRef.current.paused && !usePlayerStore.getState().activeDrawer) {
        setControlsVisible(false);
      }
    }, 3200);
  }, [setControlsVisible]);

  const persistProgress = useCallback(
    (force = false) => {
      const video = videoRef.current;
      if (!video || !Number.isFinite(video.currentTime)) return;
      const now = Date.now();
      if (!force && now - lastSavedRef.current < 8000) return;
      lastSavedRef.current = now;
      const st = usePlayerStore.getState();
      const absSec =
        st.plan?.play_method === "direct_play"
          ? video.currentTime
          : (st.plan?.start_offset_secs ?? 0) + video.currentTime;
      const durMs = Math.round(
        (item.duration_ms ?? (Number.isFinite(video.duration) ? video.duration * 1000 : 0))
      );
      const posMs = Math.round(absSec * 1000);
      const completed = durMs > 0 && posMs / durMs >= 0.94;
      void api
        .saveProgress(item.id, {
          position_ms: posMs,
          duration_ms: durMs,
          completed,
          subtitle_offset_ms: st.subtitleOffsetMs,
          preferred_audio_track: st.selectedAudioIndex,
          preferred_sub_id: st.primarySubId,
        })
        .catch(() => {});
    },
    [item.duration_ms, item.id]
  );

  // Negotiate and attach playback stream (Direct Play or CMAF HLS via hls.js / ManagedMediaSource)
  const startPlayback = useCallback(
    async (opts: {
      startSec?: number;
      quality?: string;
      audioIdx?: number | null;
      autoplay?: boolean;
    }) => {
      const video = videoRef.current;
      if (!video) return;

      stopCurrentSession();
      setBuffering(true);
      setErrorMessage(null);

      const qId = opts.quality ?? usePlayerStore.getState().qualityId;
      const preset = QUALITY_PRESETS.find((q) => q.id === qId) ?? QUALITY_PRESETS[0];
      const audioIdx =
        opts.audioIdx !== undefined ? opts.audioIdx : usePlayerStore.getState().selectedAudioIndex;
      const caps = {
        ...detectClientCapabilities(),
        max_height: preset.maxHeight,
        max_bitrate_bps: preset.maxBitrateBps,
        audio_stream_index: audioIdx,
        start_time_secs: opts.startSec ?? 0,
      };

      try {
        const resp: PlaybackPlanResponse = await api.planPlayback(item.id, caps);
        setPlan(resp);
        activeSessionRef.current = resp.session_id;

        if (resp.play_method === "direct_play") {
          video.src = resp.stream_url;
          video.load();
          const targetStart = opts.startSec ?? 0;
          if (targetStart > 0) {
            const onMeta = () => {
              video.currentTime = targetStart;
              video.removeEventListener("loadedmetadata", onMeta);
            };
            video.addEventListener("loadedmetadata", onMeta);
          }
          if (opts.autoplay) {
            void video.play().catch(() => {});
          }
        } else if (Hls.isSupported()) {
          // Use hls.js with ManagedMediaSource enabled (iOS 17.1+ Safari, macOS Safari, Chrome, Firefox)
          const hls = new Hls({
            preferManagedMediaSource: true,
            enableWorker: true,
            lowLatencyMode: false,
            xhrSetup: (xhr) => {
              xhr.withCredentials = true;
            },
          });
          hlsRef.current = hls;
          hls.loadSource(resp.stream_url);
          hls.attachMedia(video);
          hls.on(Hls.Events.MANIFEST_PARSED, () => {
            setBuffering(false);
            if (opts.autoplay) {
              void video.play().catch(() => {});
            }
          });
          hls.on(Hls.Events.ERROR, (_ev, data) => {
            if (data.fatal) {
              if (data.type === Hls.ErrorTypes.NETWORK_ERROR) {
                hls.startLoad();
              } else if (data.type === Hls.ErrorTypes.MEDIA_ERROR) {
                hls.recoverMediaError();
              } else {
                setErrorMessage(`HLS playback error: ${data.details}`);
              }
            }
          });
        } else if (video.canPlayType("application/vnd.apple.mpegurl")) {
          // Graceful fallback for older iOS Safari without ManagedMediaSource
          video.src = resp.stream_url;
          video.load();
          if (opts.autoplay) {
            void video.play().catch(() => {});
          }
        } else {
          setErrorMessage("Your browser does not support HLS/MSE playback.");
        }
      } catch (err) {
        setBuffering(false);
        setErrorMessage(`Failed to start playback: ${String(err)}`);
      }
    },
    [item.id, setBuffering, setErrorMessage, setPlan, stopCurrentSession]
  );

  // Initial load: restore user preferences, smart-select subtitle, start playback, load trickplay
  useEffect(() => {
    resetForNewItem();

    // Load user saved subtitle style preferences
    void api
      .getPreferences()
      .then((prefs) => {
        if (prefs && typeof prefs.subtitleStyle === "object" && prefs.subtitleStyle !== null) {
          setSubtitleStyle(prefs.subtitleStyle as Record<string, never>);
        }
      })
      .catch(() => {});

    // Restore per-item audio/subtitle/offset memory or smart-pick Chinese/default subtitle
    if (item.progress?.subtitle_offset_ms) {
      setSubtitleOffsetMs(item.progress.subtitle_offset_ms);
    }
    if (item.progress?.preferred_audio_track !== undefined && item.progress?.preferred_audio_track !== null) {
      setSelectedAudioIndex(item.progress.preferred_audio_track);
    }
    if (item.progress?.preferred_sub_id) {
      setPrimarySubId(item.progress.preferred_sub_id);
    } else if (detail.subtitles.length > 0) {
      const smartSub = pickSmartDefaultSubtitle(detail.subtitles);
      if (smartSub) setPrimarySubId(smartSub.id);
    }

    const resumeSec =
      item.progress && !item.progress.completed && item.progress.position_ms > 5000
        ? item.progress.position_ms / 1000
        : 0;

    void startPlayback({
      startSec: resumeSec,
      audioIdx: item.progress?.preferred_audio_track ?? null,
      autoplay: false,
    });

    // Request trickplay sprites asynchronously in background
    void api
      .getTrickplay(item.id)
      .then((m) => setTrickplay(m))
      .catch(() => setTrickplay(null));

    return () => {
      if (hideTimerRef.current) window.clearTimeout(hideTimerRef.current);
      persistProgress(true);
      stopCurrentSession();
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
    navigator.mediaSession.setActionHandler("play", () => void videoRef.current?.play());
    navigator.mediaSession.setActionHandler("pause", () => videoRef.current?.pause());
    navigator.mediaSession.setActionHandler("seekbackward", () => seekToAbsolute(absoluteTimeSec - 10));
    navigator.mediaSession.setActionHandler("seekforward", () => seekToAbsolute(absoluteTimeSec + 10));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [item.id, item.display_title]);

  const seekToAbsolute = useCallback(
    (targetSec: number) => {
      const video = videoRef.current;
      if (!video) return;
      const clamped = Math.max(0, Math.min(totalDurationSec || Infinity, targetSec));

      if (!plan || plan.play_method === "direct_play") {
        video.currentTime = clamped;
        return;
      }

      // Check if target is already within the current HLS session window
      const relTarget = clamped - plan.start_offset_secs;
      const hlsAvailableEnd =
        video.buffered.length > 0
          ? video.buffered.end(video.buffered.length - 1)
          : video.duration || 0;

      if (relTarget >= 0 && relTarget <= Math.max(hlsAvailableEnd, video.currentTime + 20)) {
        video.currentTime = relTarget;
      } else {
        // Restart on-demand HLS session directly at target timestamp!
        void startPlayback({ startSec: clamped, autoplay: !video.paused });
      }
    },
    [plan, startPlayback, totalDurationSec]
  );

  const togglePlay = useCallback(() => {
    const video = videoRef.current;
    if (!video) return;
    if (video.paused) {
      void video.play().catch((err) => setErrorMessage(`Play blocked: ${String(err)}`));
    } else {
      video.pause();
      persistProgress(true);
    }
    scheduleHideControls();
  }, [persistProgress, scheduleHideControls, setErrorMessage]);

  const toggleFullscreen = useCallback(async () => {
    const container = containerRef.current;
    if (!container) return;

    // Never call video.webkitEnterFullscreen() so Safari never takes over our player & subtitle canvases
    if (document.fullscreenElement) {
      await document.exitFullscreen().catch(() => {});
      setViewportFullscreen(false);
      return;
    }

    if (typeof container.requestFullscreen === "function") {
      try {
        await container.requestFullscreen();
        setViewportFullscreen(true);
        try {
          await (screen.orientation as unknown as { lock?: (o: string) => Promise<void> }).lock?.(
            "landscape"
          );
        } catch {
          // orientation lock optional
        }
        return;
      } catch {
        // iPhone Safari fallback: viewport fullscreen
      }
    }

    setViewportFullscreen(!viewportFullscreen);
  }, [setViewportFullscreen, viewportFullscreen]);

  // Desktop MPV-style keyboard shortcuts
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement) return;
      if (e.code === "Space" || e.key === "k") {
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
        void toggleFullscreen();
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
    seekToAbsolute,
    setMuted,
    setShowStats,
    setSubtitleOffsetMs,
    showStats,
    subtitleOffsetMs,
    toggleFullscreen,
    togglePlay,
  ]);

  // ---------------- Mobile Touch Gesture Engine ----------------
  const onTouchStart = (e: React.TouchEvent<HTMLDivElement>) => {
    if (activeDrawer || e.touches.length !== 1) return;
    const t = e.touches[0];
    const rect = containerRef.current?.getBoundingClientRect();
    if (!rect) return;

    if (locked) {
      scheduleHideControls();
      return;
    }

    const prevRate = videoRef.current?.playbackRate ?? playbackRate;
    const longPressTimer = window.setTimeout(() => {
      if (touchStartRef.current && touchStartRef.current.mode === "none") {
        touchStartRef.current.mode = "longpress";
        if (videoRef.current) videoRef.current.playbackRate = 2.0;
        setGestureHud({ label: "2.0x Speed", sublabel: "Release to restore" });
      }
    }, 380);

    touchStartRef.current = {
      x: t.clientX,
      y: t.clientY,
      time: Date.now(),
      mode: "none",
      initVal: absoluteTimeSec,
      longPressTimer,
      prevRate,
    };
  };

  const onTouchMove = (e: React.TouchEvent<HTMLDivElement>) => {
    const ts = touchStartRef.current;
    const rect = containerRef.current?.getBoundingClientRect();
    if (!ts || !rect || locked || e.touches.length !== 1) return;

    const t = e.touches[0];
    const dx = t.clientX - ts.x;
    const dy = t.clientY - ts.y;

    if (ts.mode === "none" && (Math.abs(dx) > 14 || Math.abs(dy) > 14)) {
      if (ts.longPressTimer) {
        window.clearTimeout(ts.longPressTimer);
        ts.longPressTimer = null;
      }
      if (Math.abs(dx) > Math.abs(dy)) {
        ts.mode = "seek";
        ts.initVal = absoluteTimeSec;
      } else if (ts.x - rect.left < rect.width / 2) {
        ts.mode = "brightness";
        ts.initVal = brightness;
      } else {
        ts.mode = "volume";
        ts.initVal = volume;
      }
    }

    if (ts.mode === "seek") {
      const deltaSec = (dx / rect.width) * Math.min(240, Math.max(60, totalDurationSec * 0.25));
      const target = Math.max(0, Math.min(totalDurationSec || Infinity, ts.initVal + deltaSec));
      const sign = deltaSec >= 0 ? "+" : "";
      setGestureHud({
        label: formatDuration(target * 1000),
        sublabel: `${sign}${Math.round(deltaSec)}s`,
        previewSec: target,
      });
    } else if (ts.mode === "brightness") {
      const next = Math.max(0.2, Math.min(1, ts.initVal - dy / (rect.height * 0.8)));
      setBrightness(next);
      setGestureHud({ label: `Brightness ${Math.round(next * 100)}%` });
    } else if (ts.mode === "volume") {
      const next = Math.max(0, Math.min(1, ts.initVal - dy / (rect.height * 0.8)));
      setVolume(next);
      if (videoRef.current) {
        videoRef.current.volume = next;
        videoRef.current.muted = next === 0;
        setMuted(next === 0);
      }
      setGestureHud({ label: `Volume ${Math.round(next * 100)}%` });
    }
  };

  const onTouchEnd = () => {
    const ts = touchStartRef.current;
    touchStartRef.current = null;
    if (!ts) return;

    if (ts.longPressTimer) {
      window.clearTimeout(ts.longPressTimer);
    }

    if (ts.mode === "longpress") {
      if (videoRef.current) videoRef.current.playbackRate = ts.prevRate;
      setGestureHud(null);
      return;
    }

    if (ts.mode === "seek" && gestureHud?.previewSec !== undefined) {
      seekToAbsolute(gestureHud.previewSec);
      setGestureHud(null);
      return;
    }

    if (ts.mode === "brightness" || ts.mode === "volume") {
      setGestureHud(null);
      return;
    }

    // Tap vs Double-tap left/right (±10s)
    const now = Date.now();
    const rect = containerRef.current?.getBoundingClientRect();
    if (
      lastTapRef.current &&
      now - lastTapRef.current.time < 280 &&
      rect &&
      Math.abs(ts.x - lastTapRef.current.x) < 80
    ) {
      lastTapRef.current = null;
      const relX = (ts.x - rect.left) / rect.width;
      if (relX < 0.35) {
        seekToAbsolute(absoluteTimeSec - 10);
        setGestureHud({ label: "-10s" });
        window.setTimeout(() => setGestureHud(null), 600);
      } else if (relX > 0.65) {
        seekToAbsolute(absoluteTimeSec + 10);
        setGestureHud({ label: "+10s" });
        window.setTimeout(() => setGestureHud(null), 600);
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

  const toggleDrawer = (tab: DrawerTab) => {
    setActiveDrawer(activeDrawer === tab ? null : tab);
    setControlsVisible(true);
  };

  const saveStylePrefs = (patch: Partial<typeof subtitleStyle>) => {
    setSubtitleStyle(patch);
    const merged = { ...usePlayerStore.getState().subtitleStyle, ...patch };
    void api.setPreferences({ subtitleStyle: merged }).catch(() => {});
  };

  const progressPct =
    totalDurationSec > 0 ? Math.min(100, (absoluteTimeSec / totalDurationSec) * 100) : 0;
  const bufferedAbs =
    plan?.play_method === "direct_play" ? bufferedEnd : startOffsetSecs + bufferedEnd;
  const bufferedPct =
    totalDurationSec > 0 ? Math.min(100, (bufferedAbs / totalDurationSec) * 100) : 0;

  const objectFitClass =
    aspectMode === "cover"
      ? "object-cover"
      : aspectMode === "fill"
        ? "object-fill"
        : "object-contain";

  const playMethodBadge =
    plan?.play_method === "direct_play"
      ? "Direct Play"
      : plan?.play_method === "direct_stream"
        ? `Remux (${plan.decision.target_video_codec.toUpperCase()} copy)`
        : plan
          ? `Transcode (${plan.decision.hw_backend.toUpperCase()})`
          : "Negotiating...";

  return (
    <div
      ref={containerRef}
      onMouseMove={scheduleHideControls}
      onTouchStart={onTouchStart}
      onTouchMove={onTouchMove}
      onTouchEnd={onTouchEnd}
      className={
        viewportFullscreen
          ? "fixed inset-0 z-50 flex items-center justify-center bg-black select-none touch-none"
          : "relative aspect-video w-full overflow-hidden rounded-2xl border border-zinc-800 bg-black shadow-2xl select-none touch-none"
      }
    >
      <video
        ref={videoRef}
        playsInline
        controls={false}
        preload="auto"
        onClick={() => {
          if (!locked && !activeDrawer) togglePlay();
        }}
        onTimeUpdate={(e) => {
          const v = e.currentTarget;
          const bufEnd = v.buffered.length > 0 ? v.buffered.end(v.buffered.length - 1) : 0;
          setTime(v.currentTime, v.duration || totalDurationSec, bufEnd);
          persistProgress(false);
        }}
        onPlay={() => {
          setPlaying(true);
          setBuffering(false);
        }}
        onPause={() => {
          setPlaying(false);
          persistProgress(true);
        }}
        onWaiting={() => setBuffering(true)}
        onCanPlay={() => setBuffering(false)}
        className={`h-full w-full ${objectFitClass}`}
        style={{ filter: brightness < 1 ? `brightness(${brightness})` : undefined }}
      />

      {/* Unified Client-Side Subtitle Layer (ASS jassub WASM + Blu-ray PGS Canvas + Dual SRT/VTT) */}
      <SubtitleOverlay
        videoRef={videoRef}
        itemId={item.id}
        subtitles={localSubs}
        primarySubId={primarySubId}
        secondarySubId={secondarySubId}
        absoluteTimeSec={absoluteTimeSec}
        startOffsetSecs={startOffsetSecs}
        offsetMs={subtitleOffsetMs}
        stylePrefs={subtitleStyle}
      />

      {/* Buffering spinner */}
      {buffering && !errorMessage && (
        <div className="pointer-events-none absolute inset-0 z-20 flex items-center justify-center">
          <div className="h-11 w-11 animate-spin rounded-full border-2 border-indigo-400 border-t-transparent" />
        </div>
      )}

      {/* Center Gesture HUD (with Trickplay Sprite Preview when scrubbing!) */}
      {gestureHud && (
        <div className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center">
          <div className="flex flex-col items-center gap-2 rounded-2xl border border-white/15 bg-black/80 px-5 py-3 text-white shadow-2xl backdrop-blur">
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
        <div className="pointer-events-auto absolute left-4 top-16 z-30 w-72 rounded-xl border border-white/15 bg-black/85 p-3 text-[11px] text-zinc-200 backdrop-blur">
          <div className="mb-1.5 flex items-center justify-between font-semibold text-white">
            <span>Stats for Nerds</span>
            <button type="button" onClick={() => setShowStats(false)}>
              <X className="h-3.5 w-3.5 text-zinc-400 hover:text-white" />
            </button>
          </div>
          <dl className="grid grid-cols-2 gap-y-1 text-zinc-300">
            <dt className="text-zinc-500">Play Method</dt>
            <dd className="font-medium text-indigo-300">{playMethodBadge}</dd>
            <dt className="text-zinc-500">Video</dt>
            <dd>
              {plan.decision.target_video_codec.toUpperCase()}{" "}
              {plan.decision.video_copy ? "(Copy)" : `(${plan.decision.hw_backend.toUpperCase()})`}
            </dd>
            <dt className="text-zinc-500">Audio</dt>
            <dd>
              {plan.decision.target_audio_codec.toUpperCase()}{" "}
              {plan.decision.audio_copy ? "(Copy)" : "(Transcode)"}
            </dd>
            <dt className="text-zinc-500">HDR Tonemap</dt>
            <dd>{plan.decision.hdr_tonemap ? "Active" : item.hdr_format || "SDR"}</dd>
            <dt className="text-zinc-500">Resolution</dt>
            <dd>
              {item.width}×{item.height}
            </dd>
            <dt className="text-zinc-500">Sub Offset</dt>
            <dd className="tabular-nums">{subtitleOffsetMs} ms</dd>
          </dl>
          {plan.decision.reasons.length > 0 && (
            <div className="mt-2 border-t border-white/10 pt-1.5 text-[10px] text-zinc-400">
              {plan.decision.reasons.join(" · ")}
            </div>
          )}
        </div>
      )}

      {/* Error banner */}
      {errorMessage && (
        <div className="absolute inset-x-6 top-16 z-30 rounded-xl border border-amber-500/40 bg-zinc-950/90 p-4 text-xs text-amber-200 backdrop-blur">
          {errorMessage}
        </div>
      )}

      {/* Screen Lock Pill when locked */}
      {locked && controlsVisible && (
        <div className="absolute left-4 top-1/2 z-30 -translate-y-1/2">
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation();
              setLocked(false);
            }}
            className="flex items-center gap-1.5 rounded-full border border-white/20 bg-black/75 px-3 py-2 text-xs text-white backdrop-blur"
          >
            <Unlock className="h-4 w-4" />
            Unlock
          </button>
        </div>
      )}

      {/* Main Custom Controls Chrome */}
      {!locked && (
        <div
          className={`pointer-events-none absolute inset-0 z-20 flex flex-col justify-between bg-gradient-to-t from-black/90 via-transparent to-black/70 transition-opacity duration-200 ${
            controlsVisible || !playing || activeDrawer ? "opacity-100" : "opacity-0"
          }`}
        >
          {/* Top Bar */}
          <div className="pointer-events-auto flex items-center justify-between gap-2 px-4 py-3 safe-top">
            <div className="min-w-0">
              <div className="truncate text-sm font-medium text-white">{item.display_title}</div>
              <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-zinc-300">
                <span className="rounded bg-indigo-500/30 px-1.5 py-0.5 font-medium text-indigo-200">
                  {playMethodBadge}
                </span>
                {item.hdr_format && (
                  <span className="rounded bg-amber-500/25 px-1.5 py-0.5 text-amber-200">
                    {item.hdr_format}
                  </span>
                )}
              </div>
            </div>

            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  setLocked(true);
                }}
                className="flex h-8 w-8 items-center justify-center rounded-lg text-zinc-200 hover:bg-white/15"
                title="Lock screen gestures"
              >
                <Lock className="h-4 w-4" />
              </button>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  cycleAspectMode();
                }}
                className="flex h-8 items-center gap-1 rounded-lg px-2 text-[11px] text-zinc-200 hover:bg-white/15"
                title="Aspect ratio"
              >
                <Expand className="h-3.5 w-3.5" />
                <span className="hidden uppercase sm:inline">{aspectMode}</span>
              </button>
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
          <div className="pointer-events-auto flex flex-col gap-2 px-4 pb-3 safe-bottom">
            {/* Seek Timeline with Chapter Markers & Hover Trickplay Preview */}
            <div
              className="group relative flex h-6 cursor-pointer items-center"
              onMouseMove={(e) => {
                const rect = e.currentTarget.getBoundingClientRect();
                const ratio = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
                setHoverPct(ratio * 100);
                setHoverTimeSec(ratio * totalDurationSec);
              }}
              onMouseLeave={() => setHoverTimeSec(null)}
              onClick={(e) => {
                e.stopPropagation();
                const rect = e.currentTarget.getBoundingClientRect();
                const ratio = Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width));
                seekToAbsolute(ratio * totalDurationSec);
              }}
            >
              {hoverTimeSec !== null && (
                <div
                  className="pointer-events-none absolute bottom-7 z-30 flex -translate-x-1/2 flex-col items-center gap-1 rounded-lg border border-white/15 bg-black/90 p-1.5 shadow-xl"
                  style={{ left: `${Math.max(8, Math.min(92, hoverPct))}%` }}
                >
                  {trickplay && <TrickplayPreview manifest={trickplay} timeSec={hoverTimeSec} />}
                  <span className="text-[11px] font-medium tabular-nums text-white">
                    {formatDuration(hoverTimeSec * 1000)}
                  </span>
                </div>
              )}

              <div className="relative h-1.5 w-full overflow-hidden rounded-full bg-white/25 transition-all group-hover:h-2">
                <div
                  className="absolute inset-y-0 left-0 bg-white/35"
                  style={{ width: `${bufferedPct}%` }}
                />
                <div
                  className="absolute inset-y-0 left-0 bg-indigo-500"
                  style={{ width: `${progressPct}%` }}
                />
                {/* Blu-ray / MKV chapter tick marks */}
                {totalDurationSec > 0 &&
                  detail.chapters.map((ch) => {
                    const pct = (ch.start_ms / 1000 / totalDurationSec) * 100;
                    if (pct <= 0.5 || pct >= 99.5) return null;
                    return (
                      <div
                        key={ch.index}
                        className="absolute inset-y-0 w-0.5 bg-white/80"
                        style={{ left: `${pct}%` }}
                        title={ch.title || `Chapter ${ch.index + 1}`}
                      />
                    );
                  })}
              </div>
            </div>

            {/* Action Row */}
            <div className="flex flex-wrap items-center justify-between gap-2 text-white">
              <div className="flex items-center gap-1.5 sm:gap-2.5">
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    togglePlay();
                  }}
                  className="flex h-9 w-9 items-center justify-center rounded-lg hover:bg-white/15"
                >
                  {playing ? (
                    <Pause className="h-5 w-5" />
                  ) : (
                    <Play className="h-5 w-5 fill-current" />
                  )}
                </button>
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    seekToAbsolute(absoluteTimeSec - 10);
                  }}
                  className="flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15"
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
                  className="flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15"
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
                    className="flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15"
                    title="Next episode / file"
                  >
                    <SkipForward className="h-4 w-4" />
                  </button>
                )}
                <span className="text-xs font-medium tabular-nums text-zinc-200">
                  {formatDuration(absoluteTimeSec * 1000)} / {formatDuration(totalDurationSec * 1000)}
                </span>
              </div>

              <div className="flex items-center gap-1 sm:gap-1.5">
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
                  className="flex h-8 items-center gap-1 rounded-lg px-2 text-xs font-semibold tabular-nums hover:bg-white/15"
                  title="Playback speed"
                >
                  <Gauge className="h-3.5 w-3.5" />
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
                    className={`flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15 ${
                      activeDrawer === "chapters" ? "bg-indigo-500/40 text-indigo-200" : ""
                    }`}
                    title="Chapters"
                  >
                    <Bookmark className="h-4 w-4" />
                  </button>
                )}

                {/* Subtitles Drawer */}
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    toggleDrawer("subtitles");
                  }}
                  className={`flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15 ${
                    activeDrawer === "subtitles" || primarySubId
                      ? "text-indigo-300"
                      : "text-zinc-200"
                  }`}
                  title="Subtitles & Dual-Sub Settings"
                >
                  <Subtitles className="h-4 w-4" />
                </button>

                {/* Audio Drawer */}
                {audioStreams.length > 1 && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      toggleDrawer("audio");
                    }}
                    className={`flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15 ${
                      activeDrawer === "audio" ? "bg-indigo-500/40 text-indigo-200" : ""
                    }`}
                    title="Audio tracks"
                  >
                    <Volume2 className="h-4 w-4" />
                  </button>
                )}

                {/* Quality Drawer */}
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    toggleDrawer("quality");
                  }}
                  className={`flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15 ${
                    activeDrawer === "quality" ? "bg-indigo-500/40 text-indigo-200" : ""
                  }`}
                  title="Video Quality & Transcode"
                >
                  <SlidersHorizontal className="h-4 w-4" />
                </button>

                {/* Mute (desktop) */}
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    const v = videoRef.current;
                    if (!v) return;
                    v.muted = !v.muted;
                    setMuted(v.muted);
                  }}
                  className="hidden h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15 sm:flex"
                >
                  {muted || volume === 0 ? (
                    <VolumeX className="h-4 w-4" />
                  ) : (
                    <Volume2 className="h-4 w-4" />
                  )}
                </button>

                {/* Fullscreen */}
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    void toggleFullscreen();
                  }}
                  className="flex h-8 w-8 items-center justify-center rounded-lg hover:bg-white/15"
                  aria-label="Toggle fullscreen"
                >
                  {viewportFullscreen ? (
                    <Minimize className="h-4 w-4" />
                  ) : (
                    <Maximize className="h-4 w-4" />
                  )}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* Slide-in Drawer (Quality / Audio / Dual Subtitles + Styling / Chapters) */}
      {activeDrawer && (
        <div
          onClick={(e) => e.stopPropagation()}
          className="absolute bottom-14 right-3 top-14 z-30 flex w-72 max-w-[85vw] flex-col overflow-hidden rounded-2xl border border-white/15 bg-zinc-950/95 text-xs text-zinc-100 shadow-2xl backdrop-blur-md"
        >
          <div className="flex items-center justify-between border-b border-zinc-800 px-3.5 py-2.5">
            <span className="font-semibold capitalize text-white">{activeDrawer}</span>
            <button
              type="button"
              onClick={() => setActiveDrawer(null)}
              className="text-zinc-400 hover:text-white"
            >
              <X className="h-4 w-4" />
            </button>
          </div>

          <div className="flex-1 space-y-3 overflow-y-auto p-3.5">
            {activeDrawer === "quality" && (
              <div className="space-y-1.5">
                {QUALITY_PRESETS.map((q) => (
                  <button
                    key={q.id}
                    type="button"
                    onClick={() => {
                      setQualityId(q.id);
                      setActiveDrawer(null);
                      void startPlayback({
                        startSec: absoluteTimeSec,
                        quality: q.id,
                        autoplay: playing,
                      });
                    }}
                    className={`flex w-full items-center justify-between rounded-lg px-3 py-2 text-left transition ${
                      qualityId === q.id
                        ? "bg-indigo-500/25 text-indigo-200 ring-1 ring-indigo-500/50"
                        : "hover:bg-zinc-800/80"
                    }`}
                  >
                    <span>{q.label}</span>
                  </button>
                ))}
              </div>
            )}

            {activeDrawer === "audio" && (
              <div className="space-y-1.5">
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
                      className={`flex w-full items-center justify-between rounded-lg px-3 py-2 text-left ${
                        active
                          ? "bg-indigo-500/25 text-indigo-200 ring-1 ring-indigo-500/50"
                          : "hover:bg-zinc-800/80"
                      }`}
                    >
                      <span className="truncate">{a.title || a.language || `Track #${a.index}`}</span>
                      <span className="shrink-0 text-[10px] uppercase text-zinc-400">
                        {a.codec_name} {a.channels ? `${a.channels}ch` : ""}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}

            {activeDrawer === "chapters" && (
              <div className="space-y-1">
                {detail.chapters.map((ch) => (
                  <button
                    key={ch.index}
                    type="button"
                    onClick={() => {
                      seekToAbsolute(ch.start_ms / 1000);
                      setActiveDrawer(null);
                    }}
                    className="flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-left hover:bg-zinc-800/80"
                  >
                    <span className="truncate">{ch.title || `Chapter ${ch.index + 1}`}</span>
                    <span className="shrink-0 tabular-nums text-zinc-400">
                      {formatDuration(ch.start_ms)}
                    </span>
                  </button>
                ))}
              </div>
            )}

            {activeDrawer === "subtitles" && (
              <div className="space-y-4">
                {/* Primary track */}
                <div className="space-y-1">
                  <div className="text-[11px] font-semibold text-zinc-400">Primary Subtitle</div>
                  <select
                    value={primarySubId ?? ""}
                    onChange={(e) => setPrimarySubId(e.target.value || null)}
                    className="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-white"
                  >
                    <option value="">Off</option>
                    {localSubs.map((s) => (
                      <option key={s.id} value={s.id}>
                        {formatSubLabel(s)}
                      </option>
                    ))}
                  </select>
                </div>

                {/* Secondary Dual Subtitle */}
                <div className="space-y-1">
                  <div className="text-[11px] font-semibold text-zinc-400">
                    Secondary Subtitle (Dual)
                  </div>
                  <select
                    value={secondarySubId ?? ""}
                    onChange={(e) => setSecondarySubId(e.target.value || null)}
                    className="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-xs text-white"
                  >
                    <option value="">Off</option>
                    {localSubs
                      .filter((s) => s.id !== primarySubId && !s.codec.toLowerCase().includes("pgs"))
                      .map((s) => (
                        <option key={s.id} value={s.id}>
                          {formatSubLabel(s)}
                        </option>
                      ))}
                  </select>
                </div>

                {/* Timing Delay Offset */}
                <div className="space-y-1.5">
                  <div className="flex items-center justify-between text-[11px] text-zinc-400">
                    <span>Timing Offset</span>
                    <span className="font-mono text-zinc-200">
                      {subtitleOffsetMs >= 0 ? `+${subtitleOffsetMs}` : subtitleOffsetMs} ms
                    </span>
                  </div>
                  <div className="grid grid-cols-5 gap-1">
                    {[-500, -100, 0, 100, 500].map((delta) => (
                      <button
                        key={delta}
                        type="button"
                        onClick={() =>
                          setSubtitleOffsetMs(delta === 0 ? 0 : subtitleOffsetMs + delta)
                        }
                        className="rounded bg-zinc-800 py-1 text-[10px] font-medium hover:bg-zinc-700"
                      >
                        {delta === 0 ? "Reset" : delta > 0 ? `+${delta / 1000}s` : `${delta / 1000}s`}
                      </button>
                    ))}
                  </div>
                </div>

                {/* Style Sliders */}
                <div className="space-y-2 border-t border-zinc-800 pt-3">
                  <div className="text-[11px] font-semibold text-zinc-400">Appearance (SRT/VTT)</div>
                  <label className="flex items-center justify-between gap-2">
                    <span className="text-zinc-400">Size ({subtitleStyle.fontSizePx}px)</span>
                    <input
                      type="range"
                      min={14}
                      max={40}
                      value={subtitleStyle.fontSizePx}
                      onChange={(e) => saveStylePrefs({ fontSizePx: Number(e.target.value) })}
                      className="w-28 accent-indigo-500"
                    />
                  </label>
                  <label className="flex items-center justify-between gap-2">
                    <span className="text-zinc-400">
                      Background ({Math.round(subtitleStyle.bgOpacity * 100)}%)
                    </span>
                    <input
                      type="range"
                      min={0}
                      max={1}
                      step={0.05}
                      value={subtitleStyle.bgOpacity}
                      onChange={(e) => saveStylePrefs({ bgOpacity: Number(e.target.value) })}
                      className="w-28 accent-indigo-500"
                    />
                  </label>
                  <label className="flex items-center justify-between gap-2">
                    <span className="text-zinc-400">Bottom ({subtitleStyle.bottomMarginPx}px)</span>
                    <input
                      type="range"
                      min={16}
                      max={140}
                      step={4}
                      value={subtitleStyle.bottomMarginPx}
                      onChange={(e) => saveStylePrefs({ bottomMarginPx: Number(e.target.value) })}
                      className="w-28 accent-indigo-500"
                    />
                  </label>
                </div>

                {/* Upload Subtitle */}
                <div className="border-t border-zinc-800 pt-3">
                  <label className="flex cursor-pointer items-center justify-center gap-1.5 rounded-lg border border-dashed border-zinc-700 py-2 text-xs text-zinc-300 hover:border-indigo-500 hover:text-white">
                    <Upload className="h-3.5 w-3.5" />
                    {uploadingSub ? "Uploading..." : "Upload .ass / .srt / .vtt / .sup"}
                    <input
                      type="file"
                      accept=".ass,.ssa,.srt,.vtt,.sup"
                      className="hidden"
                      disabled={uploadingSub}
                      onChange={async (e) => {
                        const file = e.target.files?.[0];
                        if (!file) return;
                        setUploadingSub(true);
                        try {
                          const track = await api.uploadSubtitle(item.id, file);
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

                {/* Brightness quick slider for desktop/mobile */}
                <div className="border-t border-zinc-800 pt-3">
                  <label className="flex items-center justify-between gap-2">
                    <span className="inline-flex items-center gap-1 text-zinc-400">
                      <Sun className="h-3.5 w-3.5" /> Brightness
                    </span>
                    <input
                      type="range"
                      min={0.2}
                      max={1}
                      step={0.05}
                      value={brightness}
                      onChange={(e) => setBrightness(Number(e.target.value))}
                      className="w-28 accent-indigo-500"
                    />
                  </label>
                </div>
              </div>
            )}
          </div>
        </div>
      )}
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
  const idx = Math.max(0, Math.min(manifest.count - 1, Math.floor(timeSec / manifest.interval_secs)));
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

function formatSubLabel(s: SubtitleTrack): string {
  const parts = [s.title || s.language || s.source, s.codec.toUpperCase()];
  if (s.source !== "embedded") parts.push(s.source);
  return parts.filter(Boolean).join(" · ");
}

function pickSmartDefaultSubtitle(subs: SubtitleTrack[]): SubtitleTrack | null {
  const score = (s: SubtitleTrack) => {
    let sc = 0;
    const lang = (s.language ?? "").toLowerCase();
    const title = (s.title ?? "").toLowerCase();
    if (lang.includes("zh") || lang.includes("chi") || title.includes("简") || title.includes("chs")) {
      sc += 100;
    }
    if (s.codec.toLowerCase() === "ass" || s.codec.toLowerCase() === "ssa") sc += 25;
    if (s.source === "external" || s.source === "uploaded") sc += 15;
    if (s.is_default) sc += 10;
    return sc;
  };
  const sorted = [...subs].sort((a, b) => score(b) - score(a));
  return score(sorted[0]) > 0 ? sorted[0] : null;
}
