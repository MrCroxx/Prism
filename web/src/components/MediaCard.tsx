import { Link } from "@tanstack/react-router";
import { Check, Disc3, Film, Folder, Play } from "lucide-react";
import {
  formatBytes,
  formatCompactBytes,
  formatDuration,
  resolutionLabel,
} from "@/api/client";
import type { FolderEntry, MediaItemSummary } from "@/api/types";
import {
  FolderCardMenu,
  MediaCardMenu,
  type FolderMenuAction,
  type MediaMenuAction,
} from "@/components/MediaActionMenu";
import { useI18n } from "@/i18n";

function formatTopBadge(
  isBluray: boolean,
  hdrFormat: string | null,
  res: string | null
): string | null {
  if (isBluray) return "BDMV";
  if (hdrFormat) {
    const low = hdrFormat.toLowerCase();
    if (low.includes("hdr10+") && (low.includes("dv") || low.includes("dolby"))) return "DV·HDR10+";
    if (low.includes("hdr") && (low.includes("dv") || low.includes("dolby"))) return "DV·HDR";
    if (low.includes("dolby") || low === "dv") return "DV";
    if (low.includes("hdr10+")) return "HDR10+";
    return "HDR";
  }
  if (res === "4K") return "4K";
  return null;
}

function shortCodecLabel(codec: string | null): string | null {
  if (!codec) return null;
  const low = codec.toLowerCase();
  if (low === "hevc" || low === "h265") return "HEVC";
  if (low === "h264" || low === "avc") return "H264";
  if (low === "av1") return "AV1";
  return codec.toUpperCase();
}

function buildItemVersionParts(
  item: MediaItemSummary,
  topTag: string | null,
  excludeLower: Set<string>
): string[] {
  const parts: string[] = [];
  const seen = new Set<string>(excludeLower);
  const add = (val: string | null | undefined) => {
    const trimmed = val?.trim();
    if (!trimmed) return;
    const key = trimmed.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    parts.push(trimmed);
  };

  if (item.year) add(String(item.year));

  for (const tag of (item.version_tags ?? []).slice(0, 3)) {
    if (topTag && tag.toLowerCase() === topTag.toLowerCase()) continue;
    add(tag);
  }

  const res = resolutionLabel(item.width, item.height);
  if (res && res !== topTag) {
    add(res);
  }

  const size = formatCompactBytes(item.file_size);
  if (size) add(size);

  return parts;
}

function buildFolderVersionParts(
  folder: FolderEntry,
  topTag: string | null,
  excludeLower: Set<string>
): string[] {
  const parts: string[] = [];
  const seen = new Set<string>(excludeLower);
  const add = (val: string | null | undefined) => {
    const trimmed = val?.trim();
    if (!trimmed) return;
    const key = trimmed.toLowerCase();
    if (seen.has(key)) return;
    seen.add(key);
    parts.push(trimmed);
  };

  if (folder.year) add(String(folder.year));

  const res = resolutionLabel(folder.width, folder.height);
  if (res && res !== topTag) {
    add(res);
  }

  for (const tag of (folder.version_tags ?? []).slice(0, 3)) {
    if (topTag && tag.toLowerCase() === topTag.toLowerCase()) continue;
    add(tag);
  }

  const codec = shortCodecLabel(folder.video_codec);
  if (codec && parts.length < 4) {
    add(codec);
  }

  const size = formatCompactBytes(folder.total_size);
  if (size) add(size);

  return parts;
}

