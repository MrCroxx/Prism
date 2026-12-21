export interface TextCue {
  startSec: number;
  endSec: number;
  text: string;
}

/**
 * Unified SRT & WebVTT parser for Prism's custom subtitle overlay.
 * Bypasses inconsistent browser native `::cue` rendering on Safari / iOS / Android.
 */
export function parseTextSubtitles(raw: string): TextCue[] {
  const cleaned = raw.replace(/^\uFEFF/, "").replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const blocks = cleaned.split(/\n{2,}/);
  const cues: TextCue[] = [];

  for (const block of blocks) {
    const lines = block
      .split("\n")
      .map((l) => l.trimEnd())
      .filter((l) => l.length > 0);
    if (lines.length === 0) continue;
    if (lines[0].startsWith("WEBVTT") || lines[0].startsWith("NOTE") || lines[0].startsWith("STYLE")) {
      continue;
    }

    let timeLineIdx = 0;
    if (!lines[0].includes("-->") && lines.length > 1 && lines[1].includes("-->")) {
      timeLineIdx = 1;
    }
    const timeLine = lines[timeLineIdx];
    if (!timeLine || !timeLine.includes("-->")) continue;

    const [startRaw, endRaw] = timeLine.split("-->").map((s) => s.trim().split(/\s+/)[0]);
    const startSec = parseTimestamp(startRaw);
    const endSec = parseTimestamp(endRaw);
    if (startSec === null || endSec === null || endSec <= startSec) continue;

    const text = lines
      .slice(timeLineIdx + 1)
      .join("\n")
      // Strip HTML/ASS inline tags cleanly while preserving line breaks
      .replace(/<[^>]+>/g, "")
      .replace(/\{[^}]+\}/g, "")
      .trim();

    if (text) {
      cues.push({ startSec, endSec, text });
    }
  }

  cues.sort((a, b) => a.startSec - b.startSec);
  return cues;
}

function parseTimestamp(ts: string): number | null {
  const normalized = ts.replace(",", ".");
  const parts = normalized.split(":");
  if (parts.length === 3) {
    const h = Number(parts[0]);
    const m = Number(parts[1]);
    const s = Number(parts[2]);
    if (Number.isFinite(h) && Number.isFinite(m) && Number.isFinite(s)) {
      return h * 3600 + m * 60 + s;
    }
  } else if (parts.length === 2) {
    const m = Number(parts[0]);
    const s = Number(parts[1]);
    if (Number.isFinite(m) && Number.isFinite(s)) {
      return m * 60 + s;
    }
  }
  return null;
}

export function getActiveTextCues(cues: TextCue[], timeSec: number): TextCue[] {
  const active: TextCue[] = [];
  for (const cue of cues) {
    if (cue.startSec > timeSec) break;
    if (cue.endSec >= timeSec) {
      active.push(cue);
    }
  }
  return active;
}
