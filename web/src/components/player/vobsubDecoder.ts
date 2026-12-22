import type { PgsCueFrame } from "./pgsDecoder";

/**
 * Pure TypeScript VobSub (`.idx` + `.sub` DVD SubPicture Unit) binary parser & 2-bit RLE decoder.
 * Decodes Prism's `VOBS` bundle (`[4B "VOBS"][4B trackIndex][4B idxLen][idxUtf8][subBytes]`)
 * directly into `PgsCueFrame[]` for zero-transcode `<canvas>` rendering alongside Blu-ray PGS.
 */

interface IdxCue {
  startSec: number;
  filepos: number;
}

interface ParsedIdx {
  videoWidth: number;
  videoHeight: number;
  palette: [number, number, number][]; // 16 RGB entries
  customColorsEnabled: boolean;
  customTridx: [boolean, boolean, boolean, boolean];
  customColors: [number, number, number][];
  tracks: Map<number, IdxCue[]>;
  allOffsets: number[];
}

const DEFAULT_PALETTE: [number, number, number][] = [
  [0, 0, 0],
  [240, 240, 240],
  [204, 204, 204],
  [128, 128, 128],
  [255, 255, 0],
  [0, 255, 255],
  [255, 0, 255],
  [255, 0, 0],
  [0, 255, 0],
  [0, 0, 255],
  [16, 16, 16],
  [235, 235, 235],
  [180, 180, 180],
  [100, 100, 100],
  [220, 220, 220],
  [40, 40, 40],
];

export function parseVobSubBundle(buffer: ArrayBuffer): PgsCueFrame[] {
  if (buffer.byteLength < 12) return [];
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);

  // Verify magic "VOBS"
  if (
    bytes[0] !== 0x56 ||
    bytes[1] !== 0x4f ||
    bytes[2] !== 0x42 ||
    bytes[3] !== 0x53
  ) {
    return [];
  }

  const targetTrackIndex = view.getUint32(4, false);
  const idxLen = view.getUint32(8, false);
  if (12 + idxLen > bytes.length) return [];

  const idxText = new TextDecoder("utf-8").decode(bytes.subarray(12, 12 + idxLen));
  const subBytes = bytes.subarray(12 + idxLen);

  const idx = parseIdx(idxText);
  let cues = idx.tracks.get(targetTrackIndex);
  if (!cues || cues.length === 0) {
    // Fallback to the first non-empty track if index numbering differed
    for (const list of idx.tracks.values()) {
      if (list.length > 0) {
        cues = list;
        break;
      }
    }
  }
  if (!cues || cues.length === 0) return [];

  // Map each filepos to the next known filepos in `.sub` to bound PES scanning cleanly
  const nextOffsetMap = new Map<number, number>();
  for (let i = 0; i < idx.allOffsets.length; i++) {
    const cur = idx.allOffsets[i];
    const next = i + 1 < idx.allOffsets.length ? idx.allOffsets[i + 1] : subBytes.length;
    nextOffsetMap.set(cur, next);
  }

  const frames: PgsCueFrame[] = [];

  for (let i = 0; i < cues.length; i++) {
    const cue = cues[i];
    if (cue.filepos < 0 || cue.filepos >= subBytes.length) continue;

    const boundEnd = Math.min(
      subBytes.length,
      Math.max(nextOffsetMap.get(cue.filepos) ?? subBytes.length, cue.filepos + 2048),
      cue.filepos + 256 * 1024
    );

    const spu = extractSpuPacket(subBytes, cue.filepos, boundEnd, targetTrackIndex);
    if (!spu) continue;

    const decoded = decodeSpuFrame(spu, cue.startSec, idx);
    if (!decoded) continue;

    // Close previous frame if its endSec overlapped or was open-ended
    if (frames.length > 0) {
      const prev = frames[frames.length - 1];
      if (prev.endSec === Number.POSITIVE_INFINITY || prev.endSec > decoded.startSec) {
        prev.endSec = Math.max(prev.startSec + 0.05, decoded.startSec);
      }
    }

    frames.push(decoded);
  }

  // Cap final open-ended frame to +6s
  if (frames.length > 0) {
    const last = frames[frames.length - 1];
    if (last.endSec === Number.POSITIVE_INFINITY) {
      last.endSec = last.startSec + 6;
    }
  }

  frames.sort((a, b) => a.startSec - b.startSec);
  return frames;
}