export function MediaCard({
  item,
  showRawFilename = false,
  diffTags = [],
  isAdmin = false,
  groupCount = 0,
  activeGroup = null,
  showOpenFolder = true,
  onMenuAction,
}: {
  item: MediaItemSummary;
  showRawFilename?: boolean;
  diffTags?: string[];
  isAdmin?: boolean;
  groupCount?: number;
  activeGroup?: { id: string; name: string } | null;
  showOpenFolder?: boolean;
  onMenuAction?: (action: MediaMenuAction) => void;
}) {
  const { t } = useI18n();
  const res = resolutionLabel(item.width, item.height);
  const isCompleted = Boolean(item.progress?.completed);
  const progressPct =
    item.progress && !item.progress.completed && item.progress.duration_ms > 0
      ? Math.min(100, Math.round((item.progress.position_ms / item.progress.duration_ms) * 100))
      : 0;

  const imgSrc =
    item.meta_status === "matched" && item.has_poster
      ? `/api/v1/items/${encodeURIComponent(item.id)}/poster`
      : item.has_thumb
        ? `/api/v1/items/${encodeURIComponent(item.id)}/thumb`
        : null;

  const topTag = formatTopBadge(item.is_bluray, item.hdr_format, res);
  const diffLower = new Set(diffTags.map((d) => d.toLowerCase()));
  const versionParts = buildItemVersionParts(item, topTag, diffLower);
  const rawTooltip = [
    item.library_name ? `[${item.library_name}]` : null,
    item.rel_path || item.file_name,
  ]
    .filter(Boolean)
    .join(" ");

  const hasVersionLine =
    Boolean(item.version_note) || diffTags.length > 0 || versionParts.length > 0;

  return (
    <div className="group flex flex-col gap-2">
      <Link
        to="/watch/$itemId"
        params={{ itemId: item.id }}
        title={rawTooltip}
        className="block"
      >
        <div className="relative aspect-video w-full overflow-hidden rounded-xl bg-zinc-900 shadow-md shadow-black/45 ring-1 ring-white/12 transition duration-200 group-hover:ring-indigo-500/70">
          {imgSrc ? (
            <img
              src={imgSrc}
              alt={item.display_title}
              loading="lazy"
              className="h-full w-full object-cover transition duration-300 group-hover:scale-[1.03]"
            />
          ) : (
            <div className="flex h-full w-full items-center justify-center bg-zinc-900 text-zinc-700">
              {item.is_bluray ? <Disc3 className="h-8 w-8" /> : <Film className="h-8 w-8" />}
            </div>
          )}

          <div className="absolute inset-0 flex items-center justify-center bg-black/0 transition group-hover:bg-black/30">
            <div className="flex h-10 w-10 scale-90 items-center justify-center rounded-full bg-white/95 text-zinc-950 opacity-0 shadow-lg transition group-hover:scale-100 group-hover:opacity-100">
              <Play className="h-4 w-4 fill-current pl-0.5" />
            </div>
          </div>

          {topTag && (
            <span className="absolute left-2 top-2 rounded-md bg-black/70 px-1.5 py-0.5 text-[10px] font-semibold tracking-wide text-zinc-100 backdrop-blur">
              {topTag}
            </span>
          )}

          {isCompleted && (
            <span
              className="absolute bottom-2 left-2 flex h-5 w-5 items-center justify-center rounded-full bg-emerald-500/90 text-zinc-950 shadow-sm"
              title={t("home.watched")}
            >
              <Check className="h-3 w-3 stroke-[3]" />
            </span>
          )}

          {item.duration_ms && (
            <span className="absolute bottom-2 right-2 rounded-md bg-black/70 px-1.5 py-0.5 text-[11px] font-medium tabular-nums text-zinc-200 backdrop-blur">
              {formatDuration(item.duration_ms)}
            </span>
          )}

          {progressPct > 0 && (
            <div className="absolute bottom-0 left-0 right-0 h-1 bg-white/15">
              <div className="h-full bg-indigo-500" style={{ width: `${progressPct}%` }} />
            </div>
          )}
        </div>
      </Link>

      <div className="flex items-start gap-1 pl-0.5">
        <Link
          to="/watch/$itemId"
          params={{ itemId: item.id }}
          title={rawTooltip}
          className="min-w-0 flex-1 space-y-0.5"
        >
          <div className="line-clamp-1 text-[13px] font-medium leading-snug text-zinc-100 group-hover:text-white">
            {item.display_title}
          </div>
          {item.original_title && (
            <div className="line-clamp-1 text-[11px] leading-snug text-zinc-400">
              {item.original_title}
            </div>
          )}
          {showRawFilename ? (
            <div className="line-clamp-2 break-all font-mono text-[10.5px] leading-snug text-zinc-500">
              {item.file_name}
            </div>
          ) : (
            hasVersionLine && (
              <div className="line-clamp-1 text-[11px] leading-snug text-zinc-500">
                {item.version_note && (
                  <span className="font-medium text-indigo-300/95">
                    {item.version_note}
                    {diffTags.length > 0 || versionParts.length > 0 ? " · " : ""}
                  </span>
                )}
                {diffTags.length > 0 && (
                  <span className="font-medium text-amber-300/90">
                    {diffTags.join(" · ")}
                    {versionParts.length > 0 ? " · " : ""}
                  </span>
                )}
                <span>{versionParts.join(" · ")}</span>
              </div>
            )
          )}
        </Link>

        {onMenuAction && (
          <div className="-mr-1 -mt-0.5 shrink-0">
            <MediaCardMenu
              item={item}
              isAdmin={isAdmin}
              groupCount={groupCount}
              activeGroup={activeGroup}
              showOpenFolder={showOpenFolder}
              variant="title"
              onAction={onMenuAction}
            />
          </div>
        )}
      </div>
    </div>
  );
}

