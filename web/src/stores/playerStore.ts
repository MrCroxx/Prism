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
  { id: "480p-1.5m", label: "480P · 1.5M", maxHeight: 480, maxBitrateBps: 1_500_000 },
];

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
  qualityId: "auto",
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
  setQualityId: (qualityId) => set({ qualityId }),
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
      qualityId: "auto",
      selectedAudioIndex: null,
      primarySubId: null,
      secondarySubId: null,
      subtitleOffsetMs: 0,
    }),
}));
