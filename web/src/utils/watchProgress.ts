import type { WatchProgress } from "@/api/types";

const STORAGE_KEY = "prism:watch_progress";
const MAX_ENTRIES = 200;

export interface LocalProgressEntry {
  position_ms: number;
  duration_ms: number;
  completed: boolean;
  updated_at_ms: number;
}

type ProgressMap = Record<string, LocalProgressEntry>;

function readMap(): ProgressMap {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object") return {};
    return parsed as ProgressMap;
  } catch {
    return {};
  }
}

function writeMap(map: ProgressMap): void {
  try {
    const entries = Object.entries(map);
    if (entries.length > MAX_ENTRIES) {
      entries.sort((a, b) => b[1].updated_at_ms - a[1].updated_at_ms);
      const trimmed: ProgressMap = {};
      for (const [k, v] of entries.slice(0, MAX_ENTRIES)) {
        trimmed[k] = v;
      }
      localStorage.setItem(STORAGE_KEY, JSON.stringify(trimmed));
      return;
    }
    localStorage.setItem(STORAGE_KEY, JSON.stringify(map));
  } catch {
    // ignore quota / private-mode storage errors
  }
}

export function getLocalProgress(itemId: string): LocalProgressEntry | null {
  const entry = readMap()[itemId];
  if (!entry || !Number.isFinite(entry.position_ms)) return null;
  return entry;
}

export function saveLocalProgress(
  itemId: string,
  entry: Omit<LocalProgressEntry, "updated_at_ms">
): void {
  const map = readMap();
  map[itemId] = {
    position_ms: Math.max(0, Math.round(entry.position_ms)),
    duration_ms: Math.max(0, Math.round(entry.duration_ms)),
    completed: Boolean(entry.completed),
    updated_at_ms: Date.now(),
  };
  writeMap(map);
}

export function clearLocalProgress(itemId: string): void {
  const map = readMap();
  if (itemId in map) {
    delete map[itemId];
    writeMap(map);
  }
}

/**
 * Resolves the best resume timestamp (in seconds) by merging server progress and
 * localStorage progress (preferring whichever was saved more recently).
 * Resumes any previously played position (> 1s) as long as it isn't within the final 5s.
 */
export function resolveResumeSeconds(
  serverProgress: WatchProgress | null | undefined,
  localProgress: LocalProgressEntry | null,
  itemDurationMs: number | null | undefined
): number {
  const serverUpdatedMs = serverProgress?.updated_at
    ? Date.parse(serverProgress.updated_at) || 0
    : 0;

  let winner: { position_ms: number; duration_ms: number; completed: boolean } | null = null;
  if (serverProgress && localProgress) {
    winner = localProgress.updated_at_ms >= serverUpdatedMs ? localProgress : serverProgress;
  } else if (localProgress) {
    winner = localProgress;
  } else if (serverProgress) {
    winner = serverProgress;
  }

  if (!winner || winner.position_ms <= 1000) return 0;

  const totalMs = itemDurationMs || winner.duration_ms || 0;
  // Only restart from 0 when the video genuinely reached the very end (<= 5s remaining)
  if (totalMs > 0 && totalMs - winner.position_ms <= 5000) {
    return 0;
  }

  return winner.position_ms / 1000;
}
