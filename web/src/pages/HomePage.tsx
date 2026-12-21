import { useDeferredValue, useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import {
  ArrowLeftRight,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  FileText,
  Folder,
  FolderTree,
  LayoutGrid,
  List,
  Pencil,
  RotateCcw,
  Search,
  X,
} from "lucide-react";
import { api, formatCompactBytes, resolutionLabel } from "@/api/client";
import type { FolderEntry, FolderTreeNode, MediaItemSummary, User } from "@/api/types";
import { FolderCard, MediaCard, MediaListRow } from "@/components/MediaCard";
import { computeCollisionDiffs } from "@/utils/versionDiff";

export type BrowseMode = "smart" | "folders" | "flat";
export type SortKey = "recent" | "name" | "size" | "duration";
type LayoutMode = "grid" | "list";

// 60 = lcm(2, 3, 4, 5): complete, full rows across every grid breakpoint
const PAGE_SIZE_OPTIONS = [30, 60, 120, 240] as const;
const DEFAULT_PAGE_SIZE = 60;
const PAGE_SIZE_KEY = "prism:page_size";
const SHOW_FILENAMES_KEY = "prism:show_filenames";

type GridEntry =
  | { kind: "folder"; data: FolderEntry }
  | { kind: "item"; data: MediaItemSummary };

export function HomePage({
  source,
  path,
  mode,
  sort,
  page,
}: {
  source: string;
  path: string;
  mode: BrowseMode;
  sort: SortKey;
  page: number;
}) {
  const qc = useQueryClient();
  const user = qc.getQueryData<User>(["me"]);
  const navigate = useNavigate();
  const [filterInput, setFilterInput] = useState("");
  const deferredFilter = useDeferredValue(filterInput);
  const [layout, setLayout] = useState<LayoutMode>("grid");
  const [treeOpen, setTreeOpen] = useState(false);
  const [showFilenames, setShowFilenames] = useState<boolean>(() => {
    try {
      return localStorage.getItem(SHOW_FILENAMES_KEY) === "1";
    } catch {
      return false;
    }
  });
  const [pageSize, setPageSize] = useState<number>(() => {
    try {
      const raw = Number(localStorage.getItem(PAGE_SIZE_KEY));
      return (PAGE_SIZE_OPTIONS as readonly number[]).includes(raw) ? raw : DEFAULT_PAGE_SIZE;
    } catch {
      return DEFAULT_PAGE_SIZE;
    }
  });
  const [editingFolder, setEditingFolder] = useState(false);
  const [folderTitleInput, setFolderTitleInput] = useState("");
  const [folderOrigInput, setFolderOrigInput] = useState("");
  const [folderNoteInput, setFolderNoteInput] = useState("");

  const activeSource = source && source !== "all" ? source : "";

  const librariesQuery = useQuery({
    queryKey: ["libraries"],
    queryFn: api.listLibraries,
  });

  const continueQuery = useQuery({
    queryKey: ["continue-watching"],
    queryFn: api.continueWatching,
  });

  const browseQuery = useQuery({
    queryKey: ["browse", activeSource || "all", path, mode, deferredFilter, sort],
    queryFn: () =>
      api.browseUnified({
        source: activeSource || undefined,
        path: activeSource ? path : "",
        mode,
        q: deferredFilter.trim() || undefined,
        sort,
      }),
    placeholderData: (prev) => prev,
  });

  const treeQuery = useQuery({
    queryKey: ["folder-tree", activeSource],
    queryFn: () => api.getFolderTree(activeSource),
    enabled: Boolean(activeSource),
    staleTime: 60_000,
  });

  const folderNamingMut = useMutation({
    mutationFn: (payload: {
      library_id: string;
      folder_path: string;
      custom_title: string | null;
      custom_original_title: string | null;
      version_note: string | null;
    }) => api.updateFolderNaming(payload),
    onSuccess: async () => {
      setEditingFolder(false);
      await qc.invalidateQueries({ queryKey: ["browse"] });
      await qc.invalidateQueries({ queryKey: ["folder-tree"] });
    },
  });

  const toggleFilenames = () => {
    setShowFilenames((prev) => {
      const next = !prev;
      try {
        localStorage.setItem(SHOW_FILENAMES_KEY, next ? "1" : "0");
      } catch {
        // ignore
      }
      return next;
    });
  };

  const goTo = (next: {
    source?: string;
    path?: string;
    mode?: BrowseMode;
    sort?: SortKey;
    page?: number;
  }) => {
    const nextSource = next.source !== undefined ? next.source : activeSource;
    const nextPath = next.path !== undefined ? next.path : nextSource ? path : "";
    setEditingFolder(false);
    void navigate({
      to: "/",
      search: {
        source: nextSource,
        path: nextSource ? nextPath : "",
        mode: next.mode ?? mode,
        sort: next.sort ?? sort,
        page: next.page ?? 1,
      },
    });
    if (next.page !== undefined) {
      window.scrollTo({ top: 0, behavior: "smooth" });
    }
  };

  useEffect(() => {
    if (!activeSource) setTreeOpen(false);
  }, [activeSource]);

  useEffect(() => {
    if (page !== 1 && deferredFilter !== "") {
      void navigate({
        to: "/",
        search: { source: activeSource, path, mode, sort, page: 1 },
        replace: true,
      });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [deferredFilter]);

  const libraries = librariesQuery.data ?? [];
  const continueItems = continueQuery.data ?? [];
  const treeNodes = treeQuery.data ?? [];

  const data = browseQuery.data;
  const folders = data?.folders ?? [];
  const items = data?.items ?? [];
  const breadcrumbs = data?.breadcrumbs ?? [];
  const currentFolder = data?.current_folder ?? null;
  const totalInSubtree = data?.total_items_in_subtree ?? 0;

  const collisionDiffs = useMemo(
    () => computeCollisionDiffs(folders, items),
    [folders, items]
  );

  if (librariesQuery.isLoading && !browseQuery.data) {
    return <div className="py-16 text-center text-sm text-zinc-500">Loading...</div>;
  }

  if (libraries.length === 0 && !librariesQuery.isLoading) {
    return (
      <div className="rounded-2xl border border-dashed border-zinc-800 py-16 text-center text-sm text-zinc-500">
        No media sources configured.{" "}
        <Link to="/admin" className="text-indigo-400 hover:underline">
          Add in Settings
        </Link>
      </div>
    );
  }

  const allEntries: GridEntry[] = [
    ...folders.map((d): GridEntry => ({ kind: "folder", data: d })),
    ...items.map((d): GridEntry => ({ kind: "item", data: d })),
  ];

  const totalPages = Math.max(1, Math.ceil(allEntries.length / pageSize));
  const safePage = Math.min(Math.max(1, page), totalPages);
  const startIdx = (safePage - 1) * pageSize;
  const pageEntries = allEntries.slice(startIdx, startIdx + pageSize);

  const changePageSize = (nextSize: number) => {
    setPageSize(nextSize);
    try {
      localStorage.setItem(PAGE_SIZE_KEY, String(nextSize));
    } catch {
      // ignore
    }
    const nextPage = Math.max(1, Math.floor(startIdx / nextSize) + 1);
    if (nextPage !== page) {
      goTo({ page: nextPage });
    }
  };

  const showContinue =
    continueItems.length > 0 && !path && safePage === 1 && !deferredFilter.trim();

  const openFolder = (folder: FolderEntry) => {
    goTo({ source: folder.library_id, path: folder.path, page: 1 });
  };

  const openFolderEditor = () => {
    if (!currentFolder) return;
    setFolderTitleInput(currentFolder.custom_title ?? currentFolder.display_name);
    setFolderOrigInput(currentFolder.custom_original_title ?? currentFolder.original_name ?? "");
    setFolderNoteInput(currentFolder.version_note ?? "");
    setEditingFolder((v) => !v);
  };

  const totalAllItems = libraries.reduce((sum, l) => sum + l.item_count, 0);

  return (
    <div className="space-y-7 pb-10">
      {/* Continue Watching Strip */}
      {showContinue && (
        <section className="space-y-3">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
            Continue Watching
          </h2>
          <div className="grid grid-cols-2 gap-x-4 gap-y-5 sm:grid-cols-3 lg:grid-cols-5">
            {continueItems.slice(0, 5).map((item) => (
              <MediaCard key={item.id} item={item} showRawFilename={showFilenames} />
            ))}
          </div>
        </section>
      )}

      {/* Unified Media Workspace */}
      <div className="flex gap-6">
        {/* Desktop Folder Tree Sidebar (when a source is active) */}
        {treeOpen && activeSource && treeNodes.length > 0 && (
          <aside className="hidden w-64 shrink-0 lg:block">
            <div className="sticky top-20 flex max-h-[calc(100vh-6rem)] flex-col overflow-hidden rounded-2xl border border-zinc-800/80 bg-zinc-900/40">
              <div className="flex shrink-0 items-center justify-between border-b border-zinc-800/60 px-4 py-2.5">
                <span className="text-xs font-semibold text-zinc-300">Folders</span>
                <button
                  type="button"
                  onClick={() => setTreeOpen(false)}
                  className="text-zinc-500 hover:text-zinc-200"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto p-2.5">
                <button
                  type="button"
                  onClick={() => goTo({ source: activeSource, path: "", page: 1 })}
                  className={`flex w-full items-center justify-between rounded-lg px-2 py-1.5 text-left text-xs transition ${
                    path === ""
                      ? "bg-indigo-500/20 font-medium text-indigo-200"
                      : "text-zinc-300 hover:bg-zinc-800/70"
                  }`}
                >
                  <span className="truncate">{data?.library?.name ?? "Root"}</span>
                  <span className="tabular-nums text-zinc-500">
                    {data?.library?.item_count ?? 0}
                  </span>
                </button>
                <div className="mt-1 space-y-0.5">
                  {treeNodes.map((node) => (
                    <TreeItem
                      key={node.path}
                      node={node}
                      currentPath={path}
                      depth={0}
                      onSelect={(p) => goTo({ source: activeSource, path: p, page: 1 })}
                    />
                  ))}
                </div>
              </div>
            </div>
          </aside>
        )}

        {/* Mobile Folder Tree Sheet */}
        {treeOpen && activeSource && treeNodes.length > 0 && (
          <div
            className="fixed inset-0 z-40 flex bg-black/70 backdrop-blur-sm lg:hidden"
            onClick={() => setTreeOpen(false)}
          >
            <div
              className="h-full w-72 max-w-[85vw] overflow-y-auto bg-zinc-950 p-4 shadow-2xl ring-1 ring-zinc-800"
              onClick={(e) => e.stopPropagation()}
            >
              <div className="mb-3 flex items-center justify-between">
                <span className="text-sm font-semibold text-white">Folders</span>
                <button
                  type="button"
                  onClick={() => setTreeOpen(false)}
                  className="text-zinc-400 hover:text-white"
                >
                  <X className="h-4 w-4" />
                </button>
              </div>
              <button
                type="button"
                onClick={() => {
                  goTo({ source: activeSource, path: "", page: 1 });
                  setTreeOpen(false);
                }}
                className={`mb-1 flex w-full items-center justify-between rounded-lg px-2.5 py-2 text-left text-xs ${
                  path === "" ? "bg-indigo-500/20 text-indigo-200" : "text-zinc-300"
                }`}
              >
                <span>{data?.library?.name ?? "Root"}</span>
                <span className="tabular-nums text-zinc-500">
                  {data?.library?.item_count ?? 0}
                </span>
              </button>
              <div className="space-y-0.5">
                {treeNodes.map((node) => (
                  <TreeItem
                    key={node.path}
                    node={node}
                    currentPath={path}
                    depth={0}
                    onSelect={(p) => {
                      goTo({ source: activeSource, path: p, page: 1 });
                      setTreeOpen(false);
                    }}
                  />
                ))}
              </div>
            </div>
          </div>
        )}

        {/* Main Content */}
        <div className="min-w-0 flex-1 space-y-5">
          {/* Top Bar: Source Pills + Breadcrumbs (left) & Filter / View / Sort (right) */}
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex min-w-0 flex-wrap items-center gap-2">
              {/* Source Switcher Pills (only when >1 source; when inside a folder, breadcrumbs take over cleanly) */}
              {!path && libraries.length > 1 && (
                <div className="inline-flex h-8 items-center rounded-lg border border-zinc-800 bg-zinc-900/70 p-0.5 text-xs">
                  <button
                    type="button"
                    onClick={() => goTo({ source: "", path: "", page: 1 })}
                    className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 font-medium transition ${
                      !activeSource
                        ? "bg-zinc-800 text-white"
                        : "text-zinc-400 hover:text-zinc-200"
                    }`}
                  >
                    <span>All</span>
                    <span className="tabular-nums text-[10px] text-zinc-500">
                      {totalAllItems}
                    </span>
                  </button>
                  {libraries.map((lib) => (
                    <button
                      key={lib.id}
                      type="button"
                      onClick={() => goTo({ source: lib.id, path: "", page: 1 })}
                      className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 font-medium transition ${
                        activeSource === lib.id
                          ? "bg-zinc-800 text-white"
                          : "text-zinc-400 hover:text-zinc-200"
                      }`}
                    >
                      <span>{lib.name}</span>
                      <span className="tabular-nums text-[10px] text-zinc-500">
                        {lib.item_count}
                      </span>
                    </button>
                  ))}
                </div>
              )}

              {/* Folder Tree toggle when browsing a specific source */}
              {activeSource && treeNodes.length > 0 && (
                <button
                  type="button"
                  onClick={() => setTreeOpen((v) => !v)}
                  className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border transition ${
                    treeOpen
                      ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-300"
                      : "border-zinc-800 bg-zinc-900/70 text-zinc-400 hover:text-white"
                  }`}
                  title="Folder tree"
                >
                  <FolderTree className="h-4 w-4" />
                </button>
              )}

              {/* Breadcrumbs when drilled into a folder */}
              {path && (
                <nav className="flex min-w-0 items-center gap-1 overflow-x-auto text-sm">
                  {libraries.length > 1 && (
                    <>
                      <button
                        type="button"
                        onClick={() => goTo({ source: "", path: "", page: 1 })}
                        className="shrink-0 text-zinc-400 hover:text-zinc-200"
                      >
                        All
                      </button>
                      <ChevronRight className="h-3.5 w-3.5 shrink-0 text-zinc-600" />
                    </>
                  )}
                  {breadcrumbs.map((bc, idx) => (
                    <div key={bc.path || "root"} className="flex shrink-0 items-center gap-1">
                      {idx > 0 && <ChevronRight className="h-3.5 w-3.5 text-zinc-600" />}
                      <button
                        type="button"
                        onClick={() => goTo({ source: activeSource, path: bc.path, page: 1 })}
                        className={
                          idx === breadcrumbs.length - 1
                            ? "max-w-[240px] truncate font-semibold text-white"
                            : "max-w-[140px] truncate text-zinc-400 hover:text-zinc-200"
                        }
                      >
                        {bc.name}
                      </button>
                    </div>
                  ))}
                  <span className="ml-1.5 shrink-0 text-xs tabular-nums text-zinc-500">
                    {totalInSubtree}
                  </span>
                  {currentFolder && user?.role === "admin" && (
                    <button
                      type="button"
                      onClick={openFolderEditor}
                      className={`ml-1 flex h-6 w-6 shrink-0 items-center justify-center rounded-md border transition ${
                        editingFolder
                          ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-300"
                          : "border-zinc-800 text-zinc-400 hover:text-white"
                      }`}
                      title="Edit folder title & version note"
                    >
                      <Pencil className="h-3 w-3" />
                    </button>
                  )}
                </nav>
              )}
            </div>

            {/* Right Controls */}
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative">
                <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-zinc-500" />
                <input
                  type="search"
                  value={filterInput}
                  onChange={(e) => setFilterInput(e.target.value)}
                  placeholder="Search..."
                  className="h-8 w-36 rounded-lg border border-zinc-800 bg-zinc-900/80 pl-8 pr-2.5 text-xs text-white placeholder-zinc-500 outline-none focus:w-52 focus:border-indigo-500 sm:w-44"
                />
              </div>

              <div className="inline-flex h-8 rounded-lg border border-zinc-800 bg-zinc-900/80 p-0.5 text-xs">
                {(["smart", "folders", "flat"] as BrowseMode[]).map((m) => (
                  <button
                    key={m}
                    type="button"
                    onClick={() => goTo({ mode: m, page: 1 })}
                    className={`rounded-md px-2.5 font-medium transition ${
                      mode === m ? "bg-zinc-800 text-white" : "text-zinc-400 hover:text-zinc-200"
                    }`}
                  >
                    {m === "smart" ? "Smart" : m === "folders" ? "Folders" : "All"}
                  </button>
                ))}
              </div>

              <select
                value={sort}
                onChange={(e) => goTo({ sort: e.target.value as SortKey, page: 1 })}
                className="h-8 rounded-lg border border-zinc-800 bg-zinc-900/80 px-2 text-xs text-zinc-300 outline-none"
                title="Sort by"
              >
                <option value="recent">Recent</option>
                <option value="name">Name</option>
                <option value="size">Size</option>
                <option value="duration">Duration</option>
              </select>

              <select
                value={pageSize}
                onChange={(e) => changePageSize(Number(e.target.value))}
                className="h-8 rounded-lg border border-zinc-800 bg-zinc-900/80 px-2 text-xs tabular-nums text-zinc-300 outline-none"
                title="Items per page"
              >
                {PAGE_SIZE_OPTIONS.map((n) => (
                  <option key={n} value={n}>
                    {n} / page
                  </option>
                ))}
              </select>

              <button
                type="button"
                onClick={toggleFilenames}
                className={`flex h-8 w-8 items-center justify-center rounded-lg border transition ${
                  showFilenames
                    ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-300"
                    : "border-zinc-800 bg-zinc-900/80 text-zinc-400 hover:text-white"
                }`}
                title={showFilenames ? "Showing raw filenames (click for version tags)" : "Show raw filenames"}
              >
                <FileText className="h-4 w-4" />
              </button>

              <button
                type="button"
                onClick={() => setLayout(layout === "grid" ? "list" : "grid")}
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-zinc-800 bg-zinc-900/80 text-zinc-400 hover:text-white"
                title={layout === "grid" ? "List view" : "Grid view"}
              >
                {layout === "grid" ? (
                  <List className="h-4 w-4" />
                ) : (
                  <LayoutGrid className="h-4 w-4" />
                )}
              </button>
            </div>
          </div>

          {/* Bilingual Folder Subtitle + Raw Folder Name */}
          {currentFolder && (
            <div className="space-y-2">
              <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1 text-xs">
                {currentFolder.original_name && (
                  <span className="text-zinc-300">{currentFolder.original_name}</span>
                )}
                {currentFolder.version_note && (
                  <span className="font-medium text-indigo-300">{currentFolder.version_note}</span>
                )}
                {currentFolder.version_tags.length > 0 && (
                  <span className="text-zinc-500">{currentFolder.version_tags.join(" · ")}</span>
                )}
                <span className="truncate font-mono text-[11px] text-zinc-600">
                  {currentFolder.raw_name}
                </span>
              </div>

              {editingFolder && user?.role === "admin" && (
                <div className="rounded-2xl border border-zinc-800 bg-zinc-900/60 p-4 space-y-3">
                  <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-[1fr_auto_1fr]">
                    <input
                      type="text"
                      value={folderTitleInput}
                      onChange={(e) => setFolderTitleInput(e.target.value)}
                      placeholder="Primary title (e.g. 中文名)"
                      className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
                    />
                    <button
                      type="button"
                      onClick={() => {
                        const a = folderTitleInput;
                        setFolderTitleInput(folderOrigInput);
                        setFolderOrigInput(a);
                      }}
                      className="flex h-9 items-center justify-center rounded-lg border border-zinc-800 px-2.5 text-zinc-400 hover:text-white"
                      title="Swap primary and secondary titles"
                    >
                      <ArrowLeftRight className="h-3.5 w-3.5" />
                    </button>
                    <input
                      type="text"
                      value={folderOrigInput}
                      onChange={(e) => setFolderOrigInput(e.target.value)}
                      placeholder="English / Original title"
                      className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
                    />
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <input
                      type="text"
                      value={folderNoteInput}
                      onChange={(e) => setFolderNoteInput(e.target.value)}
                      placeholder="Version note (e.g. VCB-Studio 1080p, Extended, Complete)"
                      className="min-w-[200px] flex-1 rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
                    />
                    <button
                      type="button"
                      disabled={folderNamingMut.isPending}
                      onClick={() =>
                        folderNamingMut.mutate({
                          library_id: currentFolder.library_id,
                          folder_path: currentFolder.folder_path,
                          custom_title: folderTitleInput.trim() || null,
                          custom_original_title: folderOrigInput.trim() || null,
                          version_note: folderNoteInput.trim() || null,
                        })
                      }
                      className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-400"
                    >
                      <Check className="h-3.5 w-3.5" />
                      Save
                    </button>
                    <button
                      type="button"
                      disabled={folderNamingMut.isPending}
                      onClick={() =>
                        folderNamingMut.mutate({
                          library_id: currentFolder.library_id,
                          folder_path: currentFolder.folder_path,
                          custom_title: null,
                          custom_original_title: null,
                          version_note: null,
                        })
                      }
                      className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-400 hover:text-white"
                      title="Reset to automatic name"
                    >
                      <RotateCcw className="h-3.5 w-3.5" />
                      Reset
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {/* Grid or List */}
          {allEntries.length === 0 ? (
            <div className="rounded-2xl border border-dashed border-zinc-800/80 py-14 text-center text-sm text-zinc-500">
              No items
            </div>
          ) : layout === "grid" ? (
            <div className="grid grid-cols-2 gap-x-4 gap-y-6 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5">
              {pageEntries.map((entry) =>
                entry.kind === "folder" ? (
                  <FolderCard
                    key={`f:${entry.data.library_id}:${entry.data.path}`}
                    folder={entry.data}
                    onOpen={openFolder}
                    showRawFilename={showFilenames}
                    diffTags={collisionDiffs.get(`f:${entry.data.library_id}:${entry.data.path}`)}
                  />
                ) : (
                  <MediaCard
                    key={`m:${entry.data.id}`}
                    item={entry.data}
                    showRawFilename={showFilenames}
                    diffTags={collisionDiffs.get(`m:${entry.data.id}`)}
                  />
                )
              )}
            </div>
          ) : (
            <div className="divide-y divide-zinc-900 rounded-2xl border border-zinc-800/70 bg-zinc-950/60 p-1">
              {pageEntries.map((entry) =>
                entry.kind === "folder" ? (
                  (() => {
                    const fKey = `f:${entry.data.library_id}:${entry.data.path}`;
                    const fDiffs = collisionDiffs.get(fKey) ?? [];
                    const fRes = resolutionLabel(entry.data.width, entry.data.height);
                    return (
                      <button
                        key={`l${fKey}`}
                        type="button"
                        onClick={() => openFolder(entry.data)}
                        title={entry.data.path || entry.data.name}
                        className="flex w-full items-center justify-between gap-3 rounded-xl px-3 py-2.5 text-left transition hover:bg-zinc-900/90"
                      >
                        <div className="flex min-w-0 flex-1 items-center gap-3">
                          <div className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg bg-zinc-900 text-indigo-400">
                            <Folder className="h-4 w-4" />
                          </div>
                          <div className="min-w-0 flex-1 space-y-0.5">
                            <div className="flex items-baseline gap-2">
                              <span className="truncate text-sm font-medium text-zinc-100">
                                {entry.data.display_name}
                              </span>
                              {entry.data.original_name && (
                                <span className="truncate text-xs text-zinc-400">
                                  {entry.data.original_name}
                                </span>
                              )}
                              {entry.data.version_note && (
                                <span className="shrink-0 text-xs font-medium text-indigo-300/90">
                                  {entry.data.version_note}
                                </span>
                              )}
                              {fDiffs.length > 0 && (
                                <span className="shrink-0 text-xs font-medium text-amber-300/90">
                                  {fDiffs.join(" · ")}
                                </span>
                              )}
                            </div>
                            <div className="truncate font-mono text-[11px] text-zinc-500">
                              {entry.data.library_name ? `[${entry.data.library_name}] ` : ""}
                              {entry.data.path || entry.data.name}
                            </div>
                          </div>
                        </div>
                        <div className="flex shrink-0 items-center gap-2 text-xs tabular-nums text-zinc-400">
                          {fRes && (
                            <span className="hidden rounded bg-zinc-800/90 px-1.5 py-0.5 text-[11px] sm:inline">
                              {fRes}
                            </span>
                          )}
                          {entry.data.total_size > 0 && (
                            <span className="hidden text-zinc-500 sm:inline">
                              {formatCompactBytes(entry.data.total_size)}
                            </span>
                          )}
                          <span className="text-xs tabular-nums text-zinc-500">
                            {entry.data.item_count}
                          </span>
                        </div>
                      </button>
                    );
                  })()
                ) : (
                  <MediaListRow
                    key={`lm:${entry.data.id}`}
                    item={entry.data}
                    diffTags={collisionDiffs.get(`m:${entry.data.id}`)}
                  />
                )
              )}
            </div>
          )}

          {/* Row-Aligned Pagination */}
          {totalPages > 1 && (
            <PaginationBar
              current={safePage}
              total={totalPages}
              onChange={(p) => goTo({ page: p })}
            />
          )}
        </div>
      </div>
    </div>
  );
}

function PaginationBar({
  current,
  total,
  onChange,
}: {
  current: number;
  total: number;
  onChange: (page: number) => void;
}) {
  const [jumpValue, setJumpValue] = useState("");
  const pages = buildPageNumbers(current, total);

  const submitJump = (e: React.FormEvent) => {
    e.preventDefault();
    const parsed = Number.parseInt(jumpValue.trim(), 10);
    if (!Number.isFinite(parsed)) return;
    const clamped = Math.min(Math.max(1, parsed), total);
    setJumpValue("");
    if (clamped !== current) {
      onChange(clamped);
    }
  };

  return (
    <div className="flex flex-wrap items-center justify-center gap-x-4 gap-y-3 pt-8 pb-12 sm:pb-16">
      <div className="flex items-center gap-1.5">
        <button
          type="button"
          disabled={current <= 1}
          onClick={() => onChange(current - 1)}
          className="flex h-9 w-9 items-center justify-center rounded-lg border border-zinc-800 bg-zinc-900/70 text-zinc-300 transition hover:border-zinc-700 hover:text-white disabled:opacity-30"
          aria-label="Previous page"
        >
          <ChevronLeft className="h-4 w-4" />
        </button>

        {pages.map((p, idx) =>
          p === "..." ? (
            <span key={`e-${idx}`} className="px-1.5 text-xs text-zinc-600">
              …
            </span>
          ) : (
            <button
              key={p}
              type="button"
              onClick={() => onChange(p)}
              className={`h-9 min-w-9 rounded-lg px-3 text-xs font-medium tabular-nums transition ${
                p === current
                  ? "bg-indigo-500 text-white shadow-sm"
                  : "border border-zinc-800/80 bg-zinc-900/50 text-zinc-400 hover:border-zinc-700 hover:text-white"
              }`}
            >
              {p}
            </button>
          )
        )}

        <button
          type="button"
          disabled={current >= total}
          onClick={() => onChange(current + 1)}
          className="flex h-9 w-9 items-center justify-center rounded-lg border border-zinc-800 bg-zinc-900/70 text-zinc-300 transition hover:border-zinc-700 hover:text-white disabled:opacity-30"
          aria-label="Next page"
        >
          <ChevronRight className="h-4 w-4" />
        </button>
      </div>

      <form onSubmit={submitJump} className="flex items-center gap-1.5 text-xs text-zinc-400">
        <input
          type="text"
          inputMode="numeric"
          pattern="[0-9]*"
          value={jumpValue}
          onChange={(e) => setJumpValue(e.target.value.replace(/[^\d]/g, ""))}
          placeholder={String(current)}
          aria-label="Jump to page"
          className="h-9 w-14 rounded-lg border border-zinc-800 bg-zinc-900/80 px-2 text-center text-xs tabular-nums text-white placeholder-zinc-500 outline-none focus:border-indigo-500"
        />
        <span className="tabular-nums text-zinc-500">/ {total}</span>
        <button
          type="submit"
          disabled={!jumpValue.trim()}
          className="h-9 rounded-lg border border-zinc-800 bg-zinc-900/70 px-2.5 text-xs font-medium text-zinc-300 transition hover:border-zinc-700 hover:text-white disabled:opacity-35"
        >
          Go
        </button>
      </form>
    </div>
  );
}

function buildPageNumbers(current: number, total: number): Array<number | "..."> {
  if (total <= 7) {
    return Array.from({ length: total }, (_, i) => i + 1);
  }
  const out: Array<number | "..."> = [1];
  const left = Math.max(2, current - 1);
  const right = Math.min(total - 1, current + 1);

  if (left > 2) out.push("...");
  for (let p = left; p <= right; p++) out.push(p);
  if (right < total - 1) out.push("...");
  out.push(total);
  return out;
}

function TreeItem({
  node,
  currentPath,
  depth,
  onSelect,
}: {
  node: FolderTreeNode;
  currentPath: string;
  depth: number;
  onSelect: (path: string) => void;
}) {
  const isActive = currentPath === node.path;
  const isAncestor = currentPath.startsWith(`${node.path}/`);
  const [expanded, setExpanded] = useState(isAncestor);

  useEffect(() => {
    if (isAncestor) setExpanded(true);
  }, [isAncestor]);

  const hasChildren = node.children.length > 0;

  return (
    <div>
      <div
        className={`flex items-center gap-1 rounded-lg px-1.5 py-1 text-xs transition ${
          isActive
            ? "bg-indigo-500/20 font-medium text-indigo-200"
            : "text-zinc-300 hover:bg-zinc-800/70"
        }`}
        style={{ paddingLeft: `${depth * 12 + 6}px` }}
      >
        {hasChildren ? (
          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            className="flex h-4 w-4 shrink-0 items-center justify-center text-zinc-500 hover:text-zinc-200"
          >
            {expanded ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
          </button>
        ) : (
          <span className="w-4 shrink-0" />
        )}

        <button
          type="button"
          onClick={() => onSelect(node.path)}
          className="flex min-w-0 flex-1 items-center justify-between gap-2 text-left"
        >
          <span className="truncate">{node.display_name}</span>
          <span className="shrink-0 tabular-nums text-[11px] text-zinc-500">
            {node.item_count}
          </span>
        </button>
      </div>

      {hasChildren && expanded && (
        <div className="space-y-0.5">
          {node.children.map((child) => (
            <TreeItem
              key={child.path}
              node={child}
              currentPath={currentPath}
              depth={depth + 1}
              onSelect={onSelect}
            />
          ))}
        </div>
      )}
    </div>
  );
}
