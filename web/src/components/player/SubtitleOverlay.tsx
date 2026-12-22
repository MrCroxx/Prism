import { useEffect, useRef, useState } from "react";
import type JASSUB from "jassub";
import { api } from "@/api/client";
import type { SubtitleStylePrefs, SubtitleTrack } from "@/api/types";
import { useI18n } from "@/i18n";
import { findActivePgsFrame, parsePgsSup, type PgsCueFrame } from "./pgsDecoder";
import { getActiveTextCues, parseTextSubtitles, type TextCue } from "./textSubParser";
import { parseVobSubBundle } from "./vobsubDecoder";

interface SubtitleOverlayProps {
  videoRef: React.RefObject<HTMLVideoElement | null>;
  itemId: string;
  subtitles: SubtitleTrack[];
  primarySubId: string | null;
  secondarySubId: string | null;
  absoluteTimeSec: number;
  startOffsetSecs: number;
  offsetMs: number;
  stylePrefs: SubtitleStylePrefs;
}

function classifySubtitle(codec: string): "ass" | "pgs" | "vobsub" | "text" {
  const c = codec.toLowerCase();
  if (c === "ass" || c === "ssa") return "ass";
  if (c === "vobsub" || c === "dvd_subtitle") return "vobsub";
  if (c === "hdmv_pgs_subtitle" || c === "pgssub" || c === "sup") return "pgs";
  return "text";
}

