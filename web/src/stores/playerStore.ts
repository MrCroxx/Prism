import { create } from "zustand";
import type { PlaybackPlanResponse, SubtitleStylePrefs } from "@/api/types";

export type DrawerTab = "quality" | "audio" | "subtitles" | "chapters" | null;
export type LandscapeRotation = 0 | 90 | -90;

export interface QualityPreset {
  id: string;
  label: string;
  sublabel?: string;
  maxHeight: number | null;
  maxBitrateBps: number | null;
}

export const QUALITY_PRESETS: QualityPreset[] = [
  { id: "auto", label: "Original", sublabel: "Uncapped", maxHeight: null, maxBitrateBps: null },
  { id: "4k-60m", label: "4K · 60M", maxHeight: 2160, maxBitrateBps: 60_000_000 },
  { id: "4k-35m", label: "4K · 35M", maxHeight: 2160, maxBitrateBps: 35_000_000 },
  { id: "1080p-20m", label: "1080P · 20M", maxHeight: 1080, maxBitrateBps: 20_000_000 },
  { id: "1080p-12m", label: "1080P · 12M", maxHeight: 1080, maxBitrateBps: 12_000_000 },
  { id: "1080p-6m", label: "1080P · 6M", maxHeight: 1080, maxBitrateBps: 6_000_000 },
  { id: "720p-4m", label: "720P · 4M", maxHeight: 720, maxBitrateBps: 4_000_000 },
  { id: "720p-2m", label: "720P · 2M", maxHeight: 720, maxBitrateBps: 2_000_000 },
  { id: "480p-1.5m", label: "480P · 1.5M", maxHeight: 480, maxBitrateBps: 1_500_000 },
];

export const DEFAULT_QUALITY_ID = "4k-60m";
const QUALITY_STORAGE_KEY = "prism:quality";

export function isValidQualityId(id: unknown): id is string {
  return typeof id === "string" && QUALITY_PRESETS.some((q) => q.id === id);
}

/**
 * Matches backend `decision.rs` equivalent 16:9 height so ultrawide cinema rips
 * (e.g. 1920x784 -> 1080, 3840x1600 -> 2160) classify into their true resolution tier.
 */
export function getEffectiveSourceHeight(
  width: number | null | undefined,
  height: number | null | undefined
): number {
  const h = height && height > 0 ? height : 1080;
  const w = width && width > 0 ? width : 1920;
  return Math.max(h, Math.round((w * 9) / 16));
}

/**
 * Filters quality presets to only show tiers that genuinely downscale or save bandwidth
 * (~10%+ below source bitrate) for the current video. Always keeps `auto` (Original) first.
 */
export function getAvailableQualityPresets(
  width: number | null | undefined,
  height: number | null | undefined,
  bitrateBps: number | null | undefined
): QualityPreset[] {
  const effHeight = getEffectiveSourceHeight(width, height);
  const srcBitrate = bitrateBps && bitrateBps > 0 ? bitrateBps : 0;

  return QUALITY_PRESETS.filter((preset) => {
    if (preset.id === "auto") return true;
    if (preset.maxHeight !== null && preset.maxHeight > effHeight + 16) {
      return false;
    }
    if (srcBitrate > 0 && preset.maxBitrateBps !== null && preset.maxBitrateBps >= srcBitrate * 0.9) {
      return false;
    }
    return true;
  });
}

/**
 * Maps a user's saved global quality ceiling onto the current video's available presets.
 * If the saved ceiling exceeds this video's source, plays at Original (`auto`) without
 * overwriting the user's saved global preference.
 */
export function resolveEffectiveQualityId(
  preferredId: string,
  available: QualityPreset[]
): string {
  return available.some((q) => q.id === preferredId) ? preferredId : "auto";
}

export function formatSourceQualitySummary(
  width: number | null | undefined,
  height: number | null | undefined,
  bitrateBps: number | null | undefined
): string | null {
  const parts: string[] = [];
  if ((width && width > 0) || (height && height > 0)) {
    const effH = getEffectiveSourceHeight(width, height);
    if (effH >= 2000) parts.push("4K");
    else if (effH >= 1400) parts.push("1440P");
    else if (effH >= 1000) parts.push("1080P");
    else if (effH >= 680) parts.push("720P");
    else parts.push(`${height ?? effH}P`);
  }
  if (bitrateBps && bitrateBps > 0) {
    const mbps = bitrateBps / 1_000_000;
    parts.push(`${mbps >= 10 ? mbps.toFixed(0) : mbps.toFixed(1)}M`);
  }
  return parts.length > 0 ? parts.join(" · ") : null;
}

export function loadSavedQualityId(): string {
  if (typeof window === "undefined") return DEFAULT_QUALITY_ID;
  try {
    const saved = localStorage.getItem(QUALITY_STORAGE_KEY);
    if (isValidQualityId(saved)) return saved;
  } catch {
    // ignore storage errors
  }
  return DEFAULT_QUALITY_ID;
}

function saveLocalQualityId(id: string): void {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem(QUALITY_STORAGE_KEY, id);
  } catch {
    // ignore storage errors
  }
}

export const SUBTITLE_STYLE_VERSION = 2;

