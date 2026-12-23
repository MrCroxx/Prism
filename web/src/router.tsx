import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  createRootRoute,
  createRoute,
  createRouter,
  Link,
  Outlet,
  useRouterState,
} from "@tanstack/react-router";
import { Activity, ChevronUp, Loader2, LogOut, Search, Settings, Users, X } from "lucide-react";
import { api } from "@/api/client";
import type { JobRecord } from "@/api/types";
import { JobRow } from "@/components/JobRow";
import { LanguageSwitcher } from "@/components/LanguageSwitcher";
import { PrismLogo } from "@/components/PrismLogo";
import { useI18n } from "@/i18n";
import { AuthPage } from "@/pages/AuthPage";
import { HomePage, type BrowseMode } from "@/pages/HomePage";
import { useBrowseStore } from "@/stores/browseStore";

const WatchPage = lazy(() =>
  import("@/pages/WatchPage").then((m) => ({ default: m.WatchPage }))
);
const AdminPage = lazy(() =>
  import("@/pages/AdminPage").then((m) => ({ default: m.AdminPage }))
);

function RouteFallback() {
  const { t } = useI18n();
  return <div className="py-16 text-center text-sm text-zinc-500">{t("common.loading")}</div>;
}

function AppShell() {
  const { t } = useI18n();
  const qc = useQueryClient();
  const [showSwitchLogin, setShowSwitchLogin] = useState(false);
  const [queueOpen, setQueueOpen] = useState(false);
  const mobileSearchInputRef = useRef<HTMLInputElement | null>(null);
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const isBrowseRoute = pathname === "/" || pathname.startsWith("/libraries/");
  const { searchQuery, mobileSearchOpen, setSearchQuery, setMobileSearchOpen } = useBrowseStore();

  useEffect(() => {
    if (!isBrowseRoute && mobileSearchOpen) {
      setMobileSearchOpen(false);
    }
  }, [isBrowseRoute, mobileSearchOpen, setMobileSearchOpen]);

  useEffect(() => {
    if (mobileSearchOpen && isBrowseRoute) {
      mobileSearchInputRef.current?.focus();
    }
  }, [mobileSearchOpen, isBrowseRoute]);

  // Call `/auth/me` immediately to eliminate the serial auth-status -> me waterfall.
  // Only query `/auth/status` when unauthenticated to check whether first-time setup is needed.
  const meQuery = useQuery({
    queryKey: ["me"],
    queryFn: api.me,
    retry: false,
  });

  const authStatus = useQuery({
    queryKey: ["auth-status"],
    queryFn: api.authStatus,
    enabled: meQuery.isError,
    retry: false,
  });

  const jobsQuery = useQuery({
    queryKey: ["jobs"],
    queryFn: api.listJobs,
    enabled: Boolean(meQuery.data),
    refetchInterval: 10_000,
  });

  // Live SSE updates for background job queue
  useEffect(() => {
    if (!meQuery.data) return;
    const es = new EventSource("/api/v1/events", { withCredentials: true });
    es.addEventListener("job", (evt) => {
      try {
        const updated = JSON.parse((evt as MessageEvent<string>).data) as JobRecord;
        qc.setQueryData<JobRecord[]>(["jobs"], (prev) => {
          const list = prev ? [...prev] : [];
          const idx = list.findIndex((j) => j.id === updated.id);
          if (idx >= 0) list[idx] = updated;
          else list.unshift(updated);
          return list.slice(0, 30);
        });
        if (updated.status === "completed") {
          void qc.invalidateQueries({ queryKey: ["libraries"] });
          void qc.invalidateQueries({ queryKey: ["browse"] });
          void qc.invalidateQueries({ queryKey: ["folder-tree"] });
          void qc.invalidateQueries({ queryKey: ["groups"] });
          void qc.invalidateQueries({ queryKey: ["group-items"] });
        }
      } catch {
        // ignore malformed event
      }
    });
    return () => es.close();
  }, [meQuery.data, qc]);

  if (meQuery.isLoading || (meQuery.isError && authStatus.isLoading)) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-zinc-950 text-sm text-zinc-500">
        {t("common.loading")}
      </div>
    );
  }

  if (meQuery.isError && authStatus.data?.needs_setup) {
    return <AuthPage needsSetup={true} />;
  }

  const user = meQuery.data;
  if (!user || showSwitchLogin) {
    return (
      <AuthPage
        needsSetup={false}
        onSuccess={() => setShowSwitchLogin(false)}
        onCancel={user ? () => setShowSwitchLogin(false) : undefined}
      />
    );
  }

  const jobs = jobsQuery.data ?? [];
  const runningJob = jobs.find((j) => j.status === "running");
  const activeCount = jobs.filter((j) => j.status === "running" || j.status === "queued").length;

  return (
    <div className="min-h-screen bg-zinc-950 text-zinc-100">
      <header className="sticky top-0 z-30 border-b border-zinc-800 bg-zinc-900/90 shadow-md shadow-black/40 backdrop-blur-md safe-top">
        <div className="mx-auto flex h-14 max-w-7xl items-center justify-between px-4">
          <Link
            to="/"
            search={{ source: "", group: "", path: "", mode: "smart", page: 1 }}
            className="flex items-center gap-2 font-semibold text-white"
          >
            <div className="flex h-7 w-7 items-center justify-center rounded-lg bg-zinc-900 ring-1 ring-white/10">
              <PrismLogo className="h-4.5 w-4.5" />
            </div>
            <span className="tracking-tight">Prism</span>
          </Link>

          <div className="relative flex items-center gap-1.5 sm:gap-2">
            {/* Collapsible Mobile Search Toggle (folded into the sticky top bar) */}
            {isBrowseRoute && (
              <button
                type="button"
                onClick={() => setMobileSearchOpen(!mobileSearchOpen)}
                className={`relative flex h-8 w-8 items-center justify-center rounded-lg border transition sm:hidden ${
                  mobileSearchOpen || searchQuery.trim().length > 0
                    ? "border-indigo-500/50 bg-indigo-500/15 text-indigo-200"
                    : "border-zinc-700/80 bg-zinc-950/55 text-zinc-300 hover:border-zinc-600 hover:bg-zinc-800/80 hover:text-white"
                }`}
                title={t("common.search")}
                aria-label={t("common.search")}
                aria-expanded={mobileSearchOpen}
              >
                <Search className="h-3.5 w-3.5" />
                {searchQuery.trim().length > 0 && !mobileSearchOpen && (
                  <span className="absolute right-1 top-1 h-1.5 w-1.5 rounded-full bg-indigo-400" />
                )}
              </button>
            )}

            {/* Live Background Queue Pill */}
            <button
              type="button"
              onClick={() => setQueueOpen((v) => !v)}
              className={`inline-flex h-8 items-center gap-1.5 rounded-lg border px-2.5 text-xs transition ${
                activeCount > 0
                  ? "border-indigo-500/45 bg-indigo-500/15 text-indigo-200"
                  : "border-zinc-700/80 bg-zinc-950/55 text-zinc-300 hover:border-zinc-600 hover:bg-zinc-800/80 hover:text-white"
              }`}
              title={t("nav.taskQueue")}
            >
              {activeCount > 0 ? (
                <>
                  <Loader2 className="h-3.5 w-3.5 animate-spin text-indigo-400" />
                  <span className="hidden max-w-[140px] truncate sm:inline">
                    {runningJob
                      ? `${runningJob.kind} ${runningJob.library_name}${
                          runningJob.progress_total > 0
                            ? ` · ${Math.round((runningJob.progress_current / runningJob.progress_total) * 100)}%`
                            : ""
                        }`
                      : t("nav.queued", { count: activeCount })}
                  </span>
                  <span className="sm:hidden tabular-nums">{activeCount}</span>
                </>
              ) : (
                <Activity className="h-3.5 w-3.5" />
              )}
            </button>

            {queueOpen && (
              <>
                <div
                  className="fixed inset-0 z-30"
                  onClick={() => setQueueOpen(false)}
                />
                <div className="absolute right-0 top-10 z-40 w-80 max-w-[90vw] overflow-hidden rounded-2xl border border-zinc-700/85 bg-zinc-900/98 shadow-2xl shadow-black/80 ring-1 ring-white/10 backdrop-blur-xl">
                  <div className="flex items-center justify-between border-b border-zinc-800 px-4 py-2.5 text-xs">
                    <span className="font-semibold text-white">{t("nav.taskQueue")}</span>
                    {user.role === "admin" && (
                      <Link
                        to="/admin"
                        onClick={() => setQueueOpen(false)}
                        className="text-indigo-400 hover:underline"
                      >
                        {t("nav.manage")}
                      </Link>
                    )}
                  </div>
                  <div className="max-h-72 divide-y divide-zinc-900 overflow-y-auto">
                    {jobs.length === 0 ? (
                      <div className="py-8 text-center text-xs text-zinc-500">{t("nav.idle")}</div>
                    ) : (
                      jobs.slice(0, 8).map((job) => <JobRow key={job.id} job={job} />)
                    )}
                  </div>
                </div>
              </>
            )}

            <LanguageSwitcher />

            {user.role === "admin" && (
              <Link
                to="/admin"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-zinc-700/80 bg-zinc-950/55 text-zinc-300 hover:border-zinc-600 hover:bg-zinc-800/80 hover:text-white"
                title={t("nav.settings")}
              >
                <Settings className="h-3.5 w-3.5" />
              </Link>
            )}

            <button
              type="button"
              onClick={() => setShowSwitchLogin(true)}
              className="flex h-8 w-8 items-center justify-center rounded-lg border border-zinc-700/80 bg-zinc-950/55 text-zinc-300 hover:border-zinc-600 hover:bg-zinc-800/80 hover:text-white"
              title={t("nav.switchUser", { username: user.username })}
            >
              <Users className="h-3.5 w-3.5" />
            </button>

            <button
              type="button"
              onClick={async () => {
                await api.logout();
                qc.clear();
                await qc.invalidateQueries({ queryKey: ["auth-status"] });
                await qc.invalidateQueries({ queryKey: ["me"] });
              }}
              className="flex h-8 w-8 items-center justify-center rounded-lg border border-zinc-700/80 bg-zinc-950/55 text-zinc-300 hover:border-zinc-600 hover:bg-zinc-800/80 hover:text-white"
              title={t("nav.signOut")}
            >
              <LogOut className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        {/* Expandable Mobile Search Bar tucked at the very top inside the sticky header */}
        {isBrowseRoute && mobileSearchOpen && (
          <div className="border-t border-zinc-800/80 bg-zinc-900/95 px-4 py-2 sm:hidden">
            <div className="mx-auto flex max-w-7xl items-center gap-2">
              <div className="relative flex-1">
                <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-zinc-500" />
                <input
                  ref={mobileSearchInputRef}
                  type="search"
                  value={searchQuery}
                  onChange={(e) => {
                    const next = e.target.value;
                    setSearchQuery(next);
                    if (next.trim() && window.scrollY > 180) {
                      window.scrollTo({ top: 0, behavior: "smooth" });
                    }
                  }}
                  onKeyDown={(e) => {
                    if (e.key === "Escape") {
                      setMobileSearchOpen(false);
                    } else if (e.key === "Enter") {
                      e.currentTarget.blur();
                    }
                  }}
                  placeholder={t("home.searchPlaceholder")}
                  aria-label={t("common.search")}
                  className="h-9 w-full rounded-lg border border-zinc-700/80 bg-zinc-950/90 pl-9 pr-8 text-[16px] leading-none text-white placeholder-zinc-500 outline-none focus:border-indigo-500"
                />
                {searchQuery && (
                  <button
                    type="button"
                    onClick={() => {
                      setSearchQuery("");
                      mobileSearchInputRef.current?.focus();
                    }}
                    className="absolute right-2 top-1/2 flex h-6 w-6 -translate-y-1/2 items-center justify-center rounded-md text-zinc-400 hover:bg-zinc-800 hover:text-white"
                    aria-label={t("common.close")}
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                )}
              </div>
              <button
                type="button"
                onClick={() => setMobileSearchOpen(false)}
                className="flex h-9 shrink-0 items-center gap-1 rounded-lg border border-zinc-700/80 bg-zinc-950/60 px-2.5 text-xs font-medium text-zinc-300 hover:bg-zinc-800 hover:text-white"
                aria-label={t("home.collapseSearch")}
                title={t("home.collapseSearch")}
              >
                <ChevronUp className="h-3.5 w-3.5" />
                <span>{t("home.collapseSearch")}</span>
              </button>
            </div>
          </div>
        )}
      </header>

      <main className="mx-auto max-w-7xl px-4 py-6 safe-bottom">
        <Outlet />
      </main>
    </div>
  );
}