export function SubtitleOverlay({
  videoRef,
  itemId,
  subtitles,
  primarySubId,
  secondarySubId,
  absoluteTimeSec,
  startOffsetSecs,
  offsetMs,
  stylePrefs,
}: SubtitleOverlayProps) {
  const { t } = useI18n();
  const pgsCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const jassubRef = useRef<JASSUB | null>(null);

  const [primaryTextCues, setPrimaryTextCues] = useState<TextCue[]>([]);
  const [secondaryTextCues, setSecondaryTextCues] = useState<TextCue[]>([]);
  const [pgsFrames, setPgsFrames] = useState<PgsCueFrame[]>([]);
  const [loadingSub, setLoadingSub] = useState(false);

  const primaryTrack = subtitles.find((s) => s.id === primarySubId) ?? null;
  const secondaryTrack = subtitles.find((s) => s.id === secondarySubId) ?? null;

  // Load primary subtitle (ASS via jassub WASM, PGS via binary RLE decoder, or SRT/VTT text)
  useEffect(() => {
    let cancelled = false;

    const cleanupJassub = () => {
      if (jassubRef.current) {
        void jassubRef.current.destroy().catch(() => {});
        jassubRef.current = null;
      }
    };

    cleanupJassub();
    setPrimaryTextCues([]);
    setPgsFrames([]);

    if (!primaryTrack) return;

    const kind = classifySubtitle(primaryTrack.codec);
    const subUrl = `/api/v1/subtitles/${encodeURIComponent(primaryTrack.id)}`;

    setLoadingSub(true);
    (async () => {
      try {
        if (kind === "ass") {
          const video = videoRef.current;
          if (!video) return;

          const fontInfo = await api.getItemFonts(itemId).catch(() => ({
            fonts: [] as string[],
            fallback_url: null as string | null,
          }));
          if (cancelled) return;

          // Keep fallback CJK font ONLY in lazy `availableFonts` (NOT eager `fonts` array!)
          // so we don't force-download a 19MB system TTC font upfront on every ASS video.
          const fontsList = [...fontInfo.fonts];

          try {
            const { default: JASSUBCtor } = await import("jassub");
            if (cancelled) return;
            const instance = new JASSUBCtor({
              video,
              subUrl,
              timeOffset: startOffsetSecs + offsetMs / 1000,
              workerUrl: "/jassub/worker/worker.js",
              wasmUrl: "/jassub/wasm/jassub-worker.wasm",
              modernWasmUrl: "/jassub/wasm/jassub-worker-modern.wasm",
              wasmWorkerUrl: "/jassub/wasm/jassub-worker.js",
              modernWasmWorkerUrl: "/jassub/wasm/jassub-worker-modern.js",
              fonts: fontsList,
              availableFonts: fontInfo.fallback_url
                ? { "noto sans cjk sc": fontInfo.fallback_url, sans: fontInfo.fallback_url }
                : { sans: "/jassub/default.woff2" },
              defaultFont: fontInfo.fallback_url ? "noto sans cjk sc" : "sans",
            });
            if (cancelled) {
              void instance.destroy().catch(() => {});
              return;
            }
            jassubRef.current = instance;
          } catch {
            // Fallback to plain ASS dialogue cues on mobile browsers lacking OffscreenCanvas/WASM
            const res = await fetch(subUrl, { credentials: "include" });
            if (res.ok && !cancelled) {
              setPrimaryTextCues(parseAssDialogueAsText(await res.text()));
            }
          }
        } else if (kind === "pgs" || kind === "vobsub") {
          const res = await fetch(subUrl, { credentials: "include" });
          if (!res.ok) throw new Error("Failed to fetch bitmap subtitle");
          const buf = await res.arrayBuffer();
          if (cancelled) return;
          setPgsFrames(kind === "vobsub" ? parseVobSubBundle(buf) : parsePgsSup(buf));
        } else {
          const res = await fetch(subUrl, { credentials: "include" });
          if (!res.ok) throw new Error("Failed to fetch text subtitle");
          const text = await res.text();
          if (cancelled) return;
          setPrimaryTextCues(parseTextSubtitles(text));
        }
      } catch {
        // Silently degrade if subtitle extraction failed
      } finally {
        if (!cancelled) setLoadingSub(false);
      }
    })();

    return () => {
      cancelled = true;
      cleanupJassub();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [primaryTrack?.id, itemId]);

  // Keep jassub timeOffset synced live with seek offset + user subtitle delay adjustment
  useEffect(() => {
    if (jassubRef.current) {
      jassubRef.current.timeOffset = startOffsetSecs + offsetMs / 1000;
    }
  }, [startOffsetSecs, offsetMs]);

  // Load secondary subtitle (for dual subtitles)
  useEffect(() => {
    let cancelled = false;
    setSecondaryTextCues([]);
    if (!secondaryTrack || secondaryTrack.id === primaryTrack?.id) return;

    const kind = classifySubtitle(secondaryTrack.codec);
    if (kind === "pgs" || kind === "vobsub") return; // Secondary slot supports text/SRT/VTT/ASS-text

    const subUrl = `/api/v1/subtitles/${encodeURIComponent(secondaryTrack.id)}`;
    (async () => {
      try {
        const res = await fetch(subUrl, { credentials: "include" });
        if (!res.ok) return;
        const raw = await res.text();
        if (cancelled) return;
        if (kind === "ass") {
          setSecondaryTextCues(parseAssDialogueAsText(raw));
        } else {
          setSecondaryTextCues(parseTextSubtitles(raw));
        }
      } catch {
        // ignore
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [secondaryTrack?.id, secondaryTrack?.codec, primaryTrack?.id]);

  // Paint active Blu-ray PGS frame onto `<canvas>`
  const effectiveTime = absoluteTimeSec + offsetMs / 1000;
  useEffect(() => {
    const canvas = pgsCanvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    if (pgsFrames.length === 0) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      return;
    }

    const active = findActivePgsFrame(pgsFrames, effectiveTime);
    if (!active) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      return;
    }

    if (canvas.width !== active.videoWidth || canvas.height !== active.videoHeight) {
      canvas.width = active.videoWidth;
      canvas.height = active.videoHeight;
    }
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    for (const obj of active.objects) {
      const imgData = new ImageData(new Uint8ClampedArray(obj.rgba), obj.width, obj.height);
      ctx.putImageData(imgData, obj.x, obj.y);
    }
  }, [pgsFrames, effectiveTime]);

  const activePrimary =
    primaryTextCues.length > 0 ? getActiveTextCues(primaryTextCues, effectiveTime) : [];
  const activeSecondary =
    secondaryTextCues.length > 0 ? getActiveTextCues(secondaryTextCues, effectiveTime) : [];

  const hasBgBox = stylePrefs.bgOpacity > 0.01;
  const primaryFontPx = Math.max(1, stylePrefs.fontSizePx);
  const primaryStrokePx = Math.max(0.5, Math.round(primaryFontPx * 0.16 * 10) / 10);
  const secondaryFontPx = Math.max(1, Math.round(primaryFontPx * 0.82));
  const secondaryStrokePx = Math.max(0.5, Math.round(secondaryFontPx * 0.16 * 10) / 10);

  const outlineShadow =
    "0 2px 6px rgba(0, 0, 0, 0.88), 0 0 3px rgba(0, 0, 0, 0.92), 0 1px 2px rgba(0, 0, 0, 0.95)";
  const plainShadow = "0 2px 5px rgba(0, 0, 0, 0.85)";
  const textShadow = stylePrefs.outline ? outlineShadow : plainShadow;

  return (
    <>
      {/* Blu-ray PGS / DVD VobSub bitmap canvas layer */}
      {pgsFrames.length > 0 && (
        <canvas
          ref={pgsCanvasRef}
          className="pointer-events-none absolute inset-0 h-full w-full object-contain"
        />
      )}

      {/* Unified SRT/VTT/SUB + Dual-Subtitle DOM overlay (cinema stroke outline, no ugly box by default) */}
      {(activePrimary.length > 0 || activeSecondary.length > 0) && (
        <div
          className="pointer-events-none absolute inset-x-4 z-10 flex flex-col items-center gap-1 text-center"
          style={{ bottom: `${stylePrefs.bottomMarginPx}px` }}
        >
          {activeSecondary.map((cue, idx) => (
            <div
              key={`sec-${idx}`}
              className={`max-w-[90%] whitespace-pre-line font-semibold leading-snug tracking-[0.01em] ${
                hasBgBox ? "rounded-md px-2.5 py-0.5" : "px-2 py-0.5"
              }`}
              style={{
                fontSize: `${secondaryFontPx}px`,
                color: "#f4f4f5",
                backgroundColor: hasBgBox
                  ? `rgba(0, 0, 0, ${stylePrefs.bgOpacity})`
                  : "transparent",
                WebkitTextStroke: stylePrefs.outline
                  ? `${secondaryStrokePx}px rgba(0, 0, 0, 0.92)`
                  : undefined,
                paintOrder: stylePrefs.outline ? "stroke fill" : undefined,
                textShadow,
              }}
            >
              {cue.text}
            </div>
          ))}
          {activePrimary.map((cue, idx) => (
            <div
              key={`pri-${idx}`}
              className={`max-w-[92%] whitespace-pre-line font-semibold leading-snug tracking-[0.01em] ${
                hasBgBox ? "rounded-md px-3 py-1" : "px-2 py-0.5"
              }`}
              style={{
                fontSize: `${primaryFontPx}px`,
                color: stylePrefs.color,
                backgroundColor: hasBgBox
                  ? `rgba(0, 0, 0, ${stylePrefs.bgOpacity})`
                  : "transparent",
                WebkitTextStroke: stylePrefs.outline
                  ? `${primaryStrokePx}px rgba(0, 0, 0, 0.94)`
                  : undefined,
                paintOrder: stylePrefs.outline ? "stroke fill" : undefined,
                textShadow,
              }}
            >
              {cue.text}
            </div>
          ))}
        </div>
      )}

      {loadingSub && (
        <div className="pointer-events-none absolute right-4 top-14 z-20 rounded-md bg-black/70 px-2.5 py-1 text-[11px] text-zinc-300 backdrop-blur">
          {t("player.loadingSubs")}
        </div>
      )}
    </>
  );
}

/** Fallback text parser when an ASS track is selected in the Secondary dual-subtitle slot. */
function parseAssDialogueAsText(raw: string): TextCue[] {
  const cues: TextCue[] = [];
  for (const line of raw.split(/\r?\n/)) {
    if (!line.startsWith("Dialogue:")) continue;
    const parts = line.slice(9).split(",");
    if (parts.length < 10) continue;
    const start = parseAssTime(parts[1].trim());
    const end = parseAssTime(parts[2].trim());
    if (start === null || end === null || end <= start) continue;
    const text = parts
      .slice(9)
      .join(",")
      .replace(/\{[^}]*\}/g, "")
      .replace(/\\N|\\n/g, "\n")
      .trim();
    if (text) cues.push({ startSec: start, endSec: end, text });
  }
  cues.sort((a, b) => a.startSec - b.startSec);
  return cues;
}

function parseAssTime(ts: string): number | null {
  const p = ts.split(":");
  if (p.length !== 3) return null;
  const h = Number(p[0]);
  const m = Number(p[1]);
  const s = Number(p[2]);
  if (!Number.isFinite(h) || !Number.isFinite(m) || !Number.isFinite(s)) return null;
  return h * 3600 + m * 60 + s;
}
