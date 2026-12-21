import { formatCompactBytes, formatDuration, resolutionLabel } from "@/api/client";
import type { FolderEntry, MediaItemSummary } from "@/api/types";

interface CollidableEntry {
  key: string;
  titleKey: string;
  rawName: string;
  path: string;
  libraryName: string | null;
  hdrFormat: string | null;
  res: string | null;
  codec: string | null;
  size: number;
  durationMs: number | null;
  itemCount: number | null;
}

const VIDEO_EXT_RE = /\.(mkv|mp4|m4v|mov|avi|wmv|webm|ts|m2ts|mts|flv|mpg|mpeg|rmvb)$/i;

function normalizeTitleKey(s: string): string {
  return s
    .toLowerCase()
    .replace(/[\s._\-:：/\\|()[\]【】]/g, "");
}

function tokenizeRawName(raw: string): string[] {
  const stem = raw.replace(VIDEO_EXT_RE, "");
  return stem
    .split(/[\s._\-[\]()【】/\\|]+/)
    .map((t) => t.trim())
    .filter((t) => t.length > 0);
}

function shortHdrLabel(hdr: string | null): string | null {
  if (!hdr) return null;
  const low = hdr.toLowerCase();
  if (low.includes("hdr10+") && (low.includes("dv") || low.includes("dolby"))) return "DV+HDR10+";
  if (low.includes("hdr") && (low.includes("dv") || low.includes("dolby"))) return "DV+HDR";
  if (low.includes("dolby") || low === "dv") return "DV";
  if (low.includes("hdr10+")) return "HDR10+";
  if (low.includes("hdr")) return "HDR";
  if (low.includes("hlg")) return "HLG";
  return hdr;
}

function normalizeDisplayToken(tok: string): string {
  const low = tok.toLowerCase();
  if (low === "h265" || low === "hevc" || low === "x265") return tok.toUpperCase() === "HEVC" ? "HEVC" : tok;
  if (low === "dv" || low === "dovi") return "DV";
  if (low === "hdr" || low === "hdr10" || low === "hdr10+" || low === "hlg") return tok.toUpperCase();
  if (low === "atmos") return "Atmos";
  if (low === "remux") return "REMUX";
  return tok;
}

/**
 * Computes exact distinguishing cues ONLY for cards that collide on the same display title
 * within the current view. Unique cards receive no entry in the returned map (zero clutter).
 */
