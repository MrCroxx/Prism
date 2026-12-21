import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  Cpu,
  FolderPlus,
  Loader2,
  RefreshCw,
  Save,
  Sparkles,
  Trash2,
  UserPlus,
  X,
} from "lucide-react";
import { api, ApiError } from "@/api/client";
import type {
  JobRecord,
  LibraryKind,
  MetadataCandidate,
  ServerSettings,
  UserRole,
} from "@/api/types";

type SettingsTab = "libraries" | "queue" | "users" | "system";

export function AdminPage({ initialTab }: { initialTab?: SettingsTab }) {
  const qc = useQueryClient();
  const [tab, setTab] = useState<SettingsTab>(initialTab ?? "libraries");

  const [libName, setLibName] = useState("");
  const [libPath, setLibPath] = useState("");
  const [libKind, setLibKind] = useState<LibraryKind>("mixed");
  const [libError, setLibError] = useState<string | null>(null);

  const [newUsername, setNewUsername] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [newRole, setNewRole] = useState<UserRole>("user");
  const [newUserLibs, setNewUserLibs] = useState<string[]>([]);
  const [userError, setUserError] = useState<string | null>(null);

  const [settingsForm, setSettingsForm] = useState<ServerSettings>({
    tmdb_api_key: "",
    bangumi_token: "",
    metadata_language: "zh-CN",
    hw_accel_mode: "auto",
    auth_bypass_cidrs: "",
  });
  const [settingsSaved, setSettingsSaved] = useState(false);

  const librariesQuery = useQuery({ queryKey: ["libraries"], queryFn: api.listLibraries });
  const jobsQuery = useQuery({
    queryKey: ["jobs"],
    queryFn: api.listJobs,
    refetchInterval: 4000,
  });
  const usersQuery = useQuery({ queryKey: ["admin-users"], queryFn: api.listUsers });
  const hwQuery = useQuery({ queryKey: ["system-hw"], queryFn: api.getHardware });
  const settingsQuery = useQuery({ queryKey: ["admin-settings"], queryFn: api.getServerSettings });
  const pendingMetaQuery = useQuery({
    queryKey: ["admin-pending-meta"],
    queryFn: api.listPendingMetadata,
  });

  useEffect(() => {
    if (settingsQuery.data) setSettingsForm(settingsQuery.data);
  }, [settingsQuery.data]);

  const createLibMut = useMutation({
    mutationFn: () => api.createLibrary(libName, libPath, libKind),
    onSuccess: async () => {
      setLibName("");
      setLibPath("");
      setLibError(null);
      await qc.invalidateQueries({ queryKey: ["libraries"] });
      await qc.invalidateQueries({ queryKey: ["jobs"] });
    },
    onError: (e) => setLibError(e instanceof ApiError ? e.message : "Failed to add library"),
  });

  const deleteLibMut = useMutation({
    mutationFn: (id: string) => api.deleteLibrary(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["libraries"] }),
  });

  const scanLibMut = useMutation({
    mutationFn: (id: string) => api.scanLibrary(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["jobs"] }),
  });

  const scrapeLibMut = useMutation({
    mutationFn: (id: string) => api.scrapeLibrary(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["jobs"] }),
  });

  const scanAllMut = useMutation({
    mutationFn: api.scanAll,
    onSuccess: () => qc.invalidateQueries({ queryKey: ["jobs"] }),
  });

  const scrapeAllMut = useMutation({
    mutationFn: api.scrapeAll,
    onSuccess: () => qc.invalidateQueries({ queryKey: ["jobs"] }),
  });

  const createUserMut = useMutation({
    mutationFn: () => api.createUser(newUsername, newPassword, newRole, newUserLibs),
    onSuccess: async () => {
      setNewUsername("");
      setNewPassword("");
      setNewUserLibs([]);
      setUserError(null);
      await qc.invalidateQueries({ queryKey: ["admin-users"] });
    },
    onError: (e) => setUserError(e instanceof ApiError ? e.message : "Failed to create user"),
  });

  const toggleUserLibMut = useMutation({
    mutationFn: ({ userId, libraryIds }: { userId: string; libraryIds: string[] }) =>
      api.setUserLibraries(userId, libraryIds),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["admin-users"] }),
  });

  const deleteUserMut = useMutation({
    mutationFn: (id: string) => api.deleteUser(id),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["admin-users"] }),
  });

  const reprobeHwMut = useMutation({
    mutationFn: api.reprobeHardware,
    onSuccess: (data) => qc.setQueryData(["system-hw"], data),
  });

  const saveSettingsMut = useMutation({
    mutationFn: () => api.updateServerSettings(settingsForm),
    onSuccess: async (saved) => {
      setSettingsForm(saved);
      setSettingsSaved(true);
      window.setTimeout(() => setSettingsSaved(false), 2000);
      await qc.invalidateQueries({ queryKey: ["system-hw"] });
    },
  });

  const confirmCandidateMut = useMutation({
    mutationFn: ({ itemId, candidate }: { itemId: string; candidate: MetadataCandidate }) =>
      api.matchItemMetadata(itemId, candidate),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["admin-pending-meta"] }),
  });

  const dismissPendingMut = useMutation({
    mutationFn: (itemId: string) => api.unmatchItemMetadata(itemId),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["admin-pending-meta"] }),
  });

  const libraries = librariesQuery.data ?? [];
  const jobs = jobsQuery.data ?? [];
  const users = usersQuery.data ?? [];
  const hw = hwQuery.data;
  const pendingEntries = pendingMetaQuery.data ?? [];

  const activeJobCount = jobs.filter((j) => j.status === "running" || j.status === "queued").length;

  return (
    <div className="mx-auto max-w-4xl space-y-6">
      {/* Clean Tab Header */}
      <div className="flex flex-wrap items-center justify-between gap-4 border-b border-zinc-800/80 pb-3">
        <h1 className="text-lg font-semibold text-white">Settings</h1>
        <nav className="inline-flex rounded-xl border border-zinc-800 bg-zinc-900/70 p-1 text-xs">
          {(
            [
              { id: "libraries", label: "Libraries" },
              {
                id: "queue",
                label: "Queue",
                badge: activeJobCount + pendingEntries.length,
              },
              { id: "users", label: "Users" },
              { id: "system", label: "System" },
            ] as const
          ).map((t) => (
            <button
              key={t.id}
              type="button"
              onClick={() => setTab(t.id)}
              className={`inline-flex items-center gap-1.5 rounded-lg px-3.5 py-1.5 font-medium transition ${
                tab === t.id ? "bg-zinc-800 text-white" : "text-zinc-400 hover:text-zinc-200"
              }`}
            >
              {t.label}
              {"badge" in t && t.badge > 0 && (
                <span className="rounded-full bg-indigo-500/25 px-1.5 py-0.2 text-[10px] tabular-nums text-indigo-300">
                  {t.badge}
                </span>
              )}
            </button>
          ))}
        </nav>
      </div>

      {/* TAB 1: Libraries */}
      {tab === "libraries" && (
        <div className="space-y-5">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              createLibMut.mutate();
            }}
            className="grid grid-cols-1 gap-2.5 sm:grid-cols-12"
          >
            <input
              type="text"
              required
              placeholder="Name"
              value={libName}
              onChange={(e) => setLibName(e.target.value)}
              className="rounded-xl border border-zinc-800 bg-zinc-900/70 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500 sm:col-span-3"
            />
            <input
              type="text"
              required
              placeholder="/media/movies"
              value={libPath}
              onChange={(e) => setLibPath(e.target.value)}
              className="rounded-xl border border-zinc-800 bg-zinc-900/70 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500 sm:col-span-5"
            />
            <select
              value={libKind}
              onChange={(e) => setLibKind(e.target.value as LibraryKind)}
              className="rounded-xl border border-zinc-800 bg-zinc-900/70 px-3 py-2 text-sm text-white sm:col-span-2"
            >
              <option value="mixed">Mixed</option>
              <option value="movie">Movies</option>
              <option value="tv">TV</option>
              <option value="anime">Anime</option>
            </select>
            <button
              type="submit"
              disabled={createLibMut.isPending}
              className="inline-flex items-center justify-center gap-1.5 rounded-xl bg-indigo-500 px-3 py-2 text-sm font-medium text-white hover:bg-indigo-400 sm:col-span-2"
            >
              <FolderPlus className="h-4 w-4" />
              Add
            </button>
          </form>

          {libError && <p className="text-xs text-red-400">{libError}</p>}

          <div className="divide-y divide-zinc-800/70 rounded-2xl border border-zinc-800/80 bg-zinc-900/40">
            {libraries.length === 0 ? (
              <div className="py-10 text-center text-sm text-zinc-500">No libraries</div>
            ) : (
              libraries.map((lib) => (
                <div key={lib.id} className="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 text-sm font-medium text-white">
                      <span>{lib.name}</span>
                      <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] uppercase text-zinc-400">
                        {lib.kind}
                      </span>
                    </div>
                    <div className="text-xs text-zinc-500">
                      {lib.root_path} · {lib.item_count}
                    </div>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => scanLibMut.mutate(lib.id)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-300 hover:border-zinc-700 hover:text-white"
                    >
                      <RefreshCw className="h-3.5 w-3.5" />
                      Scan
                    </button>
                    <button
                      type="button"
                      onClick={() => scrapeLibMut.mutate(lib.id)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-300 hover:border-zinc-700 hover:text-white"
                    >
                      <Sparkles className="h-3.5 w-3.5 text-indigo-400" />
                      Scrape
                    </button>
                    <button
                      type="button"
                      onClick={() => deleteLibMut.mutate(lib.id)}
                      className="rounded-lg p-1.5 text-zinc-500 hover:text-red-400"
                      title="Delete"
                    >
                      <Trash2 className="h-4 w-4" />
                    </button>
                  </div>
                </div>
              ))
            )}
          </div>
        </div>
      )}

      {/* TAB 2: Background Task Queue & Metadata Review */}
      {tab === "queue" && (
        <div className="space-y-6">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold text-zinc-200">Background Tasks</h2>
            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={() => scanAllMut.mutate()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-1.5 text-xs text-zinc-200 hover:border-zinc-700"
              >
                <RefreshCw className="h-3.5 w-3.5" />
                Scan All
              </button>
              <button
                type="button"
                onClick={() => scrapeAllMut.mutate()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-1.5 text-xs text-zinc-200 hover:border-zinc-700"
              >
                <Sparkles className="h-3.5 w-3.5 text-indigo-400" />
                Scrape All
              </button>
            </div>
          </div>

          <div className="divide-y divide-zinc-800/70 rounded-2xl border border-zinc-800/80 bg-zinc-900/40">
            {jobs.length === 0 ? (
              <div className="py-10 text-center text-sm text-zinc-500">Queue idle</div>
            ) : (
              jobs.map((job) => <JobRow key={job.id} job={job} />)
            )}
          </div>

          {pendingEntries.length > 0 && (
            <div className="space-y-3">
              <h2 className="text-sm font-semibold text-zinc-200">
                Metadata Review ({pendingEntries.length})
              </h2>
              <div className="space-y-3">
                {pendingEntries.map(({ item, candidates }) => (
                  <div
                    key={item.id}
                    className="rounded-2xl border border-zinc-800/80 bg-zinc-900/40 p-4 space-y-3"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate text-sm font-medium text-white">
                        {item.display_title}
                      </span>
                      <button
                        type="button"
                        onClick={() => dismissPendingMut.mutate(item.id)}
                        className="inline-flex shrink-0 items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1 text-xs text-zinc-400 hover:text-white"
                      >
                        <X className="h-3 w-3" />
                        Skip
                      </button>
                    </div>
                    <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                      {candidates.map((c) => (
                        <div
                          key={`${c.provider}-${c.external_id}`}
                          className="flex items-center gap-2.5 rounded-xl border border-zinc-800 bg-zinc-950/60 p-2 text-xs"
                        >
                          {c.poster_url && (
                            <img
                              src={c.poster_url}
                              alt={c.title}
                              className="h-12 w-8 shrink-0 rounded object-cover"
                            />
                          )}
                          <div className="min-w-0 flex-1">
                            <div className="truncate font-medium text-zinc-100">
                              {c.title} {c.year ? `(${c.year})` : ""}
                            </div>
                            <div className="text-[10px] uppercase text-zinc-500">
                              {c.provider} · {Math.round(c.confidence * 100)}%
                            </div>
                          </div>
                          <button
                            type="button"
                            onClick={() =>
                              confirmCandidateMut.mutate({ itemId: item.id, candidate: c })
                            }
                            className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-indigo-500/20 px-2.5 py-1 text-indigo-300 hover:bg-indigo-500/35"
                          >
                            <Check className="h-3 w-3" />
                            Apply
                          </button>
                        </div>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      {/* TAB 3: Users & Library ACL */}
      {tab === "users" && (
        <div className="space-y-5">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              createUserMut.mutate();
            }}
            className="space-y-3 rounded-2xl border border-zinc-800/80 bg-zinc-900/40 p-4"
          >
            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-4">
              <input
                type="text"
                required
                placeholder="Username"
                value={newUsername}
                onChange={(e) => setNewUsername(e.target.value)}
                className="rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
              />
              <input
                type="password"
                required
                minLength={6}
                placeholder="Password"
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
                className="rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
              />
              <select
                value={newRole}
                onChange={(e) => setNewRole(e.target.value as UserRole)}
                className="rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 text-sm text-white"
              >
                <option value="user">User</option>
                <option value="admin">Admin</option>
              </select>
              <button
                type="submit"
                disabled={createUserMut.isPending}
                className="inline-flex items-center justify-center gap-1.5 rounded-xl bg-indigo-500 px-3 py-2 text-sm font-medium text-white hover:bg-indigo-400"
              >
                <UserPlus className="h-4 w-4" />
                Add User
              </button>
            </div>

            {newRole === "user" && libraries.length > 0 && (
              <div className="flex flex-wrap items-center gap-2 pt-1">
                {libraries.map((lib) => {
                  const checked = newUserLibs.includes(lib.id);
                  return (
                    <button
                      key={lib.id}
                      type="button"
                      onClick={() =>
                        setNewUserLibs((prev) =>
                          checked ? prev.filter((id) => id !== lib.id) : [...prev, lib.id]
                        )
                      }
                      className={`rounded-lg px-2.5 py-1 text-xs transition ${
                        checked
                          ? "bg-indigo-500/25 text-indigo-200 ring-1 ring-indigo-500/50"
                          : "bg-zinc-900 text-zinc-400 ring-1 ring-zinc-800"
                      }`}
                    >
                      {lib.name}
                    </button>
                  );
                })}
              </div>
            )}
            {userError && <p className="text-xs text-red-400">{userError}</p>}
          </form>

          <div className="divide-y divide-zinc-800/70 rounded-2xl border border-zinc-800/80 bg-zinc-900/40">
            {users.map((u) => (
              <div key={u.id} className="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
                <div className="space-y-2">
                  <div className="flex items-center gap-2 text-sm font-medium text-white">
                    {u.username}
                    <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] uppercase text-zinc-400">
                      {u.role}
                    </span>
                  </div>
                  {u.role === "user" && (
                    <div className="flex flex-wrap gap-1.5">
                      {libraries.map((lib) => {
                        const hasAccess = u.library_ids.includes(lib.id);
                        return (
                          <button
                            key={lib.id}
                            type="button"
                            onClick={() => {
                              const next = hasAccess
                                ? u.library_ids.filter((id) => id !== lib.id)
                                : [...u.library_ids, lib.id];
                              toggleUserLibMut.mutate({ userId: u.id, libraryIds: next });
                            }}
                            className={`rounded-lg px-2.5 py-1 text-xs transition ${
                              hasAccess
                                ? "bg-indigo-500/25 text-indigo-200 ring-1 ring-indigo-500/50"
                                : "bg-zinc-950 text-zinc-500 ring-1 ring-zinc-800"
                            }`}
                          >
                            {lib.name}
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>

                {u.role !== "admin" && (
                  <button
                    type="button"
                    onClick={() => deleteUserMut.mutate(u.id)}
                    className="rounded-lg p-1.5 text-zinc-500 hover:text-red-400"
                    title="Delete"
                  >
                    <Trash2 className="h-4 w-4" />
                  </button>
                )}
              </div>
            ))}
          </div>
        </div>
      )}

      {/* TAB 4: System & Hardware */}
      {tab === "system" && (
        <div className="space-y-5">
          {hw && (
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-zinc-800/80 bg-zinc-900/40 px-4 py-3.5 text-xs">
              <div className="flex flex-wrap items-center gap-2.5">
                <Cpu className="h-4 w-4 text-indigo-400" />
                <span className="font-semibold text-white">
                  {hw.active_backend.toUpperCase()}
                </span>
                <span className="text-zinc-400">
                  {hw.active_device || `${hw.cpu_threads} threads`}
                </span>
                <div className="flex gap-1.5">
                  {hw.backends.map((b) => (
                    <span
                      key={b.backend}
                      className={`rounded px-1.5 py-0.5 text-[10px] uppercase ${
                        b.available
                          ? "bg-emerald-500/15 text-emerald-300"
                          : "bg-zinc-800/80 text-zinc-500"
                      }`}
                    >
                      {b.backend}
                    </span>
                  ))}
                </div>
              </div>
              <button
                type="button"
                onClick={() => reprobeHwMut.mutate()}
                disabled={reprobeHwMut.isPending}
                className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1 text-zinc-300 hover:text-white"
              >
                <RefreshCw
                  className={`h-3.5 w-3.5 ${reprobeHwMut.isPending ? "animate-spin" : ""}`}
                />
                Probe
              </button>
            </div>
          )}

          <form
            onSubmit={(e) => {
              e.preventDefault();
              saveSettingsMut.mutate();
            }}
            className="grid grid-cols-1 gap-4 rounded-2xl border border-zinc-800/80 bg-zinc-900/40 p-5 sm:grid-cols-2"
          >
            <div>
              <label className="mb-1.5 block text-xs font-medium text-zinc-400">TMDB API Key</label>
              <input
                type="password"
                value={settingsForm.tmdb_api_key}
                onChange={(e) => setSettingsForm({ ...settingsForm, tmdb_api_key: e.target.value })}
                className="w-full rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-zinc-400">Bangumi Token</label>
              <input
                type="password"
                value={settingsForm.bangumi_token}
                onChange={(e) =>
                  setSettingsForm({ ...settingsForm, bangumi_token: e.target.value })
                }
                className="w-full rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-zinc-400">Language</label>
              <select
                value={settingsForm.metadata_language}
                onChange={(e) =>
                  setSettingsForm({ ...settingsForm, metadata_language: e.target.value })
                }
                className="w-full rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 text-sm text-white"
              >
                <option value="zh-CN">简体中文</option>
                <option value="zh-TW">繁體中文</option>
                <option value="en-US">English</option>
                <option value="ja-JP">日本語</option>
              </select>
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-zinc-400">Hardware</label>
              <select
                value={settingsForm.hw_accel_mode}
                onChange={(e) =>
                  setSettingsForm({ ...settingsForm, hw_accel_mode: e.target.value })
                }
                className="w-full rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 text-sm text-white"
              >
                <option value="auto">Auto</option>
                <option value="nvenc">NVENC</option>
                <option value="vaapi">VA-API</option>
                <option value="cpu">CPU</option>
              </select>
            </div>
            <div className="sm:col-span-2">
              <label className="mb-1.5 block text-xs font-medium text-zinc-400">
                Auth Bypass CIDRs
              </label>
              <input
                type="text"
                value={settingsForm.auth_bypass_cidrs}
                onChange={(e) =>
                  setSettingsForm({ ...settingsForm, auth_bypass_cidrs: e.target.value })
                }
                placeholder="127.0.0.0/8,::1/128,192.168.1.0/24,100.64.0.0/10"
                className="w-full rounded-xl border border-zinc-800 bg-zinc-950 px-3 py-2 font-mono text-xs text-white outline-none focus:border-indigo-500"
              />
            </div>
            <div className="flex items-center gap-3 sm:col-span-2">
              <button
                type="submit"
                disabled={saveSettingsMut.isPending}
                className="inline-flex items-center gap-1.5 rounded-xl bg-indigo-500 px-4 py-2 text-sm font-medium text-white hover:bg-indigo-400"
              >
                <Save className="h-4 w-4" />
                Save
              </button>
              {settingsSaved && <span className="text-xs text-emerald-400">Saved</span>}
            </div>
          </form>
        </div>
      )}
    </div>
  );
}

export function JobRow({ job }: { job: JobRecord }) {
  const pct =
    job.progress_total > 0
      ? Math.min(100, Math.round((job.progress_current / job.progress_total) * 100))
      : job.status === "completed"
        ? 100
        : 0;

  return (
    <div className="space-y-1.5 px-4 py-3 text-xs">
      <div className="flex items-center justify-between gap-2">
        <div className="flex min-w-0 items-center gap-2">
          {job.status === "running" && (
            <Loader2 className="h-3.5 w-3.5 shrink-0 animate-spin text-indigo-400" />
          )}
          <span className="rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] font-medium uppercase text-zinc-300">
            {job.kind}
          </span>
          <span className="truncate font-medium text-white">{job.library_name}</span>
        </div>
        <span className="shrink-0 tabular-nums text-zinc-400">
          {job.progress_total > 0
            ? `${job.progress_current} / ${job.progress_total}`
            : job.status}
        </span>
      </div>

      {(job.status === "running" || job.status === "queued") && (
        <div className="h-1.5 w-full overflow-hidden rounded-full bg-zinc-800">
          <div
            className="h-full bg-indigo-500 transition-all duration-300"
            style={{ width: `${Math.max(4, pct)}%` }}
          />
        </div>
      )}

      {job.message && <div className="truncate text-[11px] text-zinc-500">{job.message}</div>}
    </div>
  );
}
