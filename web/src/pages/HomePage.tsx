import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import {
  ArrowLeftRight,
  ArrowUp,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Folder,
  FolderPlus,
  FolderTree,
  LayoutGrid,
  List,
  Pencil,
  Plus,
  RotateCcw,
  Search,
  Settings,
  X,
} from "lucide-react";
import { api, formatCompactBytes, resolutionLabel } from "@/api/client";
import type {
  FolderEntry,
  FolderTreeNode,
  MediaGroup,
  MediaItemSummary,
  User,
} from "@/api/types";
import {
  FolderRenameModal,
  GroupFormModal,
  GroupPickerModal,
  ItemIdentifyModal,
  ItemRenameModal,
  MediaInfoModal,
  type GroupPickerTarget,
} from "@/components/MediaActionDialogs";
import {
  FolderCardMenu,
  type FolderMenuAction,
  type MediaMenuAction,
} from "@/components/MediaActionMenu";
import { FolderCard, MediaCard, MediaListRow } from "@/components/MediaCard";
import { useI18n } from "@/i18n";
import { useBrowseStore } from "@/stores/browseStore";
import { computeCollisionDiffs } from "@/utils/versionDiff";
import { clearLocalProgress, saveLocalProgress } from "@/utils/watchProgress";

export type BrowseMode = "smart" | "folders" | "flat";
export type SortKey = "recent" | "name" | "size" | "duration";
type LayoutMode = "grid" | "list";

// 60 = lcm(2, 3, 4, 5): complete, full rows across every grid breakpoint
const PAGE_SIZE_OPTIONS = [30, 60, 120, 240] as const;
const DEFAULT_PAGE_SIZE = 60;
const PAGE_SIZE_KEY = "prism:page_size";
const HOME_CATEGORY_KEY = "prism:home_category";
const SORT_KEY = "prism:sort";
const VALID_SORTS: readonly SortKey[] = ["recent", "name", "size", "duration"];

export type HomeCategory = "all" | "uncategorized";

type GridEntry =
  | { kind: "folder"; data: FolderEntry }
  | { kind: "item"; data: MediaItemSummary };