export const DEFAULT_SUBTITLE_STYLE: SubtitleStylePrefs = {
  fontSizePx: 24,
  color: "#ffffff",
  bgOpacity: 0,
  bottomMarginPx: 44,
  outline: true,
  styleVersion: SUBTITLE_STYLE_VERSION,
};

interface PlayerState {
  playing: boolean;
  buffering: boolean;
  currentTime: number;
  duration: number;
  bufferedEnd: number;
  volume: number;
  muted: boolean;
  brightness: number;
  playbackRate: number;
  locked: boolean;
  viewportFullscreen: boolean;
  landscapeRotation: LandscapeRotation;
  controlsVisible: boolean;
  showStats: boolean;
  activeDrawer: DrawerTab;
  errorMessage: string | null;

  // Server playback plan & track selection
  plan: PlaybackPlanResponse | null;
  qualityId: string;
  selectedAudioIndex: number | null;
  primarySubId: string | null;
  secondarySubId: string | null;
  subtitleOffsetMs: number;
  subtitleStyle: SubtitleStylePrefs;

  setPlaying: (v: boolean) => void;
  setBuffering: (v: boolean) => void;
  setTime: (currentTime: number, duration: number, bufferedEnd: number) => void;
  setVolume: (volume: number) => void;
  setMuted: (muted: boolean) => void;
  setBrightness: (brightness: number) => void;
  setPlaybackRate: (rate: number) => void;
  setLocked: (locked: boolean) => void;
  setViewportFullscreen: (v: boolean) => void;
  setLandscapeRotation: (rot: LandscapeRotation) => void;
  setControlsVisible: (v: boolean) => void;
  setShowStats: (v: boolean) => void;
  setActiveDrawer: (tab: DrawerTab) => void;
  setErrorMessage: (msg: string | null) => void;

  setPlan: (plan: PlaybackPlanResponse | null) => void;
  setQualityId: (id: string) => void;
  setSelectedAudioIndex: (idx: number | null) => void;
  setPrimarySubId: (id: string | null) => void;
  setSecondarySubId: (id: string | null) => void;
  setSubtitleOffsetMs: (ms: number) => void;
  setSubtitleStyle: (patch: Partial<SubtitleStylePrefs>) => void;
  resetForNewItem: () => void;
}

export const usePlayerStore = create<PlayerState>((set) => ({
  playing: false,
  buffering: false,
  currentTime: 0,
  duration: 0,
  bufferedEnd: 0,
  volume: 1,
  muted: false,
  brightness: 1,
  playbackRate: 1,
  locked: false,
  viewportFullscreen: false,
  landscapeRotation: 0,
  controlsVisible: true,
  showStats: false,
  activeDrawer: null,
  errorMessage: null,

  plan: null,
  qualityId: loadSavedQualityId(),
  selectedAudioIndex: null,
  primarySubId: null,
  secondarySubId: null,
  subtitleOffsetMs: 0,
  subtitleStyle: DEFAULT_SUBTITLE_STYLE,

  setPlaying: (playing) => set({ playing }),
  setBuffering: (buffering) => set({ buffering }),
  setTime: (currentTime, duration, bufferedEnd) => set({ currentTime, duration, bufferedEnd }),
  setVolume: (volume) => set({ volume: Math.max(0, Math.min(1, volume)) }),
  setMuted: (muted) => set({ muted }),
  setBrightness: (brightness) => set({ brightness: Math.max(0.2, Math.min(1, brightness)) }),
  setPlaybackRate: (playbackRate) => set({ playbackRate }),
  setLocked: (locked) => set({ locked }),
  setViewportFullscreen: (viewportFullscreen) => set({ viewportFullscreen }),
  setLandscapeRotation: (landscapeRotation) => set({ landscapeRotation }),
  setControlsVisible: (controlsVisible) => set({ controlsVisible }),
  setShowStats: (showStats) => set({ showStats }),
  setActiveDrawer: (activeDrawer) => set({ activeDrawer }),
  setErrorMessage: (errorMessage) => set({ errorMessage }),

  setPlan: (plan) => set({ plan }),
  setQualityId: (qualityId) => {
    const valid = isValidQualityId(qualityId) ? qualityId : DEFAULT_QUALITY_ID;
    saveLocalQualityId(valid);
    set({ qualityId: valid });
  },
  setSelectedAudioIndex: (selectedAudioIndex) => set({ selectedAudioIndex }),
  setPrimarySubId: (primarySubId) => set({ primarySubId }),
  setSecondarySubId: (secondarySubId) => set({ secondarySubId }),
  setSubtitleOffsetMs: (subtitleOffsetMs) => set({ subtitleOffsetMs }),
  setSubtitleStyle: (patch) =>
    set((s) => ({ subtitleStyle: { ...s.subtitleStyle, ...patch } })),
  resetForNewItem: () =>
    set({
      playing: false,
      buffering: true,
      currentTime: 0,
      duration: 0,
      bufferedEnd: 0,
      playbackRate: 1,
      locked: false,
      viewportFullscreen: false,
      landscapeRotation: 0,
      controlsVisible: true,
      activeDrawer: null,
      errorMessage: null,
      plan: null,
      selectedAudioIndex: null,
      primarySubId: null,
      secondarySubId: null,
      subtitleOffsetMs: 0,
    }),
}));
