import { useEffect, useRef, useState } from "react";
import type JASSUB from "jassub";
import { api } from "@/api/client";
import type { SubtitleStylePrefs, SubtitleTrack } from "@/api/types";
import { useI18n } from "@/i18n";
import {
  findActivePgsFrame,
  parsePgsSup,
  resolvePgsFrameBitmaps,
  type PgsCueFrame,
} from "./pgsDecoder";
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
  const timeOffsetRef = useRef<number>(startOffsetSecs + offsetMs / 1000);
  const lastPaintedPgsRef = useRef<PgsCueFrame | null | undefined>(undefined);
  const windowStateRef = useRef<{
    subId: string;
    kind: "ass" | "pgs" | "vobsub" | "text";
    complete: boolean;
    winStart: number;
    winEnd: number;
    fetchingWindow: boolean;
  } | null>(null);
  const seekWindowAbortRef = useRef<AbortController | null>(null);
  timeOffsetRef.current = startOffsetSecs + offsetMs / 1000;

  const [primaryTextCues, setPrimaryTextCues] = useState<TextCue[]>([]);
  const [secondaryTextCues, setSecondaryTextCues] = useState<TextCue[]>([]);
  const [activePrimary, setActivePrimary] = useState<TextCue[]>([]);
  const [activeSecondary, setActiveSecondary] = useState<TextCue[]>([]);
  const [pgsFrames, setPgsFrames] = useState<PgsCueFrame[]>([]);
  const [loadingSub, setLoadingSub] = useState(false);

  const latestMetaRef = useRef({
    absoluteTimeSec,
    startOffsetSecs,
    offsetMs,
    pgsFrames,
    primaryTextCues,
    secondaryTextCues,
  });
  latestMetaRef.current = {
    absoluteTimeSec,
    startOffsetSecs,
    offsetMs,
    pgsFrames,
    primaryTextCues,
    secondaryTextCues,
  };

  const primaryTrack = subtitles.find((s) => s.id === primarySubId) ?? null;
  const secondaryTrack = subtitles.find((s) => s.id === secondarySubId) ?? null;

  // Load primary subtitle with two-phase progressive fast-start:
  // 1. For embedded tracks, fetch a ~4-minute window around the current playhead (<1s even on cold 10GB+ MKVs or 50MB PGS!)
  // 2. If partial (`X-Prism-Subtitle-Complete: 0`), silently upgrade to the full track in the background.
  useEffect(() => {
    let cancelled = false;
    const ac = new AbortController();

    const cleanupJassub = () => {
      if (jassubRef.current) {
        void jassubRef.current.destroy().catch(() => {});
        jassubRef.current = null;
      }
    };

    cleanupJassub();
    seekWindowAbortRef.current?.abort();
    seekWindowAbortRef.current = null;
    windowStateRef.current = null;
    setPrimaryTextCues([]);
    setPgsFrames([]);

    if (!primaryTrack) {
      setLoadingSub(false);
      return;
    }

    const kind = classifySubtitle(primaryTrack.codec);
    const subUrl = `/api/v1/subtitles/${encodeURIComponent(primaryTrack.id)}`;
    const useFastWindow =
      primaryTrack.source === "embedded" && (kind === "pgs" || kind === "ass" || kind === "text");
    const initSec = Math.max(0, Math.floor(latestMetaRef.current.absoluteTimeSec || 0));
    const WINDOW_SECS = 240;
    const initialUrl = useFastWindow
      ? `${subUrl}?window_start=${initSec}&window_secs=${WINDOW_SECS}`
      : subUrl;

    setLoadingSub(true);
    (async () => {
      try {
        if (kind === "ass") {
          const video = videoRef.current;
          if (!video) return;

          const [fontInfo, subRes] = await Promise.all([
            api.getItemFonts(itemId).catch(() => ({
              fonts: [] as string[],
              fallback_url: null as string | null,
            })),
            fetch(initialUrl, { credentials: "include", signal: ac.signal }),
          ]);
          if (cancelled || !subRes.ok) return;

          const isComplete = subRes.headers.get("X-Prism-Subtitle-Complete") !== "0";
          const initialContent = await subRes.text();
          if (cancelled) return;

          windowStateRef.current = {
            subId: primaryTrack.id,
            kind,
            complete: isComplete,
            winStart: Math.max(0, initSec - 5),
            winEnd: initSec + WINDOW_SECS,
            fetchingWindow: false,
          };

          // Keep fallback CJK font ONLY in lazy `availableFonts` (NOT eager `fonts` array!)
          // so we don't force-download a 19MB system TTC font upfront on every ASS video.
          const fontsList = [...fontInfo.fonts];
          let usedFallbackText = false;

          try {
            const { default: JASSUBCtor } = await import("jassub");
            if (cancelled) return;
            const instance = new JASSUBCtor({
              video,
              subContent: initialContent,
              timeOffset: timeOffsetRef.current,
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
            instance.timeOffset = timeOffsetRef.current;
            jassubRef.current = instance;
          } catch {
            usedFallbackText = true;
            if (!cancelled) {
              setPrimaryTextCues(parseAssDialogueAsText(initialContent));
            }
          }

          if (!cancelled) setLoadingSub(false);

          // Phase 2: silently fetch full ASS track in background and hot-swap via `setTrack`
          if (!isComplete && !cancelled) {
            void fetch(subUrl, { credentials: "include", signal: ac.signal })
              .then(async (fullRes) => {
                if (!fullRes.ok || cancelled) return;
                const fullText = await fullRes.text();
                if (cancelled) return;
                if (windowStateRef.current?.subId === primaryTrack.id) {
                  windowStateRef.current.complete = true;
                }
                if (usedFallbackText || !jassubRef.current) {
                  setPrimaryTextCues(parseAssDialogueAsText(fullText));
                } else {
                  const inst = jassubRef.current;
                  await inst.ready;
                  if (!cancelled && jassubRef.current === inst) {
                    await inst.renderer.setTrack(fullText);
                  }
                }
              })
              .catch(() => {});
          }
          return;
        } else if (kind === "pgs" || kind === "vobsub") {
          const res = await fetch(initialUrl, { credentials: "include", signal: ac.signal });
          if (!res.ok) throw new Error("Failed to fetch bitmap subtitle");
          const isComplete = res.headers.get("X-Prism-Subtitle-Complete") !== "0";
          const buf = await res.arrayBuffer();
          if (cancelled) return;

          windowStateRef.current = {
            subId: primaryTrack.id,
            kind,
            complete: isComplete,
            winStart: Math.max(0, initSec - 10),
            winEnd: initSec + WINDOW_SECS,
            fetchingWindow: false,
          };
          setPgsFrames(kind === "vobsub" ? parseVobSubBundle(buf) : parsePgsSup(buf));
          setLoadingSub(false);

          // Phase 2: silently fetch full PGS file in background (parsed lazily with <5ms / ~1MB overhead)
          if (kind === "pgs" && !isComplete && !cancelled) {
            void fetch(subUrl, { credentials: "include", signal: ac.signal })
              .then(async (fullRes) => {
                if (!fullRes.ok || cancelled) return;
                const fullBuf = await fullRes.arrayBuffer();
                if (cancelled) return;
                if (windowStateRef.current?.subId === primaryTrack.id) {
                  windowStateRef.current.complete = true;
                }
                setPgsFrames(parsePgsSup(fullBuf));
              })
              .catch(() => {});
          }
          return;
        } else {
          const res = await fetch(initialUrl, { credentials: "include", signal: ac.signal });
          if (!res.ok) throw new Error("Failed to fetch text subtitle");
          const isComplete = res.headers.get("X-Prism-Subtitle-Complete") !== "0";
          const text = await res.text();
          if (cancelled) return;

          windowStateRef.current = {
            subId: primaryTrack.id,
            kind,
            complete: isComplete,
            winStart: Math.max(0, initSec - 5),
            winEnd: initSec + WINDOW_SECS,
            fetchingWindow: false,
          };
          setPrimaryTextCues(parseTextSubtitles(text));
          setLoadingSub(false);

          if (!isComplete && !cancelled) {
            void fetch(subUrl, { credentials: "include", signal: ac.signal })
              .then(async (fullRes) => {
                if (!fullRes.ok || cancelled) return;
                const fullText = await fullRes.text();
                if (cancelled) return;
                if (windowStateRef.current?.subId === primaryTrack.id) {
                  windowStateRef.current.complete = true;
                }
                setPrimaryTextCues(parseTextSubtitles(fullText));
              })
              .catch(() => {});
          }
          return;
        }
      } catch {
        // Silently degrade if subtitle extraction failed or aborted
      } finally {
        if (!cancelled) setLoadingSub(false);
      }
    })();

    return () => {
      cancelled = true;
      ac.abort();
      seekWindowAbortRef.current?.abort();
      seekWindowAbortRef.current = null;
      cleanupJassub();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [primaryTrack?.id, itemId]);

  // If the user seeks outside the active fast-start window before full background load finishes,
  // immediately grab a tiny fresh window around the new playhead (<1s) so subtitles never lag.
  useEffect(() => {
    const ws = windowStateRef.current;
    if (!ws || ws.complete || ws.fetchingWindow || !primaryTrack || ws.subId !== primaryTrack.id) {
      return;
    }
    const t = absoluteTimeSec;
    if (t >= ws.winStart && t <= ws.winEnd - 15) {
      return;
    }
    ws.fetchingWindow = true;
    seekWindowAbortRef.current?.abort();
    const ac = new AbortController();
    seekWindowAbortRef.current = ac;

    const reqStart = Math.max(0, Math.floor(t));
    const WINDOW_SECS = 240;
    const url = `/api/v1/subtitles/${encodeURIComponent(primaryTrack.id)}?window_start=${reqStart}&window_secs=${WINDOW_SECS}`;

    void fetch(url, { credentials: "include", signal: ac.signal })
      .then(async (res) => {
        if (!res.ok || ac.signal.aborted) return;
        const cur = windowStateRef.current;
        if (!cur || cur.subId !== primaryTrack.id || cur.complete) return;
        const complete = res.headers.get("X-Prism-Subtitle-Complete") !== "0";
        cur.winStart = Math.max(0, reqStart - 10);
        cur.winEnd = reqStart + WINDOW_SECS;
        if (complete) cur.complete = true;

        if (cur.kind === "pgs") {
          const buf = await res.arrayBuffer();
          if (ac.signal.aborted || windowStateRef.current?.complete && !complete) return;
          setPgsFrames(parsePgsSup(buf));
        } else if (cur.kind === "ass") {
          const txt = await res.text();
          if (ac.signal.aborted || windowStateRef.current?.complete && !complete) return;
          const inst = jassubRef.current;
          if (inst) {
            await inst.ready;
            if (!ac.signal.aborted && jassubRef.current === inst) {
              await inst.renderer.setTrack(txt);
            }
          } else {
            setPrimaryTextCues(parseAssDialogueAsText(txt));
          }
        } else if (cur.kind === "text") {
          const txt = await res.text();
          if (ac.signal.aborted || windowStateRef.current?.complete && !complete) return;
          setPrimaryTextCues(parseTextSubtitles(txt));
        }
      })
      .catch(() => {})
      .finally(() => {
        if (windowStateRef.current?.subId === primaryTrack.id) {
          windowStateRef.current.fetchingWindow = false;
        }
      });
  }, [absoluteTimeSec, primaryTrack?.id]);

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

  // Frame-accurate PGS/VobSub canvas & SRT/VTT cue sync:
  // Polls `video.currentTime` at display refresh rate while playing (avoiding HTML5 `<video>`
  // `timeupdate`'s ~250ms jitter), and only repaints or updates React state when active cues change.
  const paintAndSyncRef = useRef<() => void>(() => {});
  paintAndSyncRef.current = () => {
    const m = latestMetaRef.current;
    const v = videoRef.current;
    const liveTime =
      v && !v.paused && Number.isFinite(v.currentTime)
        ? m.startOffsetSecs + v.currentTime
        : m.absoluteTimeSec;
    const effectiveTime = liveTime + m.offsetMs / 1000;

    // 1. Paint active Blu-ray PGS / DVD VobSub bitmap frame only when frame changes
    const canvas = pgsCanvasRef.current;
    if (canvas) {
      const active =
        m.pgsFrames.length > 0 ? findActivePgsFrame(m.pgsFrames, effectiveTime) : null;
      if (active !== lastPaintedPgsRef.current) {
        lastPaintedPgsRef.current = active;
        const ctx = canvas.getContext("2d");
        if (ctx) {
          if (!active) {
            ctx.clearRect(0, 0, canvas.width, canvas.height);
          } else {
            if (canvas.width !== active.videoWidth || canvas.height !== active.videoHeight) {
              canvas.width = active.videoWidth;
              canvas.height = active.videoHeight;
            }
            ctx.clearRect(0, 0, canvas.width, canvas.height);
            for (const obj of resolvePgsFrameBitmaps(active)) {
              const imgData = new ImageData(new Uint8ClampedArray(obj.rgba), obj.width, obj.height);
              ctx.putImageData(imgData, obj.x, obj.y);
            }
          }
        }
      }
    }

    // 2. Sync SRT/VTT/ASS-fallback text cues only when the active cue set changes
    const nextPri =
      m.primaryTextCues.length > 0 ? getActiveTextCues(m.primaryTextCues, effectiveTime) : [];
    setActivePrimary((prev) => (sameCueList(prev, nextPri) ? prev : nextPri));

    const nextSec =
      m.secondaryTextCues.length > 0
        ? getActiveTextCues(m.secondaryTextCues, effectiveTime)
        : [];
    setActiveSecondary((prev) => (sameCueList(prev, nextSec) ? prev : nextSec));
  };

  useEffect(() => {
    lastPaintedPgsRef.current = undefined;
  }, [pgsFrames]);

  // Immediate sync on scrub, pause, track change, or offset change
  useEffect(() => {
    paintAndSyncRef.current();
  }, [absoluteTimeSec, startOffsetSecs, offsetMs, pgsFrames, primaryTextCues, secondaryTextCues]);

  // Steady rAF loop while playing (no listener churn on 4Hz `timeupdate`)
  useEffect(() => {
    const hasOverlaySubs =
      pgsFrames.length > 0 || primaryTextCues.length > 0 || secondaryTextCues.length > 0;
    if (!hasOverlaySubs) return;

    let rafId: number | null = null;
    const tick = () => {
      paintAndSyncRef.current();
      const v = videoRef.current;
      if (v && !v.paused && !v.ended) {
        rafId = window.requestAnimationFrame(tick);
      } else {
        rafId = null;
      }
    };

    const startLoop = () => {
      if (rafId === null) {
        rafId = window.requestAnimationFrame(tick);
      }
    };

    const onSeeked = () => paintAndSyncRef.current();

    const v = videoRef.current;
    if (v) {
      if (!v.paused && !v.ended) startLoop();
      v.addEventListener("play", startLoop);
      v.addEventListener("playing", startLoop);
      v.addEventListener("seeked", onSeeked);
    }

    return () => {
      if (rafId !== null) window.cancelAnimationFrame(rafId);
      if (v) {
        v.removeEventListener("play", startLoop);
        v.removeEventListener("playing", startLoop);
        v.removeEventListener("seeked", onSeeked);
      }
    };
  }, [videoRef, pgsFrames, primaryTextCues, secondaryTextCues]);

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

function sameCueList(a: TextCue[], b: TextCue[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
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
