export interface TextCue {
  startSec: number;
  endSec: number;
  text: string;
}

/**
 * Unified SRT, WebVTT, MicroDVD (`.sub`), and SubViewer (`.sub`) parser for Prism's custom overlay.
 * Bypasses inconsistent browser native `::cue` rendering on Safari / iOS / Android.
 */
export function parseTextSubtitles(raw: string): TextCue[] {
  const cleaned = raw.replace(/^\uFEFF/, "").replace(/\r\n/g, "\n").replace(/\r/g, "\n");

  // Detect MicroDVD `.sub` (`{startFrame}{endFrame}Line1|Line2`)
  const microDvd = tryParseMicroDvd(cleaned);
  if (microDvd.length > 0) return microDvd;

  // Detect SubViewer `.sub` (`00:01:02.50,00:01:05.00\nLine1[br]Line2`)
  const subViewer = tryParseSubViewer(cleaned);
  if (subViewer.length > 0) return subViewer;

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

function tryParseMicroDvd(cleaned: string): TextCue[] {
  const lines = cleaned.split("\n");
  let fps = 23.976;
  const cues: TextCue[] = [];

  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (!line.startsWith("{")) continue;
    const m = line.match(/^\{(\d+)\}\{(\d+)\}(.*)$/);
    if (!m) continue;

    const startFrame = Number(m[1]);
    const endFrame = Number(m[2]);
    const body = m[3].trim();

    // Optional FPS declaration on first cue: `{1}{1}25.000`
    if (cues.length === 0 && startFrame <= 1 && endFrame <= 1) {
      const parsedFps = Number(body);
      if (Number.isFinite(parsedFps) && parsedFps >= 10 && parsedFps <= 120) {
        fps = parsedFps;
        continue;
      }
    }

    if (endFrame <= startFrame) continue;
    const text = body
      .replace(/\{[^}]*\}/g, "")
      .replace(/\|/g, "\n")
      .trim();
    if (text) {
      cues.push({
        startSec: startFrame / fps,
        endSec: endFrame / fps,
        text,
      });
    }
  }

  cues.sort((a, b) => a.startSec - b.startSec);
  return cues;
}

function tryParseSubViewer(cleaned: string): TextCue[] {
  const cues: TextCue[] = [];
  for (const block of cleaned.split(/\n{2,}/)) {
    const lines = block
      .split("\n")
      .map((l) => l.trim())
      .filter((l) => l.length > 0);
    if (lines.length < 2) continue;

    let tsIdx = -1;
    let startSec: number | null = null;
    let endSec: number | null = null;
    for (let i = 0; i < lines.length; i++) {
      const comma = lines[i].indexOf(",");
      if (comma <= 0 || lines[i].includes("-->")) continue;
      const a = parseTimestamp(lines[i].slice(0, comma).trim());
      const b = parseTimestamp(lines[i].slice(comma + 1).trim());
      if (a !== null && b !== null && b > a) {
        tsIdx = i;
        startSec = a;
        endSec = b;
        break;
      }
    }
    if (tsIdx < 0 || startSec === null || endSec === null) continue;

    const text = lines
      .slice(tsIdx + 1)
      .join("\n")
      .replace(/\[br\]/gi, "\n")
      .replace(/<[^>]+>/g, "")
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