export function FolderCard({
  folder,
  onOpen,
  showRawFilename = false,
  diffTags = [],
  isAdmin = false,
  groupCount = 0,
  activeGroup = null,
  onMenuAction,
}: {
  folder: FolderEntry;
  onOpen: (folder: FolderEntry) => void;
  showRawFilename?: boolean;
  diffTags?: string[];
  isAdmin?: boolean;
  groupCount?: number;
  activeGroup?: { id: string; name: string } | null;
  onMenuAction?: (action: FolderMenuAction) => void;
}) {
  const res = resolutionLabel(folder.width, folder.height);
  const topTag = formatTopBadge(folder.is_bluray, folder.hdr_format, res);
  const diffLower = new Set(diffTags.map((d) => d.toLowerCase()));
  const versionParts = buildFolderVersionParts(folder, topTag, diffLower);
  const rawTooltip = [
    folder.library_name ? `[${folder.library_name}]` : null,
    folder.path || folder.name,
  ]
    .filter(Boolean)
    .join(" ");

  const hasVersionLine =
    Boolean(folder.version_note) || diffTags.length > 0 || versionParts.length > 0;

  return (
    <div className="group flex flex-col gap-2">
      <button
        type="button"
        onClick={() => onOpen(folder)}
        title={rawTooltip}
        className="block w-full text-left"
      >
        <div className="relative w-full pt-1.5">
          <div className="mx-3 h-1.5 rounded-t-lg bg-zinc-800/95 ring-1 ring-white/10 transition group-hover:bg-indigo-500/35" />
          <div className="relative aspect-video w-full overflow-hidden rounded-xl bg-zinc-900 shadow-md shadow-black/45 ring-1 ring-white/14 transition duration-200 group-hover:ring-indigo-500/70">
            {folder.cover_item_id ? (
              <img
                src={`/api/v1/items/${encodeURIComponent(folder.cover_item_id)}/thumb`}
                alt={folder.display_name}
                loading="lazy"
                className="h-full w-full object-cover opacity-80 transition duration-300 group-hover:scale-[1.03] group-hover:opacity-95"
              />
            ) : (
              <div className="flex h-full w-full items-center justify-center bg-zinc-900 text-zinc-600">
                <Folder className="h-9 w-9" />
              </div>
            )}

            <div className="absolute inset-0 bg-gradient-to-t from-black/70 via-transparent to-transparent" />

            {topTag && (
              <span className="absolute left-2 top-2 rounded-md bg-black/70 px-1.5 py-0.5 text-[10px] font-semibold tracking-wide text-zinc-100 backdrop-blur">
                {topTag}
              </span>
            )}

            <span className="absolute bottom-2 right-2 inline-flex items-center gap-1 rounded-md bg-black/75 px-2 py-0.5 text-[11px] font-medium tabular-nums text-zinc-100 backdrop-blur">
              <Folder className="h-3 w-3 text-indigo-400" />
              {folder.item_count}
            </span>
          </div>
        </div>
      </button>

      <div className="flex items-start gap-1 pl-0.5">
        <button
          type="button"
          onClick={() => onOpen(folder)}
          title={rawTooltip}
          className="min-w-0 flex-1 space-y-0.5 text-left"
        >
          <div className="line-clamp-1 text-[13px] font-medium leading-snug text-zinc-100 group-hover:text-white">
            {folder.display_name}
          </div>
          {folder.original_name && (
            <div className="line-clamp-1 text-[11px] leading-snug text-zinc-400">
              {folder.original_name}
            </div>
          )}
          {showRawFilename ? (
            <div className="line-clamp-2 break-all font-mono text-[10.5px] leading-snug text-zinc-500">
              {folder.name}
            </div>
          ) : (
            hasVersionLine && (
              <div className="line-clamp-1 text-[11px] leading-snug text-zinc-500">
                {folder.version_note && (
                  <span className="font-medium text-indigo-300/95">
                    {folder.version_note}
                    {diffTags.length > 0 || versionParts.length > 0 ? " · " : ""}
                  </span>
                )}
                {diffTags.length > 0 && (
                  <span className="font-medium text-amber-300/90">
                    {diffTags.join(" · ")}
                    {versionParts.length > 0 ? " · " : ""}
                  </span>
                )}
                <span>{versionParts.join(" · ")}</span>
              </div>
            )
          )}
        </button>

        {onMenuAction && (
          <div className="-mr-1 -mt-0.5 shrink-0">
            <FolderCardMenu
              folder={folder}
              isAdmin={isAdmin}
              groupCount={groupCount}
              activeGroup={activeGroup}
              variant="title"
              onAction={onMenuAction}
            />
          </div>
        )}
      </div>
    </div>
  );
}