const rootRoute = createRootRoute({
  component: AppShell,
});

function parseBrowseSearch(search: Record<string, unknown>) {
  return {
    source: typeof search.source === "string" ? search.source : "",
    group: typeof search.group === "string" ? search.group : "",
    path: typeof search.path === "string" ? search.path : "",
    mode:
      search.mode === "folders" || search.mode === "flat"
        ? (search.mode as BrowseMode)
        : ("smart" as BrowseMode),
    page:
      typeof search.page === "number" && Number.isFinite(search.page) && search.page >= 1
        ? Math.floor(search.page)
        : typeof search.page === "string" && Number(search.page) >= 1
          ? Math.floor(Number(search.page))
          : 1,
  };
}

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/",
  validateSearch: parseBrowseSearch,
  component: function IndexRouteComponent() {
    const { source, group, path, mode, page } = indexRoute.useSearch();
    return <HomePage source={source} group={group} path={path} mode={mode} page={page} />;
  },
});

const libraryRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/libraries/$libraryId",
  validateSearch: parseBrowseSearch,
  component: function LibraryRouteComponent() {
    const { libraryId } = libraryRoute.useParams();
    const { group, path, mode, page } = libraryRoute.useSearch();
    return (
      <HomePage
        source={libraryId}
        group={group}
        path={path}
        mode={mode}
        page={page}
      />
    );
  },
});

const watchRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/watch/$itemId",
  component: function WatchRouteComponent() {
    const { itemId } = watchRoute.useParams();
    return (
      <Suspense fallback={<RouteFallback />}>
        <WatchPage itemId={itemId} />
      </Suspense>
    );
  },
});

const adminRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/admin",
  component: function AdminRouteComponent() {
    return (
      <Suspense fallback={<RouteFallback />}>
        <AdminPage />
      </Suspense>
    );
  },
});

const routeTree = rootRoute.addChildren([indexRoute, libraryRoute, watchRoute, adminRoute]);

export const router = createRouter({ routeTree });

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
