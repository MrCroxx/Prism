import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  ArrowLeft,
  ArrowLeftRight,
  Check,
  FolderPlus,
  Pencil,
  RotateCcw,
  Search,
  Sparkles,
} from "lucide-react";
import { api } from "@/api/client";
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

      <div className="flex flex-wrap items-baseline gap-2 pt-0.5">
        <h1 className="text-base font-medium text-zinc-100 sm:text-lg">{summary.display_title}</h1>
        {summary.year && <span className="text-xs text-zinc-500 sm:text-sm">{summary.year}</span>}
        {summary.version_note && (
          <span className="rounded-md bg-indigo-500/15 px-2 py-0.5 text-xs font-medium text-indigo-300">
            {summary.version_note}
          </span>
        )}
      </div>

      {showGroupPicker && (
        <GroupPickerModal
          target={{ kind: "item", item: summary }}
          onClose={() => setShowGroupPicker(false)}
        />
      )}
    </div>
  );
}
