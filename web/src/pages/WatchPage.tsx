import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  ArrowLeft,
  ArrowLeftRight,
  AudioLines,
  Bookmark,
  Check,
  Copy,
  Download,
  Film,
  FolderOpen,
  FolderPlus,
  HardDrive,
  Pencil,
  RotateCcw,
  Search,
  SkipForward,
  Sparkles,
  Subtitles,
} from "lucide-react";
import { api, formatBytes, formatDuration, resolutionLabel } from "@/api/client";
import type { MetadataCandidate, User } from "@/api/types";
import { GroupPickerModal } from "@/components/MediaActionDialogs";
import { PrismPlayer } from "@/components/PrismPlayer";
import { useI18n } from "@/i18n";

export function WatchPage({ itemId }: { itemId: string }) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const user = qc.getQueryData<User>(["me"]);
  const [showIdentify, setShowIdentify] = useState(false);
  const [showNaming, setShowNaming] = useState(false);
  const [showGroupPicker, setShowGroupPicker] = useState(false);
  const [titleInput, setTitleInput] = useState("");
  const [origTitleInput, setOrigTitleInput] = useState("");
  const [noteInput, setNoteInput] = useState("");
  const [searchQ, setSearchQ] = useState("");
  const [provider, setProvider] = useState<"tmdb" | "bangumi">("tmdb");
  const [searchResults, setSearchResults] = useState<MetadataCandidate[]>([]);
  const [searching, setSearching] = useState(false);
  const [copiedPath, setCopiedPath] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  const query = useQuery({
    queryKey: ["item", itemId],
    queryFn: () => api.getItem(itemId),
    staleTime: 0,
    refetchOnMount: "always",
  });

  const itemGroupsQuery = useQuery({
    queryKey: ["item-groups", itemId],
    queryFn: () => api.getItemGroups(itemId),
  });

  const allGroupsQuery = useQuery({
    queryKey: ["groups"],
    queryFn: api.listGroups,
    staleTime: 60_000,
  });

  const matchMut = useMutation({
    mutationFn: (cand: MetadataCandidate) => api.matchItemMetadata(itemId, cand),
    onSuccess: async () => {
      setShowIdentify(false);
      await qc.invalidateQueries({ queryKey: ["item", itemId] });
      await qc.invalidateQueries({ queryKey: ["browse"] });
      await qc.invalidateQueries({ queryKey: ["continue-watching"] });
    },
  });

  const unmatchMut = useMutation({
    mutationFn: () => api.unmatchItemMetadata(itemId),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ["item", itemId] });
      await qc.invalidateQueries({ queryKey: ["browse"] });
      await qc.invalidateQueries({ queryKey: ["continue-watching"] });
    },
  });

  const namingMut = useMutation({
    mutationFn: (payload: {
      custom_title: string | null;
      custom_original_title: string | null;
      version_note: string | null;
    }) => api.updateItemNaming(itemId, payload),
    onSuccess: async () => {
      setShowNaming(false);
      await qc.invalidateQueries({ queryKey: ["item", itemId] });
      await qc.invalidateQueries({ queryKey: ["browse"] });
      await qc.invalidateQueries({ queryKey: ["continue-watching"] });
    },
  });

  if (query.isLoading) {
    return <div className="py-16 text-center text-sm text-zinc-500">{t("common.loading")}</div>;
  }

  if (query.isError || !query.data) {
    return (
      <div className="rounded-xl border border-red-500/30 bg-red-500/10 p-4 text-sm text-red-300">
        {t("watch.unavailable")}
      </div>
    );
  }

  const detail = query.data;
  const { summary, candidates } = detail;
  const resTag = resolutionLabel(summary.width, summary.height);
  const videoStreams = detail.streams.filter(
    (s) => s.codec_type === "video" && s.codec_name !== "mjpeg" && s.codec_name !== "png"
  );
  const audioStreams = detail.streams.filter((s) => s.codec_type === "audio");
  const primaryVideo = videoStreams[0] ?? null;
  const primaryAudio = audioStreams.find((a) => a.is_default) ?? audioStreams[0] ?? null;
  const itemGroupIds = itemGroupsQuery.data ?? [];
  const itemGroups = itemGroupIds
    .map((gid) => (allGroupsQuery.data ?? []).find((g) => g.id === gid))
    .filter((g): g is NonNullable<typeof g> => Boolean(g));

  const handleCopyPath = async () => {
    try {
      await navigator.clipboard.writeText(summary.rel_path || summary.file_name);
      setCopiedPath(true);
      if (copyTimerRef.current) window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = window.setTimeout(() => setCopiedPath(false), 1800);
    } catch {
      // ignore clipboard errors
    }
  };

  const runManualSearch = async () => {
    if (!searchQ.trim()) return;
    setSearching(true);
    try {
      const resList = await api.searchMetadata(searchQ.trim(), provider, summary.year);
      setSearchResults(resList);
    } finally {
      setSearching(false);
    }
  };

  return (
    <div className="space-y-3 sm:space-y-4">
      <div className="flex items-center justify-between gap-3">
        <Link
          to="/"
          search={{
            source: summary.library_id,
            group: "",
            path: summary.dir_path,
            mode: "smart",
            page: 1,
          }}
          onClick={(e) => {
            if (window.history.length > 1) {
              e.preventDefault();
              window.history.back();
            }
          }}
          className="inline-flex items-center gap-1.5 text-xs text-zinc-400 hover:text-white"
        >
          <ArrowLeft className="h-3.5 w-3.5" />
          {t("common.back")}
        </Link>

        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={() => setShowGroupPicker(true)}
            className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 text-xs transition ${
              (itemGroupsQuery.data?.length ?? 0) > 0
                ? "border-indigo-500/50 bg-indigo-500/15 text-indigo-200 hover:bg-indigo-500/25"
                : "border-zinc-700/80 bg-zinc-900/80 text-zinc-200 hover:border-zinc-600 hover:text-white"
            }`}
          >
            <FolderPlus className="h-3.5 w-3.5" />
            <span>{t("dialog.group")}</span>
            {(itemGroupsQuery.data?.length ?? 0) > 0 && (
              <span className="rounded bg-indigo-500/25 px-1 text-[10px] font-semibold tabular-nums text-indigo-200">
                {itemGroupsQuery.data?.length}
              </span>
            )}
          </button>

          {user?.role === "admin" && (
            <>
              <button
                type="button"
                onClick={() => {
                  setTitleInput(summary.custom_title ?? summary.display_title);
                  setOrigTitleInput(summary.custom_original_title ?? summary.original_title ?? "");
                  setNoteInput(summary.version_note ?? "");
                  setShowIdentify(false);
                  setShowNaming((v) => !v);
                }}
                className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 text-xs transition ${
                  showNaming
                    ? "border-indigo-500/60 bg-indigo-500/20 text-indigo-200"
                    : "border-zinc-700/80 bg-zinc-900/80 text-zinc-200 hover:border-zinc-600 hover:text-white"
                }`}
              >
                <Pencil className="h-3.5 w-3.5" />
                {t("menu.rename")}
              </button>
              <button
                type="button"
                onClick={() => {
                  setSearchQ(summary.display_title);
                  setShowNaming(false);
                  setShowIdentify((v) => !v);
                }}
                className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 text-xs transition ${
                  showIdentify
                    ? "border-indigo-500/60 bg-indigo-500/20 text-indigo-200"
                    : "border-zinc-700/80 bg-zinc-900/80 text-zinc-200 hover:border-zinc-600 hover:text-white"
                }`}
              >
                <Sparkles className="h-3.5 w-3.5 text-indigo-400" />
                {t("menu.identify")}
              </button>
              {summary.meta_status === "matched" && (
                <button
                  type="button"
                  onClick={() => unmatchMut.mutate()}
                  disabled={unmatchMut.isPending}
                  className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1 text-xs text-zinc-400 hover:text-white"
                  title={t("dialog.clearMetadata")}
                >
                  <RotateCcw className="h-3.5 w-3.5" />
                </button>
              )}
            </>
          )}
        </div>
      </div>

      <PrismPlayer
        key={detail.summary.id}
        detail={detail}
        onSubtitleUploaded={() => void qc.invalidateQueries({ queryKey: ["item", itemId] })}
      />

      {showNaming && user?.role === "admin" && (
        <div className="rounded-2xl border border-zinc-700/80 bg-zinc-900/90 p-4 shadow-lg shadow-black/40 ring-1 ring-white/[0.06] space-y-3">
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-[1fr_auto_1fr]">
            <input
              type="text"
              value={titleInput}
              onChange={(e) => setTitleInput(e.target.value)}
              placeholder={t("dialog.title")}
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
            />
            <button
              type="button"
              onClick={() => {
                const a = titleInput;
                setTitleInput(origTitleInput);
                setOrigTitleInput(a);
              }}
              className="flex h-9 items-center justify-center rounded-lg border border-zinc-800 px-2.5 text-zinc-400 hover:text-white"
              title={t("dialog.swapTitles")}
            >
              <ArrowLeftRight className="h-3.5 w-3.5" />
            </button>
            <input
              type="text"
              value={origTitleInput}
              onChange={(e) => setOrigTitleInput(e.target.value)}
              placeholder={t("dialog.originalTitle")}
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
            />
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={noteInput}
              onChange={(e) => setNoteInput(e.target.value)}
              placeholder={t("dialog.versionNote")}
              className="min-w-[200px] flex-1 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
            />
            <button
              type="button"
              disabled={namingMut.isPending}
              onClick={() =>
                namingMut.mutate({
                  custom_title: titleInput.trim() || null,
                  custom_original_title: origTitleInput.trim() || null,
                  version_note: noteInput.trim() || null,
                })
              }
              className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-400"
            >
              <Check className="h-3.5 w-3.5" />
              {t("common.save")}
            </button>
            <button
              type="button"
              disabled={namingMut.isPending}
              onClick={() =>
                namingMut.mutate({
                  custom_title: null,
                  custom_original_title: null,
                  version_note: null,
                })
              }
              className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-400 hover:text-white"
              title={t("dialog.resetAutoName")}
            >
              <RotateCcw className="h-3.5 w-3.5" />
              {t("common.reset")}
            </button>
          </div>
        </div>
      )}

      {showIdentify && user?.role === "admin" && (
        <div className="rounded-2xl border border-zinc-700/80 bg-zinc-900/90 p-4 shadow-lg shadow-black/40 ring-1 ring-white/[0.06] space-y-4">
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={searchQ}
              onChange={(e) => setSearchQ(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void runManualSearch();
              }}
              placeholder={t("dialog.titlePlaceholder")}
              className="flex-1 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
            />
            <select
              value={provider}
              onChange={(e) => setProvider(e.target.value as "tmdb" | "bangumi")}
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-2.5 py-1.5 text-sm text-white"
            >
              <option value="tmdb">TMDB</option>
              <option value="bangumi">Bangumi</option>
            </select>
            <button
              type="button"
              onClick={() => void runManualSearch()}
              disabled={searching}
              className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-sm font-medium text-white hover:bg-indigo-400"
            >
              <Search className="h-3.5 w-3.5" />
              {t("common.search")}
            </button>
          </div>

          {(searchResults.length > 0 || candidates.length > 0) && (
            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              {(searchResults.length > 0 ? searchResults : candidates).map((c) => (
                <div
                  key={`${c.provider}-${c.external_id}`}
                  className="flex items-center gap-3 rounded-xl border border-zinc-800 bg-zinc-950/70 p-2.5"
                >
                  {c.poster_url && (
                    <img
                      src={c.poster_url}
                      alt={c.title}
                      className="h-14 w-10 shrink-0 rounded object-cover"
                    />
                  )}
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-sm font-medium text-white">
                      {c.title} {c.year ? `(${c.year})` : ""}
                    </div>
                    {c.original_title && c.original_title !== c.title && (
                      <div className="truncate text-xs text-zinc-400">{c.original_title}</div>
                    )}
                    <div className="text-[11px] uppercase text-zinc-500">{c.provider}</div>
                  </div>
                  <button
                    type="button"
                    onClick={() => matchMut.mutate(c)}
                    disabled={matchMut.isPending}
                    className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-indigo-500/20 px-2.5 py-1 text-xs font-medium text-indigo-300 hover:bg-indigo-500/35"
                  >
                    <Check className="h-3.5 w-3.5" />
                    {t("common.apply")}
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      {/* Rich Metadata & Technical Details Panel */}
      <section className="space-y-3 sm:space-y-4 pt-1 pb-6">
        {/* Hero Info + Overview + Core Technical Specs */}
        <div className="rounded-2xl border border-zinc-800/85 bg-zinc-900/55 p-4 shadow-lg shadow-black/30 ring-1 ring-white/[0.04] sm:p-5">
          <div className="flex flex-col gap-4 sm:flex-row">
            {summary.has_poster && (
              <div className="hidden shrink-0 sm:block">
                <img
                  src={`/api/v1/items/${encodeURIComponent(summary.id)}/poster`}
                  alt={summary.display_title}
                  className="h-36 w-24 rounded-xl border border-white/10 object-cover shadow-md shadow-black/50"
                />
              </div>
            )}

            <div className="min-w-0 flex-1 space-y-3">
              {/* Title, Original Title, Badges & Quick Actions */}
              <div className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 space-y-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <h1 className="text-base font-semibold tracking-tight text-white sm:text-xl">
                      {summary.display_title}
                    </h1>
                    {summary.year && (
                      <span className="rounded-md border border-zinc-700/80 bg-zinc-800/70 px-1.5 py-0.5 text-[11px] font-medium tabular-nums text-zinc-300">
                        {summary.year}
                      </span>
                    )}
                    {resTag && (
                      <span className="rounded-md border border-zinc-700/80 bg-zinc-800/70 px-1.5 py-0.5 text-[11px] font-semibold text-zinc-200">
                        {resTag}
                      </span>
                    )}
                    {summary.hdr_format && (
                      <span className="rounded-md border border-amber-500/35 bg-amber-500/15 px-1.5 py-0.5 text-[11px] font-medium text-amber-200">
                        {summary.hdr_format}
                      </span>
                    )}
                    {summary.version_note && (
                      <span className="rounded-md border border-indigo-500/35 bg-indigo-500/15 px-2 py-0.5 text-[11px] font-medium text-indigo-200">
                        {summary.version_note}
                      </span>
                    )}
                  </div>

                  {summary.original_title && summary.original_title !== summary.display_title && (
                    <div className="text-xs text-zinc-400 sm:text-sm">
                      {summary.original_title}
                    </div>
                  )}

                  {(summary.version_tags.length > 0 || itemGroups.length > 0) && (
                    <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                      {summary.version_tags.map((tag) => (
                        <span
                          key={tag}
                          className="rounded-md bg-zinc-800/80 px-1.5 py-0.5 text-[10px] font-medium text-zinc-400 ring-1 ring-white/[0.06]"
                        >
                          {tag}
                        </span>
                      ))}
                      {itemGroups.map((g) => (
                        <Link
                          key={g.id}
                          to="/"
                          search={{ source: "", group: g.id, path: "", mode: "smart", page: 1 }}
                          className="rounded-md bg-indigo-500/12 px-1.5 py-0.5 text-[10px] font-medium text-indigo-300 ring-1 ring-indigo-500/25 transition hover:bg-indigo-500/20"
                        >
                          {g.name}
                        </Link>
                      ))}
                    </div>
                  )}
                </div>

                {/* Quick Utility Actions */}
                <div className="flex shrink-0 flex-wrap items-center gap-1.5">
                  {detail.next_item_id && (
                    <Link
                      to="/watch/$itemId"
                      params={{ itemId: detail.next_item_id }}
                      className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-indigo-500/20 px-2.5 text-xs font-medium text-indigo-200 ring-1 ring-indigo-400/35 transition hover:bg-indigo-500/30 hover:text-white"
                    >
                      <SkipForward className="h-3.5 w-3.5" />
                      {t("watch.nextEpisode")}
                    </Link>
                  )}
                  <a
                    href={`/api/v1/stream/${encodeURIComponent(summary.id)}/direct?download=1`}
                    download={summary.file_name}
                    className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-zinc-950/60 px-2.5 text-xs font-medium text-zinc-300 transition hover:border-zinc-600 hover:bg-zinc-800 hover:text-white"
                  >
                    <Download className="h-3.5 w-3.5" />
                    {t("menu.download")}
                  </a>
                  <button
                    type="button"
                    onClick={() => void handleCopyPath()}
                    className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-zinc-700/80 bg-zinc-950/60 px-2.5 text-xs font-medium text-zinc-300 transition hover:border-zinc-600 hover:bg-zinc-800 hover:text-white"
                  >
                    {copiedPath ? (
                      <>
                        <Check className="h-3.5 w-3.5 text-emerald-400" />
                        <span className="text-emerald-300">{t("watch.copied")}</span>
                      </>
                    ) : (
                      <>
                        <Copy className="h-3.5 w-3.5" />
                        {t("dialog.copyPath")}
                      </>
                    )}
                  </button>
                </div>
              </div>

              {detail.overview && (
                <p className="text-xs leading-relaxed text-zinc-300/90 sm:text-[13px]">
                  {detail.overview}
                </p>
              )}

              {/* Compact Technical Specs Grid */}
              <div className="grid grid-cols-2 gap-2 pt-1 sm:grid-cols-4">
                <SpecTile
                  label={t("dialog.resolution")}
                  value={
                    summary.width && summary.height
                      ? `${summary.width}×${summary.height}`
                      : "—"
                  }
                  sub={resTag ?? undefined}
                />
                <SpecTile
                  label={t("dialog.bitrate")}
                  value={
                    detail.bitrate ? `${(detail.bitrate / 1_000_000).toFixed(1)} Mbps` : "—"
                  }
                  sub={summary.container?.toUpperCase() ?? undefined}
                />
                <SpecTile
                  label={t("dialog.duration")}
                  value={formatDuration(summary.duration_ms)}
                  sub={formatBytes(summary.file_size)}
                />
                <SpecTile
                  label={t("dialog.video")}
                  value={
                    primaryVideo
                      ? `${primaryVideo.codec_name.toUpperCase()}${primaryVideo.profile ? ` · ${primaryVideo.profile}` : ""}`
                      : (summary.video_codec?.toUpperCase() ?? "—")
                  }
                  sub={primaryVideo?.pix_fmt ?? (summary.hdr_format || "SDR")}
                />
                <SpecTile
                  label={t("dialog.audio")}
                  value={
                    primaryAudio
                      ? `${primaryAudio.codec_name.toUpperCase()}${primaryAudio.channel_layout ? ` · ${primaryAudio.channel_layout}` : primaryAudio.channels ? ` · ${primaryAudio.channels}ch` : ""}`
                      : (summary.audio_codec?.toUpperCase() ?? "—")
                  }
                  sub={
                    audioStreams.length > 1
                      ? t("dialog.audioTracks", { count: audioStreams.length })
                      : (primaryAudio?.language?.toUpperCase() ?? undefined)
                  }
                />
                <SpecTile
                  label={t("dialog.hdr")}
                  value={summary.hdr_format ?? "SDR"}
                  sub={primaryVideo?.color_primaries?.toUpperCase() ?? undefined}
                />
                <SpecTile
                  label={t("player.subtitles")}
                  value={
                    detail.subtitles.length > 0
                      ? t("player.trackCount", { count: detail.subtitles.length })
                      : t("common.none")
                  }
                  sub={
                    detail.subtitles.length > 0
                      ? Array.from(
                          new Set(detail.subtitles.map((s) => formatSubCodecShort(s.codec)))
                        )
                          .slice(0, 3)
                          .join(" · ")
                      : undefined
                  }
                />
                <SpecTile
                  label={t("dialog.library")}
                  value={summary.library_name ?? "—"}
                  sub={summary.is_bluray ? "Blu-ray BDMV" : undefined}
                />
              </div>
            </div>
          </div>

          {/* File Path Bar */}
          <div className="mt-4 flex items-center gap-2 rounded-xl border border-zinc-800/80 bg-zinc-950/60 px-3 py-2 text-[11px] text-zinc-400">
            <HardDrive className="h-3.5 w-3.5 shrink-0 text-zinc-500" />
            <span className="min-w-0 flex-1 truncate font-mono text-zinc-300" title={summary.rel_path || summary.file_name}>
              {summary.rel_path || summary.file_name}
            </span>
            {summary.dir_path && (
              <Link
                to="/"
                search={{
                  source: summary.library_id,
                  group: "",
                  path: summary.dir_path,
                  mode: "folders",
                  page: 1,
                }}
                className="inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] text-indigo-300 transition hover:bg-indigo-500/15 hover:text-indigo-200"
              >
                <FolderOpen className="h-3 w-3" />
                <span className="hidden sm:inline">{t("menu.openFolder")}</span>
              </Link>
            )}
          </div>
        </div>

        {/* Streams, Subtitles & Chapters Detail Cards */}
        {(videoStreams.length > 0 ||
          audioStreams.length > 0 ||
          detail.subtitles.length > 0 ||
          detail.chapters.length > 0) && (
          <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
            {/* Video & Audio Streams */}
            {(videoStreams.length > 0 || audioStreams.length > 0) && (
              <div className="rounded-2xl border border-zinc-800/85 bg-zinc-900/45 p-4 space-y-3">
                {videoStreams.length > 0 && (
                  <div className="space-y-1.5">
                    <div className="flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                      <Film className="h-3.5 w-3.5 text-indigo-400" />
                      {t("dialog.videoStreams", { count: videoStreams.length })}
                    </div>
                    <div className="space-y-1.5">
                      {videoStreams.map((s) => (
                        <div
                          key={s.index}
                          className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-zinc-800/75 bg-zinc-950/50 px-3 py-2 text-xs"
                        >
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="font-semibold text-white">
                              {s.codec_name.toUpperCase()}
                            </span>
                            {s.profile && <span className="text-zinc-400">{s.profile}</span>}
                            {s.width && s.height && (
                              <span className="tabular-nums text-zinc-300">
                                {s.width}×{s.height}
                              </span>
                            )}
                          </div>
                          <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-zinc-500">
                            {s.pix_fmt && <span className="font-mono">{s.pix_fmt}</span>}
                            {s.color_transfer && (
                              <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] uppercase text-zinc-400">
                                {s.color_transfer}
                              </span>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>
                )}

                {audioStreams.length > 0 && (
                  <div className="space-y-1.5">
                    <div className="flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                      <AudioLines className="h-3.5 w-3.5 text-indigo-400" />
                      {t("dialog.audioTracks", { count: audioStreams.length })}
                    </div>
                    <div className="space-y-1.5">
                      {audioStreams.map((s) => (
                        <div
                          key={s.index}
                          className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-zinc-800/75 bg-zinc-950/50 px-3 py-2 text-xs"
                        >
                          <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                            <span className="font-semibold text-white">
                              {s.language ? s.language.toUpperCase() : `#${s.index}`}
                            </span>
                            <span className="text-zinc-300">{s.codec_name.toUpperCase()}</span>
                            {(s.channel_layout || s.channels) && (
                              <span className="text-zinc-400">
                                {s.channel_layout || `${s.channels}ch`}
                              </span>
                            )}
                            {s.title && (
                              <span className="truncate text-zinc-500">· {s.title}</span>
                            )}
                          </div>
                          <div className="flex shrink-0 items-center gap-1.5">
                            {s.bit_rate && s.bit_rate > 0 && (
                              <span className="tabular-nums text-[11px] text-zinc-500">
                                {Math.round(s.bit_rate / 1000)} kbps
                              </span>
                            )}
                            {s.is_default && (
                              <span className="rounded bg-indigo-500/20 px-1.5 py-0.5 text-[10px] font-medium text-indigo-300">
                                {t("common.default")}
                              </span>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            )}

            {/* Subtitles & Chapters */}
            {(detail.subtitles.length > 0 || detail.chapters.length > 0) && (
              <div className="rounded-2xl border border-zinc-800/85 bg-zinc-900/45 p-4 space-y-3">
                {detail.subtitles.length > 0 && (
                  <div className="space-y-1.5">
                    <div className="flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                      <Subtitles className="h-3.5 w-3.5 text-indigo-400" />
                      {t("dialog.subtitlesCount", { count: detail.subtitles.length })}
                    </div>
                    <div className="max-h-56 space-y-1.5 overflow-y-auto pr-0.5">
                      {detail.subtitles.map((sub) => (
                        <div
                          key={sub.id}
                          className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-zinc-800/75 bg-zinc-950/50 px-3 py-2 text-xs"
                        >
                          <div className="flex min-w-0 flex-wrap items-center gap-1.5">
                            <span className="font-semibold text-white">
                              {sub.language ? sub.language.toUpperCase() : "UND"}
                            </span>
                            {sub.title && (
                              <span className="truncate text-zinc-300">{sub.title}</span>
                            )}
                          </div>
                          <div className="flex shrink-0 items-center gap-1.5 text-[10px]">
                            <span className="rounded bg-zinc-800 px-1.5 py-0.5 font-medium uppercase text-zinc-300">
                              {formatSubCodecShort(sub.codec)}
                            </span>
                            <span
                              className={`rounded px-1.5 py-0.5 font-medium uppercase ${
                                sub.source === "external"
                                  ? "bg-emerald-500/15 text-emerald-300"
                                  : sub.source === "uploaded"
                                    ? "bg-sky-500/15 text-sky-300"
                                    : "bg-zinc-800/80 text-zinc-400"
                              }`}
                            >
                              {sub.source === "external"
                                ? t("player.subExternalBadge")
                                : sub.source === "uploaded"
                                  ? t("player.subUploadedBadge")
                                  : "EMB"}
                            </span>
                            {sub.is_default && (
                              <span className="rounded bg-indigo-500/20 px-1.5 py-0.5 font-medium text-indigo-300">
                                {t("common.default")}
                              </span>
                            )}
                          </div>
                        </div>
                      ))}
                    </div>
                  </div>
                )}

                {detail.chapters.length > 0 && (
                  <div className="space-y-1.5">
                    <div className="flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                      <Bookmark className="h-3.5 w-3.5 text-indigo-400" />
                      {t("watch.chaptersCount", { count: detail.chapters.length })}
                    </div>
                    <div className="flex flex-wrap gap-1.5">
                      {detail.chapters.map((ch) => (
                        <div
                          key={ch.index}
                          className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800/80 bg-zinc-950/55 px-2.5 py-1 text-[11px] text-zinc-300"
                        >
                          <span className="max-w-[160px] truncate">
                            {ch.title || t("player.chapterFallback", { index: ch.index + 1 })}
                          </span>
                          <span className="tabular-nums text-zinc-500">
                            {formatDuration(ch.start_ms)}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            )}
          </div>
        )}
      </section>

      {showGroupPicker && (
        <GroupPickerModal
          target={{ kind: "item", item: summary }}
          onClose={() => setShowGroupPicker(false)}
        />
      )}
    </div>
  );
}

function SpecTile({
  label,
  value,
  sub,
}: {
  label: string;
  value: string;
  sub?: string;
}) {
  return (
    <div className="rounded-xl border border-zinc-800/75 bg-zinc-950/55 px-3 py-2">
      <div className="text-[10px] font-medium uppercase tracking-wider text-zinc-500">{label}</div>
      <div className="mt-0.5 truncate text-xs font-medium tabular-nums text-zinc-100" title={value}>
        {value}
      </div>
      {sub && (
        <div className="truncate text-[10px] tabular-nums text-zinc-500" title={sub}>
          {sub}
        </div>
      )}
    </div>
  );
}

function formatSubCodecShort(codec: string): string {
  const c = codec.toLowerCase();
  if (c === "hdmv_pgs_subtitle" || c === "pgssub" || c === "sup") return "PGS";
  if (c === "subrip" || c === "srt") return "SRT";
  if (c === "webvtt" || c === "vtt") return "VTT";
  if (c === "dvd_subtitle" || c === "vobsub") return "VOBSUB";
  return codec.toUpperCase();
}