function parseIdx(text: string): ParsedIdx {
  let videoWidth = 720;
  let videoHeight = 480;
  const palette: [number, number, number][] = DEFAULT_PALETTE.map((c) => [...c]);
  let customColorsEnabled = false;
  const customTridx: [boolean, boolean, boolean, boolean] = [false, false, false, false];
  const customColors: [number, number, number][] = [
    [0, 0, 0],
    [255, 255, 255],
    [128, 128, 128],
    [0, 0, 0],
  ];

  let globalOffsetSec = 0;
  let currentTrackIndex = 0;
  let trackDelaySec = 0;
  const tracks = new Map<number, IdxCue[]>();
  const offsetSet = new Set<number>();

  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim().replace(/^\uFEFF/, "");
    if (!line || line.startsWith("#")) continue;

    const colon = line.indexOf(":");
    if (colon < 0) continue;
    const key = line.slice(0, colon).trim().toLowerCase();
    const val = line.slice(colon + 1).trim();

    if (key === "size") {
      const m = val.match(/(\d+)\s*x\s*(\d+)/i);
      if (m) {
        const w = Number(m[1]);
        const h = Number(m[2]);
        if (w > 0 && h > 0) {
          videoWidth = w;
          videoHeight = h;
        }
      }
    } else if (key === "palette") {
      const hexes = val.split(",").map((s) => s.trim());
      for (let i = 0; i < Math.min(16, hexes.length); i++) {
        const rgb = parseHexRgb(hexes[i]);
        if (rgb) palette[i] = rgb;
      }
    } else if (key === "custom colors") {
      customColorsEnabled = val.toUpperCase().startsWith("ON");
      const trMatch = val.match(/tridx:\s*([01]{4})/i);
      if (trMatch) {
        for (let i = 0; i < 4; i++) {
          customTridx[i] = trMatch[1][i] === "1";
        }
      }
      const colMatch = val.match(/colors:\s*([0-9a-fA-F,\s]+)/i);
      if (colMatch) {
        const cols = colMatch[1].split(",").map((s) => s.trim());
        for (let i = 0; i < Math.min(4, cols.length); i++) {
          const rgb = parseHexRgb(cols[i]);
          if (rgb) customColors[i] = rgb;
        }
      }
    } else if (key === "time offset") {
      const ms = Number(val);
      if (Number.isFinite(ms)) globalOffsetSec = ms / 1000;
    } else if (key === "id") {
      const idxMatch = val.match(/index:\s*(\d+)/i);
      currentTrackIndex = idxMatch ? Number(idxMatch[1]) : tracks.size;
      trackDelaySec = 0;
      if (!tracks.has(currentTrackIndex)) {
        tracks.set(currentTrackIndex, []);
      }
    } else if (key === "delay") {
      const d = parseIdxTimestamp(val);
      if (d !== null) trackDelaySec += d;
    } else if (key === "timestamp") {
      const m = val.match(/^([+-]?\d+:\d+:\d+[:.]\d+)\s*,\s*filepos:\s*([0-9a-fA-F]+)/i);
      if (!m) continue;
      const ts = parseIdxTimestamp(m[1]);
      const filepos = Number.parseInt(m[2], 16);
      if (ts === null || !Number.isFinite(filepos)) continue;

      let list = tracks.get(currentTrackIndex);
      if (!list) {
        list = [];
        tracks.set(currentTrackIndex, list);
      }
      list.push({
        startSec: Math.max(0, ts + globalOffsetSec + trackDelaySec),
        filepos,
      });
      offsetSet.add(filepos);
    }
  }

  const allOffsets = Array.from(offsetSet).sort((a, b) => a - b);
  return {
    videoWidth,
    videoHeight,
    palette,
    customColorsEnabled,
    customTridx,
    customColors,
    tracks,
    allOffsets,
  };
}