export function computeCollisionDiffs(
  folders: FolderEntry[],
  items: MediaItemSummary[]
): Map<string, string[]> {
  const result = new Map<string, string[]>();
  const groups = new Map<string, CollidableEntry[]>();

  for (const f of folders) {
    const titleKey = normalizeTitleKey(f.display_name);
    if (!titleKey) continue;
    const entry: CollidableEntry = {
      key: `f:${f.library_id}:${f.path}`,
      titleKey,
      rawName: f.name,
      path: f.path,
      libraryName: f.library_name,
      hdrFormat: f.hdr_format,
      res: resolutionLabel(f.width, f.height),
      codec: f.video_codec?.toUpperCase() ?? null,
      size: f.total_size,
      durationMs: null,
      itemCount: f.item_count,
    };
    const arr = groups.get(titleKey);
    if (arr) arr.push(entry);
    else groups.set(titleKey, [entry]);
  }

  for (const it of items) {
    const titleKey = normalizeTitleKey(it.display_title);
    if (!titleKey) continue;
    const entry: CollidableEntry = {
      key: `m:${it.id}`,
      titleKey,
      rawName: it.file_name,
      path: it.rel_path || it.file_name,
      libraryName: it.library_name,
      hdrFormat: it.hdr_format,
      res: resolutionLabel(it.width, it.height),
      codec: it.video_codec?.toUpperCase() ?? null,
      size: it.file_size,
      durationMs: it.duration_ms,
      itemCount: null,
    };
    const arr = groups.get(titleKey);
    if (arr) arr.push(entry);
    else groups.set(titleKey, [entry]);
  }

  for (const group of groups.values()) {
    if (group.length < 2) continue;

    // 1. Token-level diff across raw filenames / folder names
    const tokenLists = group.map((e) => tokenizeRawName(e.rawName));
    const tokenSets = tokenLists.map((list) => new Set(list.map((t) => t.toLowerCase())));

    const commonTokens = new Set<string>();
    for (const tok of tokenSets[0]) {
      if (tokenSets.every((s) => s.has(tok))) {
        commonTokens.add(tok);
      }
    }

    const uniqueByEntry: string[][] = tokenLists.map((list) => {
      const seen = new Set<string>();
      const uniq: string[] = [];
      for (const tok of list) {
        const low = tok.toLowerCase();
        if (commonTokens.has(low) || seen.has(low)) continue;
        seen.add(low);
        uniq.push(normalizeDisplayToken(tok));
      }
      return uniq;
    });

    // Check if HDR differs across the group (handles strict subset cases like DV+HDR vs DV)
    const hdrLabels = group.map((e) => shortHdrLabel(e.hdrFormat));
    const distinctHdrs = new Set(hdrLabels.map((h) => h ?? "SDR"));
    const hdrDiffers = distinctHdrs.size > 1;

    // Check if resolution differs
    const distinctRes = new Set(group.map((e) => e.res ?? ""));
    const resDiffers = distinctRes.size > 1;

    // Check if library/source differs
    const distinctLibs = new Set(group.map((e) => e.libraryName ?? ""));
    const libDiffers = distinctLibs.size > 1;

    // Check differing path segments (excluding the final filename if identical)
    const pathSegments = group.map((e) =>
      e.path
        .split("/")
        .map((s) => s.trim())
        .filter(Boolean)
    );
    const parentSegments = pathSegments.map((segs) => segs.slice(0, -1));
    const commonParents = new Set<string>();
    if (parentSegments[0]) {
      for (const seg of parentSegments[0]) {
        const low = seg.toLowerCase();
        if (parentSegments.every((ps) => ps.some((s) => s.toLowerCase() === low))) {
          commonParents.add(low);
        }
      }
    }

    // Build final diff tags for each entry in the collision group
    for (let i = 0; i < group.length; i++) {
      const entry = group[i];
      const cues: string[] = [];
      const seen = new Set<string>();
      const addCue = (c: string | null | undefined) => {
        const v = c?.trim();
        if (!v) return;
        const k = v.toLowerCase();
        if (seen.has(k)) return;
        seen.add(k);
        cues.push(v);
      };

      // Prioritize clean HDR diff when one is a strict subset (e.g., DV+HDR vs DV)
      if (hdrDiffers) {
        const myHdr = hdrLabels[i];
        if (myHdr) {
          addCue(myHdr === "DV" ? "DV only" : myHdr);
        } else {
          addCue("SDR");
        }
      }

      if (resDiffers && entry.res) {
        addCue(entry.res);
      }

      for (const tok of uniqueByEntry[i]) {
        if (cues.length >= 4) break;
        // Skip redundant DV/HDR/res tokens if already covered clearly above
        const low = tok.toLowerCase();
        if (hdrDiffers && (low === "dv" || low === "hdr" || low === "hdr10" || low === "hdr10+")) {
          continue;
        }
        if (resDiffers && (low === "2160p" || low === "1080p" || low === "720p" || low === "4k")) {
          continue;
        }
        addCue(tok);
      }

      // If still empty (identical filenames, e.g., duplicate file in two folders or two disks), diff source & path!
      if (cues.length === 0) {
        if (libDiffers && entry.libraryName) {
          addCue(entry.libraryName);
        }
        const diffDirs = parentSegments[i].filter((seg) => !commonParents.has(seg.toLowerCase()));
        if (diffDirs.length > 0) {
          addCue(diffDirs.join("/"));
        } else if (parentSegments[i].length === 0 && parentSegments.some((ps) => ps.length > 0)) {
          addCue("Root");
        }
      }

      // Final fallback: exact size / duration / item count
      if (cues.length === 0) {
        if (entry.size > 0) addCue(formatCompactBytes(entry.size));
        if (entry.durationMs) addCue(formatDuration(entry.durationMs));
        if (entry.itemCount !== null) addCue(`${entry.itemCount} files`);
      }

      if (cues.length > 0) {
        result.set(entry.key, cues.slice(0, 4));
      }
    }
  }

  return result;
}
