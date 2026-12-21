import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  ArrowLeft,
  ArrowLeftRight,
  Check,
  Pencil,
  RotateCcw,
  Search,
  Sparkles,
} from "lucide-react";
import { api, formatBytes, formatDuration, resolutionLabel } from "@/api/client";
import type { MetadataCandidate, User } from "@/api/types";
import { PrismPlayer } from "@/components/PrismPlayer";

export function WatchPage({ itemId }: { itemId: string }) {
  const qc = useQueryClient();
  const user = qc.getQueryData<User>(["me"]);
  const [showIdentify, setShowIdentify] = useState(false);
  const [showNaming, setShowNaming] = useState(false);
  const [titleInput, setTitleInput] = useState("");
  const [origTitleInput, setOrigTitleInput] = useState("");
  const [noteInput, setNoteInput] = useState("");
  const [searchQ, setSearchQ] = useState("");
  const [provider, setProvider] = useState<"tmdb" | "bangumi">("tmdb");
  const [searchResults, setSearchResults] = useState<MetadataCandidate[]>([]);
  const [searching, setSearching] = useState(false);

  const query = useQuery({
    queryKey: ["item", itemId],
    queryFn: () => api.getItem(itemId),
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
    return <div className="py-16 text-center text-sm text-zinc-500">Loading...</div>;
  }

  if (query.isError || !query.data) {
    return (
      <div className="rounded-xl border border-red-500/30 bg-red-500/10 p-4 text-sm text-red-300">
        Media unavailable.
      </div>
    );
  }

  const detail = query.data;
  const { summary, streams, subtitles, candidates } = detail;
  const audioStreams = streams.filter((s) => s.codec_type === "audio");
  const res = resolutionLabel(summary.width, summary.height);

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

  const specs = [
    ...(summary.version_tags ?? []),
    res,
    summary.video_codec?.toUpperCase(),
    summary.hdr_format,
    summary.duration_ms ? formatDuration(summary.duration_ms) : null,
    formatBytes(summary.file_size),
  ].filter(Boolean);

  const rawPath = [
    summary.library_name ? `[${summary.library_name}]` : null,
    summary.rel_path || summary.file_name,
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <div className="space-y-5">
      <div className="flex items-center justify-between gap-3">
        <Link
          to="/"
          search={{
            source: summary.library_id,
            path: summary.dir_path,
            mode: "smart",
            sort: "recent",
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
          Back
        </Link>

        {user?.role === "admin" && (
          <div className="flex items-center gap-2">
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
                  ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-200"
                  : "border-zinc-800 text-zinc-300 hover:border-zinc-700 hover:text-white"
              }`}
            >
              <Pencil className="h-3.5 w-3.5" />
              Rename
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
                  ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-200"
                  : "border-zinc-800 text-zinc-300 hover:border-zinc-700 hover:text-white"
              }`}
            >
              <Sparkles className="h-3.5 w-3.5 text-indigo-400" />
              Identify
            </button>
            {summary.meta_status === "matched" && (
              <button
                type="button"
                onClick={() => unmatchMut.mutate()}
                disabled={unmatchMut.isPending}
                className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1 text-xs text-zinc-400 hover:text-white"
                title="Clear metadata"
              >
                <RotateCcw className="h-3.5 w-3.5" />
              </button>
            )}
          </div>
        )}
      </div>

      <PrismPlayer
        detail={detail}
        onSubtitleUploaded={() => void qc.invalidateQueries({ queryKey: ["item", itemId] })}
      />

      {showNaming && user?.role === "admin" && (
        <div className="rounded-2xl border border-zinc-800 bg-zinc-900/60 p-4 space-y-3">
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-[1fr_auto_1fr]">
            <input
              type="text"
              value={titleInput}
              onChange={(e) => setTitleInput(e.target.value)}
              placeholder="Primary title (e.g. 中文名)"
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
              title="Swap primary and secondary titles"
            >
              <ArrowLeftRight className="h-3.5 w-3.5" />
            </button>
            <input
              type="text"
              value={origTitleInput}
              onChange={(e) => setOrigTitleInput(e.target.value)}
              placeholder="English / Original title"
              className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
            />
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={noteInput}
              onChange={(e) => setNoteInput(e.target.value)}
              placeholder="Version note (e.g. Director's Cut, 未删减, 国粤双语)"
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
              Save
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
              title="Reset custom title & version note"
            >
              <RotateCcw className="h-3.5 w-3.5" />
              Reset
            </button>
          </div>
        </div>
      )}

      {showIdentify && user?.role === "admin" && (
        <div className="rounded-2xl border border-zinc-800 bg-zinc-900/60 p-4 space-y-4">
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="text"
              value={searchQ}
              onChange={(e) => setSearchQ(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void runManualSearch();
              }}
              placeholder="Title..."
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
              Search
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
                    Apply
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      )}

      <div className="space-y-2">
        <div className="space-y-0.5">
          <div className="flex flex-wrap items-baseline gap-2">
            <h1 className="text-lg font-semibold text-white">{summary.display_title}</h1>
            {summary.year && <span className="text-sm text-zinc-500">{summary.year}</span>}
            {summary.version_note && (
              <span className="rounded-md bg-indigo-500/15 px-2 py-0.5 text-xs font-medium text-indigo-300">
                {summary.version_note}
              </span>
            )}
          </div>
          {summary.original_title && (
            <div className="text-sm text-zinc-400">{summary.original_title}</div>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-zinc-400">
          {specs.map((s, i) => (
            <span key={i}>{s}</span>
          ))}
          {audioStreams.length > 0 && <span>{audioStreams.length} audio</span>}
          {subtitles.length > 0 && <span>{subtitles.length} sub</span>}
        </div>

        <div className="break-all font-mono text-[11px] text-zinc-500">{rawPath}</div>

        {detail.overview && (
          <p className="max-w-3xl pt-1 text-sm leading-relaxed text-zinc-400">{detail.overview}</p>
        )}
      </div>
    </div>
  );
}