function parseHexRgb(hex: string): [number, number, number] | null {
  const clean = hex.replace(/^#/, "").trim();
  if (clean.length < 6) return null;
  const r = Number.parseInt(clean.slice(0, 2), 16);
  const g = Number.parseInt(clean.slice(2, 4), 16);
  const b = Number.parseInt(clean.slice(4, 6), 16);
  if (!Number.isFinite(r) || !Number.isFinite(g) || !Number.isFinite(b)) return null;
  return [r, g, b];
}

function parseIdxTimestamp(raw: string): number | null {
  const trimmed = raw.trim();
  const sign = trimmed.startsWith("-") ? -1 : 1;
  const unsigned = trimmed.replace(/^[+-]/, "");
  const parts = unsigned.split(/[:.]/);
  if (parts.length !== 4) return null;
  const h = Number(parts[0]);
  const m = Number(parts[1]);
  const s = Number(parts[2]);
  const ms = Number(parts[3]);
  if (![h, m, s, ms].every(Number.isFinite)) return null;
  return sign * (h * 3600 + m * 60 + s + ms / 1000);
}

/**
 * Extracts and reassembles one DVD SPU packet from MPEG-2 Program Stream packs starting at `startOffset`.
 */
function extractSpuPacket(
  sub: Uint8Array,
  startOffset: number,
  endOffset: number,
  targetTrackIndex: number
): Uint8Array | null {
  const chunks: Uint8Array[] = [];
  let totalLen = 0;
  let expectedSize = 0;
  let lockedSubstream: number | null = null;
  let pos = startOffset;

  while (pos + 6 <= endOffset) {
    if (sub[pos] !== 0x00 || sub[pos + 1] !== 0x00 || sub[pos + 2] !== 0x01) {
      pos += 1;
      continue;
    }

    const streamId = sub[pos + 3];
    if (streamId === 0xba) {
      // MPEG Pack Header
      if (pos + 14 <= endOffset && (sub[pos + 4] & 0xc0) === 0x40) {
        const stuffing = sub[pos + 13] & 0x07;
        pos += 14 + stuffing;
      } else {
        pos += 12;
      }
      continue;
    }

    if (streamId === 0xbd) {
      // Private Stream 1 (DVD Subpicture PES)
      const pesLen = (sub[pos + 4] << 8) | sub[pos + 5];
      const pesEnd = Math.min(endOffset, pos + 6 + pesLen);
      let payloadStart = pos + 6;

      if (payloadStart + 3 <= pesEnd && (sub[payloadStart] & 0xc0) === 0x80) {
        // MPEG-2 PES header
        const headerDataLen = sub[payloadStart + 2];
        payloadStart += 3 + headerDataLen;
      } else {
        // MPEG-1 PES header
        while (payloadStart < pesEnd && sub[payloadStart] === 0xff) payloadStart += 1;
        if (payloadStart + 2 <= pesEnd && (sub[payloadStart] & 0xc0) === 0x40) payloadStart += 2;
        if (payloadStart < pesEnd) {
          const ptsFlags = sub[payloadStart] & 0xf0;
          if (ptsFlags === 0x20) payloadStart += 5;
          else if (ptsFlags === 0x30) payloadStart += 10;
          else if (sub[payloadStart] === 0x0f) payloadStart += 1;
        }
      }

      if (payloadStart < pesEnd) {
        const substreamId = sub[payloadStart];
        if (substreamId >= 0x20 && substreamId <= 0x3f) {
          if (lockedSubstream === null) {
            // Prefer exact `0x20 + targetTrackIndex`, otherwise lock onto the substream at this cue's filepos
            lockedSubstream =
              substreamId === 0x20 + targetTrackIndex ? substreamId : substreamId;
          }
          if (substreamId === lockedSubstream) {
            const data = sub.subarray(payloadStart + 1, pesEnd);
            if (data.length > 0) {
              chunks.push(data);
              totalLen += data.length;
              if (expectedSize === 0 && totalLen >= 2) {
                const firstTwo = readFirstTwoBytes(chunks);
                expectedSize = (firstTwo[0] << 8) | firstTwo[1];
                if (expectedSize < 4 || expectedSize > 256 * 1024) {
                  return null;
                }
              }
              if (expectedSize > 0 && totalLen >= expectedSize) {
                break;
              }
            }
          }
        }
      }

      pos = pesEnd;
      continue;
    }

    if (streamId >= 0xbb) {
      const len = (sub[pos + 4] << 8) | sub[pos + 5];
      pos += 6 + len;
      continue;
    }

    pos += 1;
  }

  if (chunks.length === 0 || totalLen < 4) return null;

  const outLen = expectedSize > 0 ? Math.min(totalLen, expectedSize) : totalLen;
  const spu = new Uint8Array(outLen);
  let cursor = 0;
  for (const c of chunks) {
    const take = Math.min(c.length, outLen - cursor);
    if (take <= 0) break;
    spu.set(c.subarray(0, take), cursor);
    cursor += take;
  }
  return spu;
}

function readFirstTwoBytes(chunks: Uint8Array[]): [number, number] {
  let b0 = 0;
  let b1 = 0;
  let got = 0;
  for (const c of chunks) {
    for (let i = 0; i < c.length && got < 2; i++) {
      if (got === 0) b0 = c[i];
      else b1 = c[i];
      got += 1;
    }
    if (got >= 2) break;
  }
  return [b0, b1];
}

function decodeSpuFrame(
  spu: Uint8Array,
  cueStartSec: number,
  idx: ParsedIdx
): PgsCueFrame | null {
  if (spu.length < 4) return null;
  const ctrlStart = (spu[2] << 8) | spu[3];
  if (ctrlStart < 4 || ctrlStart >= spu.length) return null;

  let colorMap: [number, number, number, number] = [0, 1, 2, 3];
  let alphaMap: [number, number, number, number] = [0, 15, 15, 15];
  let x1 = 0;
  let x2 = 0;
  let y1 = 0;
  let y2 = 0;
  let topOffset = 0;
  let bottomOffset = 0;
  let startDelaySec = 0;
  let stopDelaySec: number | null = null;
  let hasArea = false;
  let hasOffsets = false;

  let ctrlPos = ctrlStart;
  let safety = 0;
  while (ctrlPos + 4 <= spu.length && safety < 64) {
    safety += 1;
    const delayTicks = (spu[ctrlPos] << 8) | spu[ctrlPos + 1];
    const nextCtrl = (spu[ctrlPos + 2] << 8) | spu[ctrlPos + 3];
    const delaySec = (delayTicks * 1024) / 90_000;

    let p = ctrlPos + 4;
    while (p < spu.length) {
      const cmd = spu[p++];
      if (cmd === 0xff) {
        break;
      } else if (cmd === 0x00 || cmd === 0x01) {
        startDelaySec = delaySec;
      } else if (cmd === 0x02) {
        stopDelaySec = delaySec;
      } else if (cmd === 0x03) {
        if (p + 2 > spu.length) break;
        const b0 = spu[p++];
        const b1 = spu[p++];
        // DVD SPU nibble order: e2 (pixel 3), e1 (pixel 2), p (pixel 1), b (pixel 0)
        colorMap = [b1 & 0x0f, (b1 >> 4) & 0x0f, b0 & 0x0f, (b0 >> 4) & 0x0f];
      } else if (cmd === 0x04) {
        if (p + 2 > spu.length) break;
        const b0 = spu[p++];
        const b1 = spu[p++];
        alphaMap = [b1 & 0x0f, (b1 >> 4) & 0x0f, b0 & 0x0f, (b0 >> 4) & 0x0f];
      } else if (cmd === 0x05) {
        if (p + 6 > spu.length) break;
        const b0 = spu[p++];
        const b1 = spu[p++];
        const b2 = spu[p++];
        const b3 = spu[p++];
        const b4 = spu[p++];
        const b5 = spu[p++];
        x1 = (b0 << 4) | (b1 >> 4);
        x2 = ((b1 & 0x0f) << 8) | b2;
        y1 = (b3 << 4) | (b4 >> 4);
        y2 = ((b4 & 0x0f) << 8) | b5;
        hasArea = true;
      } else if (cmd === 0x06) {
        if (p + 4 > spu.length) break;
        topOffset = (spu[p] << 8) | spu[p + 1];
        bottomOffset = (spu[p + 2] << 8) | spu[p + 3];
        p += 4;
        hasOffsets = true;
      } else if (cmd === 0x07) {
        // CHG_COLCON: 2-byte length (includes the 2 length bytes itself)
        if (p + 2 > spu.length) break;
        const colconSize = (spu[p] << 8) | spu[p + 1];
        if (colconSize < 2) break;
        p += colconSize;
      } else {
        break;
      }
    }

    if (nextCtrl <= ctrlPos || nextCtrl >= spu.length) break;
    ctrlPos = nextCtrl;
  }

  if (!hasArea || !hasOffsets) return null;
  const width = x2 - x1 + 1;
  const height = y2 - y1 + 1;
  if (width <= 0 || height <= 0 || width > 4096 || height > 4096) return null;

  // Build 4-entry RGBA lookup table for pixel values 0..3
  const lut = new Uint8ClampedArray(16);
  let hasVisiblePixel = false;
  for (let c = 0; c < 4; c++) {
    let rgb: [number, number, number];
    let alpha: number;
    if (idx.customColorsEnabled) {
      // `.idx` custom colors/tridx are ordered [3, 2, 1, 0] (emphasis2, emphasis1, pattern, background)
      const ci = 3 - c;
      rgb = idx.customColors[ci] ?? [255, 255, 255];
      alpha = idx.customTridx[ci] ? 0 : 255;
    } else {
      rgb = idx.palette[colorMap[c]] ?? [255, 255, 255];
      alpha = alphaMap[c] * 17;
    }
    lut[c * 4] = rgb[0];
    lut[c * 4 + 1] = rgb[1];
    lut[c * 4 + 2] = rgb[2];
    lut[c * 4 + 3] = alpha;
    if (alpha > 0) hasVisiblePixel = true;
  }
  if (!hasVisiblePixel) return null;

  const rgba = new Uint8ClampedArray(width * height * 4);
  decodeInterlacedField(spu, topOffset, ctrlStart, rgba, width, height, 0, lut);
  decodeInterlacedField(spu, bottomOffset, ctrlStart, rgba, width, height, 1, lut);

  const startSec = cueStartSec + startDelaySec;
  const endSec =
    stopDelaySec !== null && stopDelaySec > startDelaySec
      ? cueStartSec + stopDelaySec
      : Number.POSITIVE_INFINITY;

  return {
    startSec,
    endSec,
    videoWidth: Math.max(idx.videoWidth, x2 + 1),
    videoHeight: Math.max(idx.videoHeight, y2 + 1),
    objects: [
      {
        x: x1,
        y: y1,
        width,
        height,
        rgba,
      },
    ],
  };
}

function decodeInterlacedField(
  spu: Uint8Array,
  startByteOffset: number,
  endByteOffset: number,
  rgba: Uint8ClampedArray,
  width: number,
  height: number,
  startRow: number,
  lut: Uint8ClampedArray
): void {
  if (startByteOffset <= 0 || startByteOffset >= spu.length) return;
  const maxNibbles = Math.min(spu.length, endByteOffset) * 2;
  let nibblePos = startByteOffset * 2;

  const readNibble = (): number => {
    if (nibblePos >= maxNibbles) return 0;
    const byte = spu[nibblePos >> 1];
    const val = (nibblePos & 1) === 0 ? (byte >> 4) & 0x0f : byte & 0x0f;
    nibblePos += 1;
    return val;
  };

  for (let y = startRow; y < height && nibblePos < maxNibbles; y += 2) {
    let x = 0;
    while (x < width && nibblePos < maxNibbles) {
      let code = readNibble();
      if (code < 4) {
        code = (code << 4) | readNibble();
        if (code < 16) {
          code = (code << 4) | readNibble();
          if (code < 64) {
            code = (code << 4) | readNibble();
          }
        }
      }

      const color = code & 0x03;
      let run = code >> 2;
      if (run === 0) {
        // Fill remainder of current scanline
        run = width - x;
      }

      const count = Math.min(run, width - x);
      const lBase = color * 4;
      const r = lut[lBase];
      const g = lut[lBase + 1];
      const b = lut[lBase + 2];
      const a = lut[lBase + 3];

      if (a > 0) {
        let dst = (y * width + x) * 4;
        for (let k = 0; k < count; k++) {
          rgba[dst] = r;
          rgba[dst + 1] = g;
          rgba[dst + 2] = b;
          rgba[dst + 3] = a;
          dst += 4;
        }
      }
      x += count;
    }

    // DVD RLE byte-aligns at the end of every scanline
    if ((nibblePos & 1) !== 0) {
      nibblePos += 1;
    }
  }
}