export function HomePage({
  source,
  group,
  path,
  mode,
  page,
}: {
  source: string;
  group: string;
  path: string;
  mode: BrowseMode;
  page: number;
}) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const user = qc.getQueryData<User>(["me"]);
  const isAdmin = user?.role === "admin";
  const navigate = useNavigate();
  const filterInput = useBrowseStore((s) => s.searchQuery);
  const setFilterInput = useBrowseStore((s) => s.setSearchQuery);
  const deferredFilter = useDeferredValue(filterInput);
  const [showScrollTop, setShowScrollTop] = useState(false);
  const [layout, setLayout] = useState<LayoutMode>("grid");
  const [treeOpen, setTreeOpen] = useState(false);
  const [sort, setSort] = useState<SortKey>(() => {
    try {
      const raw = localStorage.getItem(SORT_KEY) as SortKey | null;
      return raw && VALID_SORTS.includes(raw) ? raw : "recent";
    } catch {
      return "recent";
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
  const [homeCategory, setHomeCategory] = useState<HomeCategory>(() => {
    try {
      return localStorage.getItem(HOME_CATEGORY_KEY) === "uncategorized"
        ? "uncategorized"
        : "all";
    } catch {
      return "all";
    }
  });
  const [editingFolder, setEditingFolder] = useState(false);
  const [folderTitleInput, setFolderTitleInput] = useState("");
  const [folderOrigInput, setFolderOrigInput] = useState("");
  const [folderNoteInput, setFolderNoteInput] = useState("");

  // Dialog states for 3-dot menus & group management
  const [groupPickerTarget, setGroupPickerTarget] = useState<GroupPickerTarget | null>(null);
  const [groupFormState, setGroupFormState] = useState<{ open: boolean; group: MediaGroup | null }>({
    open: false,
    group: null,
  });
  const [infoItem, setInfoItem] = useState<MediaItemSummary | null>(null);
  const [renameItem, setRenameItem] = useState<MediaItemSummary | null>(null);
  const [identifyItem, setIdentifyItem] = useState<MediaItemSummary | null>(null);
  const [renameFolderTarget, setRenameFolderTarget] = useState<FolderEntry | null>(null);
  const [toastMsg, setToastMsg] = useState<string | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const showToast = useCallback((msg: string) => {
    setToastMsg(msg);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => {
      setToastMsg(null);
      toastTimerRef.current = null;
    }, 2600);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    };
  }, []);

  useEffect(() => {
    const onScroll = () => {
      const next = window.scrollY > 280;
      setShowScrollTop((prev) => (prev === next ? prev : next));
    };
    onScroll();
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => window.removeEventListener("scroll", onScroll);
  }, []);

  const activeGroupId = group.trim();
  const activeSource = !activeGroupId && source && source !== "all" ? source : "";

  const librariesQuery = useQuery({
    queryKey: ["libraries"],
    queryFn: api.listLibraries,
  });

  const groupsQuery = useQuery({
    queryKey: ["groups"],
    queryFn: api.listGroups,
  });

  const membershipsQuery = useQuery({
    queryKey: ["group-memberships"],
    queryFn: api.listGroupMemberships,
  });

  const prefsQuery = useQuery({
    queryKey: ["preferences"],
    queryFn: api.getPreferences,
    staleTime: 60_000,
  });

  useEffect(() => {
    const prefs = prefsQuery.data;
    if (!prefs) return;

    const remoteCat = prefs.home_category;
    if (remoteCat === "all" || remoteCat === "uncategorized") {
      setHomeCategory(remoteCat);
      try {
        localStorage.setItem(HOME_CATEGORY_KEY, remoteCat);
      } catch {
        // ignore
      }
    }

    const remoteSort = prefs.sort as SortKey | undefined;
    if (remoteSort && VALID_SORTS.includes(remoteSort)) {
      setSort(remoteSort);
      try {
        localStorage.setItem(SORT_KEY, remoteSort);
      } catch {
        // ignore
      }
    }

    const remotePageSize = Number(prefs.page_size);
    if ((PAGE_SIZE_OPTIONS as readonly number[]).includes(remotePageSize)) {
      setPageSize(remotePageSize);
      try {
        localStorage.setItem(PAGE_SIZE_KEY, String(remotePageSize));
      } catch {
        // ignore
      }
    }
  }, [prefsQuery.data]);

  const saveUserPref = useCallback(
    (patch: Record<string, unknown>) => {
      const existingPrefs = qc.getQueryData<Record<string, unknown>>(["preferences"]) ?? {};
      const merged = { ...existingPrefs, ...patch };
      qc.setQueryData(["preferences"], merged);
      void api.setPreferences(patch).catch(() => {});
    },
    [qc]
  );

  const changeHomeCategory = useCallback(
    (next: HomeCategory) => {
      setHomeCategory(next);
      try {
        localStorage.setItem(HOME_CATEGORY_KEY, next);
      } catch {
        // ignore
      }
      saveUserPref({ home_category: next });
    },
    [saveUserPref]
  );

  const continueQuery = useQuery({
    queryKey: ["continue-watching"],
    queryFn: api.continueWatching,
  });

  const effectiveCategory: HomeCategory = path ? "all" : homeCategory;

  const browseQuery = useQuery({
    queryKey: ["browse", activeSource || "all", path, mode, deferredFilter, sort, effectiveCategory],
    queryFn: () =>
      api.browseUnified({
        source: activeSource || undefined,
        path: activeSource ? path : "",
        mode,
        q: deferredFilter.trim() || undefined,
        sort,
        category: effectiveCategory,
      }),
    enabled: !activeGroupId,
    placeholderData: (prev) => prev,
  });

  const groupItemsQuery = useQuery({
    queryKey: ["group-items", activeGroupId, deferredFilter, sort],
    queryFn: () =>
      api.listGroupItems(activeGroupId, {
        q: deferredFilter.trim() || undefined,
        sort,
      }),
    enabled: Boolean(activeGroupId),
    placeholderData: (prev) => prev,
  });

  const treeQuery = useQuery({
    queryKey: ["folder-tree", activeSource],
    queryFn: () => api.getFolderTree(activeSource),
    enabled: Boolean(activeSource) && !activeGroupId,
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

  const goTo = (next: {
    source?: string;
    group?: string;
    path?: string;
    mode?: BrowseMode;
    page?: number;
  }) => {
    const nextGroup = next.group !== undefined ? next.group : activeGroupId;
    const nextSource = nextGroup
      ? ""
      : next.source !== undefined
        ? next.source
        : activeSource;
    const nextPath = nextGroup
      ? ""
      : next.path !== undefined
        ? next.path
        : nextSource
          ? path
          : "";
    setEditingFolder(false);
    void navigate({
      to: "/",
      search: {
        source: nextSource,
        group: nextGroup,
        path: nextSource ? nextPath : "",
        mode: next.mode ?? mode,
        page: next.page ?? 1,
      },
    });
    if (next.page !== undefined) {
      window.scrollTo({ top: 0, behavior: "smooth" });
    }
  };

  const changeSort = (nextSort: SortKey) => {
    setSort(nextSort);
    try {
      localStorage.setItem(SORT_KEY, nextSort);
    } catch {
      // ignore
    }
    saveUserPref({ sort: nextSort });
    if (page !== 1) {
      void navigate({
        to: "/",
        search: { source: activeSource, group: activeGroupId, path, mode, page: 1 },
        replace: true,
      });
    }
  };

  useEffect(() => {
    if (!activeSource || activeGroupId) setTreeOpen(false);
  }, [activeSource, activeGroupId]);

  useEffect(() => {
    if (page !== 1 && deferredFilter !== "") {
      void navigate({
        to: "/",
        search: { source: activeSource, group: activeGroupId, path, mode, page: 1 },
        replace: true,
      });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [deferredFilter]);

  const invalidateProgressAndViews = useCallback(async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: ["browse"] }),
      qc.invalidateQueries({ queryKey: ["group-items"] }),
      qc.invalidateQueries({ queryKey: ["continue-watching"] }),
    ]);
  }, [qc]);

  const handleMediaAction = useCallback(
    async (action: MediaMenuAction) => {
      switch (action.type) {
        case "play":
          void navigate({ to: "/watch/$itemId", params: { itemId: action.item.id } });
          return;
        case "play_from_start":
          try {
            clearLocalProgress(action.item.id);
            await api.clearProgress(action.item.id);
            await Promise.all([
              invalidateProgressAndViews(),
              qc.invalidateQueries({ queryKey: ["item", action.item.id] }),
            ]);
          } catch {
            // proceed to watch anyway
          }
          void navigate({ to: "/watch/$itemId", params: { itemId: action.item.id } });
          return;
        case "add_to_group":
          setGroupPickerTarget({ kind: "item", item: action.item });
          return;
        case "remove_from_group":
          try {
            await api.removeItemFromGroup(action.groupId, action.item.id);
            await Promise.all([
              qc.invalidateQueries({ queryKey: ["groups"] }),
              qc.invalidateQueries({ queryKey: ["group-memberships"] }),
              qc.invalidateQueries({ queryKey: ["group-items"] }),
              qc.invalidateQueries({ queryKey: ["browse"] }),
              qc.invalidateQueries({ queryKey: ["continue-watching"] }),
              qc.invalidateQueries({ queryKey: ["item-groups", action.item.id] }),
            ]);
            showToast(t("toast.removedFromGroup"));
          } catch {
            showToast(t("toast.removeFromGroupFailed"));
          }
          return;
        case "mark_watched": {
          const dur = action.item.duration_ms ?? action.item.progress?.duration_ms ?? 1000;
          try {
            saveLocalProgress(action.item.id, {
              position_ms: dur,
              duration_ms: dur,
              completed: true,
            });
            await api.saveProgress(action.item.id, {
              position_ms: dur,
              duration_ms: dur,
              completed: true,
            });
            await Promise.all([
              invalidateProgressAndViews(),
              qc.invalidateQueries({ queryKey: ["item", action.item.id] }),
            ]);
            showToast(t("toast.markedWatched"));
          } catch {
            showToast(t("toast.updateWatchStatusFailed"));
          }
          return;
        }
        case "mark_unwatched":
        case "reset_progress":
          try {
            clearLocalProgress(action.item.id);
            await api.clearProgress(action.item.id);
            await Promise.all([
              invalidateProgressAndViews(),
              qc.invalidateQueries({ queryKey: ["item", action.item.id] }),
            ]);
            showToast(
              action.type === "mark_unwatched"
                ? t("toast.markedUnwatched")
                : t("toast.progressReset")
            );
          } catch {
            showToast(t("toast.progressResetFailed"));
          }
          return;
        case "open_folder":
          goTo({
            group: "",
            source: action.item.library_id,
            path: action.item.dir_path,
            mode: "folders",
            page: 1,
          });
          return;
        case "info":
          setInfoItem(action.item);
          return;
        case "download": {
          const a = document.createElement("a");
          a.href = `/api/v1/stream/${encodeURIComponent(action.item.id)}/direct?download=1`;
          a.download = action.item.file_name;
          document.body.appendChild(a);
          a.click();
          document.body.removeChild(a);
          return;
        }
        case "copy_link": {
          const url = `${window.location.origin}/watch/${encodeURIComponent(action.item.id)}`;
          try {
            await navigator.clipboard.writeText(url);
            showToast(t("toast.linkCopied"));
          } catch {
            showToast(t("toast.copyFailed"));
          }
          return;
        }
        case "rename":
          setRenameItem(action.item);
          return;
        case "identify":
          setIdentifyItem(action.item);
          return;
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [invalidateProgressAndViews, navigate, qc, showToast]
  );

  const handleFolderAction = useCallback(
    async (action: FolderMenuAction) => {
      switch (action.type) {
        case "open":
          goTo({ group: "", source: action.folder.library_id, path: action.folder.path, page: 1 });
          return;
        case "add_to_group":
          setGroupPickerTarget({ kind: "folder", folder: action.folder });
          return;
        case "remove_from_group":
          try {
            await api.removeFolderFromGroup(
              action.groupId,
              action.folder.library_id,
              action.folder.path
            );
            await Promise.all([
              qc.invalidateQueries({ queryKey: ["groups"] }),
              qc.invalidateQueries({ queryKey: ["group-memberships"] }),
              qc.invalidateQueries({ queryKey: ["group-items"] }),
              qc.invalidateQueries({ queryKey: ["browse"] }),
              qc.invalidateQueries({ queryKey: ["continue-watching"] }),
              qc.invalidateQueries({
                queryKey: ["folder-groups", action.folder.library_id, action.folder.path],
              }),
            ]);
            showToast(t("toast.removedFolderFromGroup"));
          } catch {
            showToast(t("toast.removeFolderFailed"));
          }
          return;
        case "rename":
          setRenameFolderTarget(action.folder);
          return;
      }
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [activeGroupId, activeSource, mode, path, qc, showToast]
  );

  const libraries = librariesQuery.data ?? [];
  const groups = groupsQuery.data ?? [];
  const itemMemberships = membershipsQuery.data?.items ?? {};
  const folderMemberships = membershipsQuery.data?.folders ?? {};
  const continueItems = continueQuery.data ?? [];
  const treeNodes = treeQuery.data ?? [];

  const activeGroupObj = activeGroupId
    ? (groups.find((g) => g.id === activeGroupId) ??
        (groupItemsQuery.data?.group.id === activeGroupId ? groupItemsQuery.data.group : null))
    : null;

  const data = browseQuery.data;
  const folders = activeGroupId ? (groupItemsQuery.data?.folders ?? []) : (data?.folders ?? []);
  const items = activeGroupId ? (groupItemsQuery.data?.items ?? []) : (data?.items ?? []);
  const breadcrumbs = activeGroupId ? [] : (data?.breadcrumbs ?? []);
  const currentFolder = activeGroupId ? null : (data?.current_folder ?? null);
  const totalInSubtree = activeGroupId
    ? folders.length + items.length
    : (data?.total_items_in_subtree ?? 0);

  const collisionDiffs = useMemo(
    () => computeCollisionDiffs(folders, items),
    [folders, items]
  );

  if (librariesQuery.isLoading && !browseQuery.data && !groupItemsQuery.data) {
    return <div className="py-16 text-center text-sm text-zinc-500">{t("common.loading")}</div>;
  }

  if (libraries.length === 0 && !librariesQuery.isLoading) {
    return (
      <div className="rounded-2xl border border-dashed border-zinc-800 py-16 text-center text-sm text-zinc-500">
        {t("home.noLibraries")}{" "}
        <Link to="/admin" className="text-indigo-400 hover:underline">
          {t("nav.settings")}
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
    saveUserPref({ page_size: nextSize });
    const nextPage = Math.max(1, Math.floor(startIdx / nextSize) + 1);
    if (nextPage !== page) {
      goTo({ page: nextPage });
    }
  };

  const showContinue =
    continueItems.length > 0 &&
    !path &&
    !activeGroupId &&
    safePage === 1 &&
    !deferredFilter.trim();

  const openFolder = (folder: FolderEntry) => {
    goTo({ group: "", source: folder.library_id, path: folder.path, page: 1 });
  };

  const openFolderEditor = () => {
    if (!currentFolder) return;
    setFolderTitleInput(currentFolder.custom_title ?? currentFolder.display_name);
    setFolderOrigInput(currentFolder.custom_original_title ?? currentFolder.original_name ?? "");
    setFolderNoteInput(currentFolder.version_note ?? "");
    setEditingFolder((v) => !v);
  };

  const totalAllItems = libraries.reduce((sum, l) => sum + l.item_count, 0);
  const activeGroupSummary = activeGroupObj
    ? { id: activeGroupObj.id, name: activeGroupObj.name }
    : null;

  return (
    <div className="space-y-7 pb-10">
      {/* Continue Watching Strip */}
      {showContinue && (
        <section className="space-y-3">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
            {t("home.continueWatching")}
          </h2>
          <div className="grid grid-cols-2 gap-x-4 gap-y-5 sm:grid-cols-3 lg:grid-cols-5">
            {continueItems.slice(0, 5).map((item) => (
              <MediaCard
                key={item.id}
                item={item}
                isAdmin={isAdmin}
                groupCount={itemMemberships[item.id]?.length ?? 0}
                onMenuAction={(a) => void handleMediaAction(a)}
              />
            ))}
          </div>
        </section>
      )}

      {/* Unified Media Workspace */}
      <div className="flex gap-6">
        {/* Desktop Folder Tree Sidebar (when a source is active) */}
        {treeOpen && activeSource && treeNodes.length > 0 && (
          <aside className="hidden w-64 shrink-0 lg:block">
            <div className="sticky top-20 flex max-h-[calc(100vh-6rem)] flex-col overflow-hidden rounded-2xl border border-zinc-700/80 bg-zinc-900/75 shadow-lg shadow-black/40 ring-1 ring-white/[0.06]">
              <div className="flex shrink-0 items-center justify-between border-b border-zinc-800 px-4 py-2.5">
                <span className="text-xs font-semibold text-zinc-300">{t("home.folders")}</span>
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
                  <span className="truncate">{data?.library?.name ?? t("home.root")}</span>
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
              className="h-full w-72 max-w-[85vw] overflow-y-auto border-r border-zinc-700/85 bg-zinc-900 p-4 shadow-2xl shadow-black/80 ring-1 ring-white/10"
              onClick={(e) => e.stopPropagation()}
            >
              <div className="mb-3 flex items-center justify-between">
                <span className="text-sm font-semibold text-white">{t("home.folders")}</span>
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
                <span>{data?.library?.name ?? t("home.root")}</span>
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
                <div className="inline-flex h-8 items-center rounded-lg border border-zinc-700/80 bg-zinc-900/90 p-0.5 text-xs">
                  <button
                    type="button"
                    onClick={() => goTo({ group: "", source: "", path: "", page: 1 })}
                    className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 font-medium transition ${
                      !activeSource && !activeGroupId
                        ? "bg-zinc-800 text-white"
                        : "text-zinc-400 hover:text-zinc-200"
                    }`}
                  >
                    <span>{t("common.all")}</span>
                    <span className="tabular-nums text-[10px] text-zinc-500">
                      {totalAllItems}
                    </span>
                  </button>
                  {libraries.map((lib) => (
                    <button
                      key={lib.id}
                      type="button"
                      onClick={() => goTo({ group: "", source: lib.id, path: "", page: 1 })}
                      className={`inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 font-medium transition ${
                        !activeGroupId && activeSource === lib.id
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
              {activeSource && !activeGroupId && treeNodes.length > 0 && (
                <button
                  type="button"
                  onClick={() => setTreeOpen((v) => !v)}
                  className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border transition ${
                    treeOpen
                      ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-300"
                      : "border-zinc-800 bg-zinc-900/70 text-zinc-400 hover:text-white"
                  }`}
                  title={t("home.folderTree")}
                >
                  <FolderTree className="h-4 w-4" />
                </button>
              )}

              {/* Breadcrumbs when drilled into a folder */}
              {path && !activeGroupId && (
                <nav className="flex min-w-0 items-center gap-1 overflow-x-auto text-sm">
                  {libraries.length > 1 && (
                    <>
                      <button
                        type="button"
                        onClick={() => goTo({ group: "", source: "", path: "", page: 1 })}
                        className="shrink-0 text-zinc-400 hover:text-zinc-200"
                      >
                        {t("common.all")}
                      </button>
                      <ChevronRight className="h-3.5 w-3.5 shrink-0 text-zinc-600" />
                    </>
                  )}
                  {breadcrumbs.map((bc, idx) => (
                    <div key={bc.path || "root"} className="flex shrink-0 items-center gap-1">
                      {idx > 0 && <ChevronRight className="h-3.5 w-3.5 text-zinc-600" />}
                      <button
                        type="button"
                        onClick={() => goTo({ group: "", source: activeSource, path: bc.path, page: 1 })}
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
                  {currentFolder && (
                    <button
                      type="button"
                      onClick={() =>
                        setGroupPickerTarget({
                          kind: "folder",
                          folder: {
                            library_id: currentFolder.library_id,
                            path: currentFolder.folder_path,
                            display_name: currentFolder.display_name,
                            item_count: totalInSubtree,
                          },
                        })
                      }
                      className={`ml-1 flex h-6 items-center gap-1 rounded-md border px-1.5 text-[11px] transition ${
                        (folderMemberships[
                          `${currentFolder.library_id}:${currentFolder.folder_path}`
                        ]?.length ?? 0) > 0
                          ? "border-indigo-500/50 bg-indigo-500/15 text-indigo-300"
                          : "border-zinc-800 text-zinc-400 hover:text-white"
                      }`}
                      title={t("home.addFolderToGroup")}
                    >
                      <FolderPlus className="h-3 w-3" />
                      {(folderMemberships[
                        `${currentFolder.library_id}:${currentFolder.folder_path}`
                      ]?.length ?? 0) > 0 && (
                        <span className="tabular-nums">
                          {
                            folderMemberships[
                              `${currentFolder.library_id}:${currentFolder.folder_path}`
                            ].length
                          }
                        </span>
                      )}
                    </button>
                  )}
                  {currentFolder && isAdmin && (
                    <button
                      type="button"
                      onClick={openFolderEditor}
                      className={`ml-1 flex h-6 w-6 shrink-0 items-center justify-center rounded-md border transition ${
                        editingFolder
                          ? "border-indigo-500/60 bg-indigo-500/15 text-indigo-300"
                          : "border-zinc-800 text-zinc-400 hover:text-white"
                      }`}
                      title={t("home.editFolderTitle")}
                    >
                      <Pencil className="h-3 w-3" />
                    </button>
                  )}
                </nav>
              )}
            </div>

            {/* Right Controls */}
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative hidden sm:block">
                <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-zinc-500" />
                <input
                  type="search"
                  value={filterInput}
                  onChange={(e) => setFilterInput(e.target.value)}
                  placeholder={t("home.searchPlaceholder")}
                  className="h-8 w-44 rounded-lg border border-zinc-700/80 bg-zinc-900/90 pl-8 pr-2.5 text-xs text-white placeholder-zinc-500 outline-none focus:w-52 focus:border-indigo-500"
                />
              </div>

              {!activeGroupId && (
                <div className="inline-flex h-8 rounded-lg border border-zinc-700/80 bg-zinc-900/90 p-0.5 text-xs">
                  {(["smart", "folders", "flat"] as BrowseMode[]).map((m) => (
                    <button
                      key={m}
                      type="button"
                      onClick={() => goTo({ mode: m, page: 1 })}
                      title={
                        m === "smart"
                          ? t("home.mode.smartTip")
                          : m === "folders"
                            ? t("home.mode.foldersTip")
                            : t("home.mode.flatTip")
                      }
                      className={`rounded-md px-2.5 font-medium transition ${
                        mode === m ? "bg-zinc-800 text-white" : "text-zinc-400 hover:text-zinc-200"
                      }`}
                    >
                      {m === "smart"
                        ? t("home.mode.smart")
                        : m === "folders"
                          ? t("home.mode.folders")
                          : t("home.mode.flat")}
                    </button>
                  ))}
                </div>
              )}

              <select
                value={sort}
                onChange={(e) => changeSort(e.target.value as SortKey)}
                className="h-8 rounded-lg border border-zinc-700/80 bg-zinc-900/90 px-2 text-xs text-zinc-200 outline-none"
                title={t("home.sortBy")}
              >
                <option value="recent">{t("home.sort.recent")}</option>
                <option value="name">{t("home.sort.name")}</option>
                <option value="size">{t("home.sort.size")}</option>
                <option value="duration">{t("home.sort.duration")}</option>
              </select>

              <select
                value={pageSize}
                onChange={(e) => changePageSize(Number(e.target.value))}
                className="h-8 rounded-lg border border-zinc-700/80 bg-zinc-900/90 px-2 text-xs tabular-nums text-zinc-200 outline-none"
                title={t("home.itemsPerPage")}
              >
                {PAGE_SIZE_OPTIONS.map((n) => (
                  <option key={n} value={n}>
                    {t("home.perPage", { n })}
                  </option>
                ))}
              </select>

              <button
                type="button"
                onClick={() => setLayout(layout === "grid" ? "list" : "grid")}
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-zinc-700/80 bg-zinc-900/90 text-zinc-300 hover:border-zinc-600 hover:text-white"
                title={layout === "grid" ? t("home.listView") : t("home.gridView")}
              >
                {layout === "grid" ? (
                  <List className="h-4 w-4" />
                ) : (
                  <LayoutGrid className="h-4 w-4" />
                )}
              </button>
            </div>
          </div>

          {/* Home View Filter (All / Uncategorized) + Groups Strip */}
          {!path && (
            <div className="flex flex-wrap items-center gap-2">
              <div
                className="inline-flex h-7 items-center rounded-lg border border-zinc-800 bg-zinc-900/80 p-0.5 text-xs"
                title={t("home.defaultView")}
              >
                <button
                  type="button"
                  onClick={() => {
                    changeHomeCategory("all");
                    if (activeGroupId) goTo({ group: "", page: 1 });
                    else if (page !== 1) goTo({ page: 1 });
                  }}
                  className={`rounded-md px-2.5 py-0.5 font-medium transition ${
                    !activeGroupId && homeCategory === "all"
                      ? "bg-zinc-800 text-white"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  {t("common.all")}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    changeHomeCategory("uncategorized");
                    if (activeGroupId) goTo({ group: "", page: 1 });
                    else if (page !== 1) goTo({ page: 1 });
                  }}
                  className={`rounded-md px-2.5 py-0.5 font-medium transition ${
                    !activeGroupId && homeCategory === "uncategorized"
                      ? "bg-indigo-500/25 text-indigo-200"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  {t("home.uncategorized")}
                </button>
              </div>

              <span className="h-4 w-px bg-zinc-800" />

              <div className="flex flex-wrap items-center gap-1.5">
                {groups.map((g) => {
                  const isActive = activeGroupId === g.id;
                  return (
                    <div
                      key={g.id}
                      className={`inline-flex h-7 items-center overflow-hidden rounded-lg border text-xs font-medium transition ${
                        isActive
                          ? "border-indigo-500/60 bg-indigo-500/20 text-indigo-200"
                          : "border-zinc-700/80 bg-zinc-900/75 text-zinc-300 hover:border-zinc-600 hover:text-white"
                      }`}
                    >
                      <button
                        type="button"
                        onClick={() => goTo({ group: isActive ? "" : g.id, page: 1 })}
                        className="inline-flex h-full items-center gap-1.5 pl-2.5 pr-1.5"
                        title={g.description ? `${g.name} — ${g.description}` : g.name}
                      >
                        <span className="max-w-[160px] truncate">{g.name}</span>
                        <span
                          className={`tabular-nums text-[10px] ${
                            isActive ? "text-indigo-300/90" : "text-zinc-500"
                          }`}
                        >
                          {g.item_count}
                        </span>
                      </button>
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          setGroupFormState({ open: true, group: g });
                        }}
                        className={`flex h-full items-center justify-center border-l px-1.5 transition ${
                          isActive
                            ? "border-indigo-500/30 text-indigo-300/80 hover:bg-indigo-500/25 hover:text-white"
                            : "border-zinc-800 text-zinc-500 hover:bg-zinc-800/90 hover:text-zinc-200"
                        }`}
                        aria-label={t("home.groupSettings", { name: g.name })}
                        title={t("home.groupSettings", { name: g.name })}
                      >
                        <Settings className="h-3 w-3" />
                      </button>
                    </div>
                  );
                })}
                <button
                  type="button"
                  onClick={() => setGroupFormState({ open: true, group: null })}
                  className="inline-flex h-7 items-center gap-1 rounded-lg border border-dashed border-zinc-800 px-2.5 text-xs text-zinc-400 transition hover:border-zinc-600 hover:text-zinc-200"
                >
                  <Plus className="h-3.5 w-3.5" />
                  {t("common.new")}
                </button>
              </div>
            </div>
          )}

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
                      placeholder={t("dialog.title")}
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
                      title={t("dialog.swapTitles")}
                    >
                      <ArrowLeftRight className="h-3.5 w-3.5" />
                    </button>
                    <input
                      type="text"
                      value={folderOrigInput}
                      onChange={(e) => setFolderOrigInput(e.target.value)}
                      placeholder={t("dialog.originalTitle")}
                      className="rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
                    />
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <input
                      type="text"
                      value={folderNoteInput}
                      onChange={(e) => setFolderNoteInput(e.target.value)}
                      placeholder={t("dialog.versionNote")}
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
                      {t("common.save")}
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
                      title={t("dialog.resetAutoName")}
                    >
                      <RotateCcw className="h-3.5 w-3.5" />
                      {t("common.reset")}
                    </button>
                  </div>
                </div>
              )}
            </div>
          )}

          {/* Grid or List */}
          {allEntries.length === 0 ? (
            <div className="rounded-2xl border border-dashed border-zinc-800/80 py-14 text-center text-sm text-zinc-500">
              {t("home.noItems")}
            </div>
          ) : layout === "grid" ? (
            <div className="grid grid-cols-2 gap-x-4 gap-y-6 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5">
              {pageEntries.map((entry) =>
                entry.kind === "folder" ? (
                  <FolderCard
                    key={`f:${entry.data.library_id}:${entry.data.path}`}
                    folder={entry.data}
                    onOpen={openFolder}
                    diffTags={collisionDiffs.get(`f:${entry.data.library_id}:${entry.data.path}`)}
                    isAdmin={isAdmin}
                    groupCount={
                      folderMemberships[`${entry.data.library_id}:${entry.data.path}`]?.length ?? 0
                    }
                    activeGroup={activeGroupSummary}
                    onMenuAction={(a) => void handleFolderAction(a)}
                  />
                ) : (
                  <MediaCard
                    key={`m:${entry.data.id}`}
                    item={entry.data}
                    diffTags={collisionDiffs.get(`m:${entry.data.id}`)}
                    isAdmin={isAdmin}
                    groupCount={itemMemberships[entry.data.id]?.length ?? 0}
                    activeGroup={activeGroupSummary}
                    showOpenFolder={Boolean(
                      activeGroupId || !activeSource || entry.data.dir_path !== path
                    )}
                    onMenuAction={(a) => void handleMediaAction(a)}
                  />
                )
              )}
            </div>
          ) : (
            <div className="divide-y divide-zinc-800/80 rounded-2xl border border-zinc-800 bg-zinc-900/55 p-1">
              {pageEntries.map((entry) =>
                entry.kind === "folder" ? (
                  (() => {
                    const fKey = `f:${entry.data.library_id}:${entry.data.path}`;
                    const fDiffs = collisionDiffs.get(fKey) ?? [];
                    const fRes = resolutionLabel(entry.data.width, entry.data.height);
                    return (
                      <div
                        key={`l${fKey}`}
                        className="group flex items-center gap-1 rounded-xl px-3 py-2.5 transition hover:bg-zinc-900/90"
                      >
                        <button
                          type="button"
                          onClick={() => openFolder(entry.data)}
                          title={entry.data.path || entry.data.name}
                          className="flex min-w-0 flex-1 items-center justify-between gap-3 text-left"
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
                        <div className="shrink-0 pl-1">
                          <FolderCardMenu
                            folder={entry.data}
                            isAdmin={isAdmin}
                            groupCount={
                              folderMemberships[`${entry.data.library_id}:${entry.data.path}`]
                                ?.length ?? 0
                            }
                            activeGroup={activeGroupSummary}
                            variant="inline"
                            onAction={(a) => void handleFolderAction(a)}
                          />
                        </div>
                      </div>
                    );
                  })()
                ) : (
                  <MediaListRow
                    key={`lm:${entry.data.id}`}
                    item={entry.data}
                    diffTags={collisionDiffs.get(`m:${entry.data.id}`)}
                    isAdmin={isAdmin}
                    groupCount={itemMemberships[entry.data.id]?.length ?? 0}
                    activeGroup={activeGroupSummary}
                    showOpenFolder={Boolean(
                      activeGroupId || !activeSource || entry.data.dir_path !== path
                    )}
                    onMenuAction={(a) => void handleMediaAction(a)}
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

      {/* Action Modals */}
      {groupPickerTarget && (
        <GroupPickerModal
          target={groupPickerTarget}
          onClose={() => setGroupPickerTarget(null)}
          onToast={showToast}
        />
      )}

      {groupFormState.open && (
        <GroupFormModal
          group={groupFormState.group}
          onClose={() => setGroupFormState({ open: false, group: null })}
          onSaved={(saved) => {
            showToast(
              groupFormState.group
                ? t("toast.groupUpdated")
                : t("toast.groupCreated", { name: saved.name })
            );
          }}
          onDeleted={(deletedId) => {
            showToast(t("toast.groupDeleted"));
            if (activeGroupId === deletedId) {
              goTo({ group: "", source: "", path: "", page: 1 });
            }
          }}
        />
      )}

      {infoItem && (
        <MediaInfoModal
          item={infoItem}
          onClose={() => setInfoItem(null)}
          onToast={showToast}
        />
      )}

      {renameItem && (
        <ItemRenameModal
          item={renameItem}
          onClose={() => setRenameItem(null)}
          onToast={showToast}
        />
      )}

      {renameFolderTarget && (
        <FolderRenameModal
          folder={renameFolderTarget}
          onClose={() => setRenameFolderTarget(null)}
          onToast={showToast}
        />
      )}

      {identifyItem && (
        <ItemIdentifyModal
          item={identifyItem}
          onClose={() => setIdentifyItem(null)}
          onToast={showToast}
        />
      )}

      {/* Floating Back-to-Top Button (appears after scrolling down) */}
      <button
        type="button"
        onClick={() => window.scrollTo({ top: 0, behavior: "smooth" })}
        aria-label={t("home.backToTop")}
        title={t("home.backToTop")}
        style={{ bottom: "calc(1.25rem + env(safe-area-inset-bottom, 0px))" }}
        className={`fixed right-4 z-30 flex h-11 w-11 items-center justify-center rounded-full border border-zinc-700/85 bg-zinc-900/90 text-zinc-100 shadow-xl shadow-black/70 ring-1 ring-white/10 backdrop-blur-md transition-all duration-200 hover:border-indigo-400/60 hover:bg-zinc-800 hover:text-white active:scale-95 sm:right-6 ${
          showScrollTop
            ? "translate-y-0 opacity-100"
            : "pointer-events-none translate-y-3 opacity-0"
        }`}
      >
        <ArrowUp className="h-4.5 w-4.5" />
      </button>

      {/* Lightweight Toast */}
      {toastMsg && (
        <div
          style={{
            bottom: showScrollTop
              ? "calc(4.75rem + env(safe-area-inset-bottom, 0px))"
              : "calc(1.5rem + env(safe-area-inset-bottom, 0px))",
          }}
          className="pointer-events-none fixed right-4 z-50 rounded-xl border border-zinc-800 bg-zinc-900/95 px-4 py-2.5 text-xs font-medium text-zinc-100 shadow-2xl backdrop-blur sm:right-6"
        >
          {toastMsg}
        </div>
      )}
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
  const { t } = useI18n();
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
          aria-label={t("home.prevPage")}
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
          aria-label={t("home.nextPage")}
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
          aria-label={t("home.jumpToPage")}
          className="h-9 w-14 rounded-lg border border-zinc-800 bg-zinc-900/80 px-2 text-center text-xs tabular-nums text-white placeholder-zinc-500 outline-none focus:border-indigo-500"
        />
        <span className="tabular-nums text-zinc-500">/ {total}</span>
        <button
          type="submit"
          disabled={!jumpValue.trim()}
          className="h-9 rounded-lg border border-zinc-800 bg-zinc-900/70 px-2.5 text-xs font-medium text-zinc-300 transition hover:border-zinc-700 hover:text-white disabled:opacity-35"
        >
          {t("common.go")}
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
