/**
 * Pure TypeScript Blu-ray PGS (`.sup`) binary parser & RLE bitmap decoder.
 * Enables client-side `<canvas>` rendering of Blu-ray graphical subtitles directly in Safari /
 * Chrome / Firefox with ZERO server-side video burn-in transcoding.
 */

export interface PgsObjectBitmap {
  x: number;
  y: number;
  width: number;
  height: number;
  rgba: Uint8ClampedArray;
}

interface LazyPgsObjectSpec {
  x: number;
  y: number;
  width: number;
  height: number;
  rle: Uint8Array[];
}

export interface PgsCueFrame {
  startSec: number;
  endSec: number;
  videoWidth: number;
  videoHeight: number;
  /** Pre-decoded bitmaps (used by VobSub) — PGS leaves this empty and decodes lazily on demand. */
  objects: PgsObjectBitmap[];
  /** Lightweight lazy RLE references for PGS frames (avoids allocating hundreds of MB upfront). */
  lazyPgs?: {
    palette: Uint8ClampedArray;
    specs: LazyPgsObjectSpec[];
  };
}

// Small bounded LRU cache of decoded RGBA bitmaps so scrubbing/pausing is instant while
// keeping total bitmap RAM under a few MB even on 50 MB / 3000-frame Blu-ray PGS tracks.
const MAX_DECODED_PGS_CACHE = 12;
const decodedPgsCache = new Map<PgsCueFrame, PgsObjectBitmap[]>();

export function resolvePgsFrameBitmaps(frame: PgsCueFrame): PgsObjectBitmap[] {
  if (!frame.lazyPgs) return frame.objects;
  const cached = decodedPgsCache.get(frame);
  if (cached) {
    // Refresh LRU order
    decodedPgsCache.delete(frame);
    decodedPgsCache.set(frame, cached);
    return cached;
  }

  const { palette, specs } = frame.lazyPgs;
  const bitmaps: PgsObjectBitmap[] = [];
  for (const s of specs) {
    bitmaps.push({
      x: s.x,
      y: s.y,
      width: s.width,
      height: s.height,
      rgba: decodePgsRle(s.rle, s.width, s.height, palette),
    });
  }

  decodedPgsCache.set(frame, bitmaps);
  if (decodedPgsCache.size > MAX_DECODED_PGS_CACHE) {
    const oldestKey = decodedPgsCache.keys().next().value;
    if (oldestKey) decodedPgsCache.delete(oldestKey);
  }
  return bitmaps;
}

interface RawCompositionObject {
  objectId: number;
  x: number;
  y: number;
}

interface RawOdsBuffer {
  width: number;
  height: number;
  rle: Uint8Array[];
}

export function parsePgsSup(buffer: ArrayBuffer): PgsCueFrame[] {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);
  let offset = 0;

  const frames: PgsCueFrame[] = [];
  let videoWidth = 1920;
  let videoHeight = 1080;
  let currentPtsSec = 0;
  let compObjects: RawCompositionObject[] = [];
  const palettes = new Map<number, Uint8ClampedArray>();
  const paletteSnapshots = new Map<number, Uint8ClampedArray>();
  let activePaletteId = 0;
  const odsMap = new Map<number, RawOdsBuffer>();

  while (offset + 13 <= bytes.length) {
    // Magic "PG" (0x50, 0x47)
    if (bytes[offset] !== 0x50 || bytes[offset + 1] !== 0x47) {
      offset += 1;
      continue;
    }
    const pts90k = view.getUint32(offset + 2, false);
    const segType = bytes[offset + 10];
    const segSize = view.getUint16(offset + 11, false);
    const payloadStart = offset + 13;
    const payloadEnd = payloadStart + segSize;
    if (payloadEnd > bytes.length) break;

    if (segType === 0x16 && segSize >= 11) {
      // PCS: Presentation Composition Segment
      currentPtsSec = pts90k / 90_000;
      videoWidth = view.getUint16(payloadStart, false) || 1920;
      videoHeight = view.getUint16(payloadStart + 2, false) || 1080;
      const compState = bytes[payloadStart + 7];
      activePaletteId = bytes[payloadStart + 9];
      const numCompObjects = bytes[payloadStart + 10];

      // Epoch start (0x80) resets cached palettes/objects
      if (compState === 0x80) {
        palettes.clear();
        paletteSnapshots.clear();
        odsMap.clear();
      }

      compObjects = [];
      let cur = payloadStart + 11;
      for (let i = 0; i < numCompObjects && cur + 8 <= payloadEnd; i++) {
        const objectId = view.getUint16(cur, false);
        const flags = bytes[cur + 3];
        const x = view.getUint16(cur + 4, false);
        const y = view.getUint16(cur + 6, false);
        compObjects.push({ objectId, x, y });
        cur += (flags & 0x80) !== 0 ? 16 : 8;
      }
    } else if (segType === 0x14 && segSize >= 2) {
      // PDS: Palette Definition Segment (YCrCb -> RGBA)
      const paletteId = bytes[payloadStart];
      let palette = palettes.get(paletteId);
      if (!palette) {
        palette = new Uint8ClampedArray(256 * 4);
        palettes.set(paletteId, palette);
      }
      let cur = payloadStart + 2;
      while (cur + 5 <= payloadEnd) {
        const idx = bytes[cur];
        const y = bytes[cur + 1];
        const cr = bytes[cur + 2];
        const cb = bytes[cur + 3];
        const alpha = bytes[cur + 4];
        const r = Math.round(y + 1.402 * (cr - 128));
        const g = Math.round(y - 0.344136 * (cb - 128) - 0.714136 * (cr - 128));
        const b = Math.round(y + 1.772 * (cb - 128));
        const base = idx * 4;
        palette[base] = Math.max(0, Math.min(255, r));
        palette[base + 1] = Math.max(0, Math.min(255, g));
        palette[base + 2] = Math.max(0, Math.min(255, b));
        palette[base + 3] = alpha;
        cur += 5;
      }
      paletteSnapshots.delete(paletteId);
    } else if (segType === 0x15 && segSize >= 4) {
      // ODS: Object Definition Segment
      const objectId = view.getUint16(payloadStart, false);
      const seqFlag = bytes[payloadStart + 3];
      const isFirst = (seqFlag & 0x80) !== 0;

      if (isFirst && segSize >= 11) {
        const width = view.getUint16(payloadStart + 7, false);
        const height = view.getUint16(payloadStart + 9, false);
        odsMap.set(objectId, {
          width,
          height,
          rle: [bytes.subarray(payloadStart + 11, payloadEnd)],
        });
      } else {
        const existing = odsMap.get(objectId);
        if (existing) {
          existing.rle.push(bytes.subarray(payloadStart + 4, payloadEnd));
        }
      }
    } else if (segType === 0x80) {
      // END of Display Set: close previous frame's endSec and emit new frame if non-empty
      if (frames.length > 0 && frames[frames.length - 1].endSec === Number.POSITIVE_INFINITY) {
        frames[frames.length - 1].endSec = currentPtsSec;
      }

      if (compObjects.length > 0) {
        const palette = palettes.get(activePaletteId);
        const specs: LazyPgsObjectSpec[] = [];
        if (palette) {
          for (const co of compObjects) {
            const ods = odsMap.get(co.objectId);
            if (!ods || ods.width <= 0 || ods.height <= 0) continue;
            specs.push({
              x: co.x,
              y: co.y,
              width: ods.width,
              height: ods.height,
              rle: ods.rle.slice(),
            });
          }
        }
        if (specs.length > 0 && palette) {
          let snapshot = paletteSnapshots.get(activePaletteId);
          if (!snapshot) {
            snapshot = new Uint8ClampedArray(palette);
            paletteSnapshots.set(activePaletteId, snapshot);
          }
          frames.push({
            startSec: currentPtsSec,
            endSec: Number.POSITIVE_INFINITY,
            videoWidth,
            videoHeight,
            objects: [],
            lazyPgs: {
              palette: snapshot,
              specs,
            },
          });
        }
      }
    }

    offset = payloadEnd;
  }

  // Cap final open-ended frame to +6 seconds
  if (frames.length > 0 && frames[frames.length - 1].endSec === Number.POSITIVE_INFINITY) {
    frames[frames.length - 1].endSec = frames[frames.length - 1].startSec + 6;
  }

  return frames;
}