export function MediaListRow({
  item,
  diffTags = [],
  isAdmin = false,
  groupCount = 0,
  activeGroup = null,
  showOpenFolder = true,
  onMenuAction,
}: {
  item: MediaItemSummary;
  diffTags?: string[];
  isAdmin?: boolean;
  groupCount?: number;
  activeGroup?: { id: string; name: string } | null;
  showOpenFolder?: boolean;
  onMenuAction?: (action: MediaMenuAction) => void;
}) {
  const { t } = useI18n();
  const res = resolutionLabel(item.width, item.height);
  const isCompleted = Boolean(item.progress?.completed);
  const progressPct =
    item.progress && !item.progress.completed && item.progress.duration_ms > 0
      ? Math.min(100, Math.round((item.progress.position_ms / item.progress.duration_ms) * 100))
      : 0;

  const rawPathLabel = [
    item.library_name ? `[${item.library_name}]` : null,
    item.rel_path || item.file_name,
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div className="group flex items-center gap-1 rounded-xl px-3 py-2 transition hover:bg-zinc-900/90">
      <Link
        to="/watch/$itemId"
        params={{ itemId: item.id }}
        title={rawPathLabel}
        className="flex min-w-0 flex-1 items-center gap-3.5"
      >
        <div className="relative h-12 w-20 shrink-0 overflow-hidden rounded-lg bg-zinc-900 ring-1 ring-white/12">
          {item.has_thumb ? (
            <img
              src={`/api/v1/items/${encodeURIComponent(item.id)}/thumb`}
              alt={item.display_title}
              loading="lazy"
              className="h-full w-full object-cover"
            />
          ) : (
            <div className="flex h-full w-full items-center justify-center text-zinc-700">
              <Film className="h-4 w-4" />
            </div>
          )}
          {isCompleted && (
            <span
              className="absolute bottom-1 left-1 flex h-4 w-4 items-center justify-center rounded-full bg-emerald-500/90 text-zinc-950"
              title={t("home.watched")}
            >
              <Check className="h-2.5 w-2.5 stroke-[3]" />
            </span>
          )}
          {progressPct > 0 && (
            <div className="absolute bottom-0 left-0 right-0 h-0.5 bg-white/15">
              <div className="h-full bg-indigo-500" style={{ width: `${progressPct}%` }} />
            </div>
          )}
        </div>

        <div className="min-w-0 flex-1 space-y-0.5">
          <div className="flex items-baseline gap-2">
            <span className="truncate text-sm font-medium text-zinc-100 group-hover:text-white">
              {item.display_title}
            </span>
            {item.original_title && (
              <span className="truncate text-xs text-zinc-400">{item.original_title}</span>
            )}
            {item.version_note && (
              <span className="shrink-0 text-xs font-medium text-indigo-300/90">
                {item.version_note}
              </span>
            )}
            {diffTags.length > 0 && (
              <span className="shrink-0 text-xs font-medium text-amber-300/90">
                {diffTags.join(" · ")}
              </span>
            )}
          </div>
          <div className="truncate font-mono text-[11px] text-zinc-500">{rawPathLabel}</div>
        </div>

        <div className="hidden shrink-0 items-center gap-2.5 text-xs tabular-nums text-zinc-400 sm:flex">
          {item.version_tags.slice(0, 2).map((tag) => (
            <span
              key={tag}
              className="rounded bg-zinc-800/80 px-1.5 py-0.5 text-[11px] text-zinc-300"
            >
              {tag}
            </span>
          ))}
          {res && <span className="rounded bg-zinc-800/90 px-1.5 py-0.5 text-[11px]">{res}</span>}
          <span className="w-16 text-right">{formatDuration(item.duration_ms)}</span>
          <span className="w-16 text-right text-zinc-500">{formatBytes(item.file_size)}</span>
        </div>
      </Link>

      {onMenuAction && (
        <div className="shrink-0 pl-1">
          <MediaCardMenu
            item={item}
            isAdmin={isAdmin}
            groupCount={groupCount}
            activeGroup={activeGroup}
            showOpenFolder={showOpenFolder}
            variant="inline"
            onAction={onMenuAction}
          />
        </div>
      )}
    </div>
  );
}