function decodePgsRle(
  chunks: Uint8Array[],
  width: number,
  height: number,
  palette: Uint8ClampedArray
): Uint8ClampedArray {
  let totalLen = 0;
  for (const c of chunks) totalLen += c.length;
  const rle = new Uint8Array(totalLen);
  let pos = 0;
  for (const c of chunks) {
    rle.set(c, pos);
    pos += c.length;
  }

  const out = new Uint8ClampedArray(width * height * 4);
  let x = 0;
  let y = 0;
  let i = 0;

  const drawRun = (colorIdx: number, count: number) => {
    const pBase = colorIdx * 4;
    const r = palette[pBase];
    const g = palette[pBase + 1];
    const b = palette[pBase + 2];
    const a = palette[pBase + 3];
    for (let k = 0; k < count && x < width && y < height; k++) {
      const dst = (y * width + x) * 4;
      out[dst] = r;
      out[dst + 1] = g;
      out[dst + 2] = b;
      out[dst + 3] = a;
      x += 1;
    }
  };

  while (i < rle.length && y < height) {
    const b1 = rle[i++];
    if (b1 !== 0) {
      drawRun(b1, 1);
      continue;
    }
    if (i >= rle.length) break;
    const b2 = rle[i++];
    if (b2 === 0) {
      // End of line
      x = 0;
      y += 1;
    } else if ((b2 & 0xc0) === 0x00) {
      // L pixels of color 0
      drawRun(0, b2 & 0x3f);
    } else if ((b2 & 0xc0) === 0x40) {
      // ((b2 & 0x3f) << 8 | b3) pixels of color 0
      const b3 = i < rle.length ? rle[i++] : 0;
      drawRun(0, ((b2 & 0x3f) << 8) | b3);
    } else if ((b2 & 0xc0) === 0x80) {
      // (b2 & 0x3f) pixels of color b3
      const color = i < rle.length ? rle[i++] : 0;
      drawRun(color, b2 & 0x3f);
    } else {
      // ((b2 & 0x3f) << 8 | b3) pixels of color b4
      const b3 = i < rle.length ? rle[i++] : 0;
      const color = i < rle.length ? rle[i++] : 0;
      drawRun(color, ((b2 & 0x3f) << 8) | b3);
    }
  }

  return out;
}

export function findActivePgsFrame(frames: PgsCueFrame[], timeSec: number): PgsCueFrame | null {
  // Binary search by startSec
  let lo = 0;
  let hi = frames.length - 1;
  let match = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (frames[mid].startSec <= timeSec) {
      match = mid;
      lo = mid + 1;
    } else {
      hi = mid - 1;
    }
  }
  if (match >= 0 && timeSec < frames[match].endSec) {
    return frames[match];
  }
  return null;
}
