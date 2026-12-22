import type {
  AuthResponse,
  BrowseResponse,
  ClientCapabilities,
  FolderTreeNode,
  FontsListResponse,
  GroupItemsResponse,
  GroupMemberships,
  HardwareProfile,
  JobRecord,
  Library,
  LibraryKind,
  MediaGroup,
  MediaItemDetail,
  MediaItemSummary,
  MetadataCandidate,
  PendingReviewEntry,
  PlaybackPlanResponse,
  ServerSettings,
  SubtitleTrack,
  TrickplayManifest,
  User,
  UserRole,
  WatchProgress,
} from "./types";

export class ApiError extends Error {
  status: number;
  code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const isFormData = init?.body instanceof FormData;
  const res = await fetch(path, {
    ...init,
    credentials: "include",
    headers: {
      ...(!isFormData && init?.body ? { "Content-Type": "application/json" } : {}),
      ...(init?.headers ?? {}),
    },
  });

  if (res.status === 204 || res.status === 202) {
    return undefined as T;
  }

  if (!res.ok) {
    let code = "error";
    let message = `Request failed (${res.status})`;
    try {
      const data = (await res.json()) as { error?: string; code?: string };
      if (data.error) message = data.error;
      if (data.code) code = data.code;
    } catch {
      // ignore
    }
    throw new ApiError(res.status, code, message);
  }

  return (await res.json()) as T;
}

export const api = {
  // Auth
  authStatus: () => request<{ needs_setup: boolean }>("/api/v1/auth/status"),
  setupAdmin: (username: string, password: string) =>
    request<AuthResponse>("/api/v1/auth/setup", {
      method: "POST",
      body: JSON.stringify({ username, password }),
    }),
  login: (username: string, password: string) =>
    request<AuthResponse>("/api/v1/auth/login", {
      method: "POST",
      body: JSON.stringify({ username, password }),
    }),
  logout: () => request<void>("/api/v1/auth/logout", { method: "POST" }),
  me: () => request<User>("/api/v1/auth/me"),

  // Libraries & Browsing
  listLibraries: () => request<Library[]>("/api/v1/libraries"),
  createLibrary: (name: string, root_path: string, kind: LibraryKind) =>
    request<Library>("/api/v1/libraries", {
      method: "POST",
      body: JSON.stringify({ name, root_path, kind }),
    }),
  deleteLibrary: (id: string) =>
    request<void>(`/api/v1/libraries/${encodeURIComponent(id)}`, { method: "DELETE" }),
  scanLibrary: (id: string) =>
    request<JobRecord>(`/api/v1/libraries/${encodeURIComponent(id)}/scan`, { method: "POST" }),
  scrapeLibrary: (id: string) =>
    request<JobRecord>(`/api/v1/admin/libraries/${encodeURIComponent(id)}/scrape`, { method: "POST" }),
  listJobs: () => request<JobRecord[]>("/api/v1/jobs"),
  scanAll: () => request<void>("/api/v1/admin/jobs/scan-all", { method: "POST" }),
  scrapeAll: () => request<void>("/api/v1/admin/jobs/scrape-all", { method: "POST" }),
  browseUnified: (opts?: {
    source?: string;
    path?: string;
    mode?: string;
    q?: string;
    sort?: string;
    category?: "all" | "uncategorized";
  }) => {
    const params = new URLSearchParams();
    if (opts?.source) params.set("source", opts.source);
    if (opts?.path) params.set("path", opts.path);
    if (opts?.mode) params.set("mode", opts.mode);
    if (opts?.q) params.set("q", opts.q);
    if (opts?.sort) params.set("sort", opts.sort);
    if (opts?.category) params.set("category", opts.category);
    const qs = params.toString();
    return request<BrowseResponse>(`/api/v1/browse${qs ? `?${qs}` : ""}`);
  },
  browseLibrary: (
    id: string,
    opts?: {
      path?: string;
      mode?: string;
      q?: string;
      sort?: string;
      category?: "all" | "uncategorized";
    }
  ) => {
    const params = new URLSearchParams();
    if (opts?.path) params.set("path", opts.path);
    if (opts?.mode) params.set("mode", opts.mode);
    if (opts?.q) params.set("q", opts.q);
    if (opts?.sort) params.set("sort", opts.sort);
    if (opts?.category) params.set("category", opts.category);
    const qs = params.toString();
    return request<BrowseResponse>(
      `/api/v1/libraries/${encodeURIComponent(id)}/browse${qs ? `?${qs}` : ""}`
    );
  },
  getFolderTree: (id: string) =>
    request<FolderTreeNode[]>(`/api/v1/libraries/${encodeURIComponent(id)}/tree`),

  // Media & Playback
  search: (q: string) =>
    request<MediaItemSummary[]>(`/api/v1/search?q=${encodeURIComponent(q)}`),
  getItem: (id: string) =>
    request<MediaItemDetail>(`/api/v1/items/${encodeURIComponent(id)}`),
  continueWatching: () => request<MediaItemSummary[]>("/api/v1/continue-watching"),
  planPlayback: (itemId: string, caps: ClientCapabilities) =>
    request<PlaybackPlanResponse>(`/api/v1/playback/${encodeURIComponent(itemId)}/plan`, {
      method: "POST",
      body: JSON.stringify(caps),
    }),
  stopSession: (sessionId: string) =>
    request<void>(`/api/v1/sessions/${encodeURIComponent(sessionId)}`, { method: "DELETE" }),
  getItemFonts: (itemId: string) =>
    request<FontsListResponse>(`/api/v1/items/${encodeURIComponent(itemId)}/fonts`),
  getTrickplay: (itemId: string) =>
    request<TrickplayManifest>(`/api/v1/items/${encodeURIComponent(itemId)}/trickplay`),
  uploadSubtitle: (itemId: string, file: File, language?: string) => {
    const fd = new FormData();
    fd.append("file", file);
    if (language) fd.append("language", language);
    return request<SubtitleTrack>(`/api/v1/items/${encodeURIComponent(itemId)}/subtitles/upload`, {
      method: "POST",
      body: fd,
    });
  },
  saveProgress: (
    itemId: string,
    payload: {
      position_ms: number;
      duration_ms: number;
      completed?: boolean;
      subtitle_offset_ms?: number;
      preferred_audio_track?: number | null;
      preferred_sub_id?: string | null;
    }
  ) =>
    request<WatchProgress>(`/api/v1/progress/${encodeURIComponent(itemId)}`, {
      method: "PUT",
      keepalive: true,
      body: JSON.stringify(payload),
    }),
  clearProgress: (itemId: string) =>
    request<void>(`/api/v1/progress/${encodeURIComponent(itemId)}`, {
      method: "DELETE",
    }),
  getPreferences: () => request<Record<string, unknown>>("/api/v1/preferences"),
  setPreferences: (prefs: Record<string, unknown>) =>
    request<Record<string, unknown>>("/api/v1/preferences", {
      method: "PUT",
      body: JSON.stringify(prefs),
    }),

  // Per-user Media Groups (Collections)
  listGroups: () => request<MediaGroup[]>("/api/v1/groups"),
  listGroupMemberships: () => request<GroupMemberships>("/api/v1/groups/memberships"),
  createGroup: (
    name: string,
    description?: string | null,
    hide_from_continue_watching = false
  ) =>
    request<MediaGroup>("/api/v1/groups", {
      method: "POST",
      body: JSON.stringify({
        name,
        description: description ?? null,
        hide_from_continue_watching,
      }),
    }),
  updateGroup: (
    id: string,
    name: string,
    description?: string | null,
    hide_from_continue_watching?: boolean
  ) =>
    request<MediaGroup>(`/api/v1/groups/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify({
        name,
        description: description ?? null,
        ...(hide_from_continue_watching !== undefined ? { hide_from_continue_watching } : {}),
      }),
    }),
  deleteGroup: (id: string) =>
    request<void>(`/api/v1/groups/${encodeURIComponent(id)}`, { method: "DELETE" }),
  listGroupItems: (id: string, opts?: { q?: string; sort?: string }) => {
    const params = new URLSearchParams();
    if (opts?.q) params.set("q", opts.q);
    if (opts?.sort) params.set("sort", opts.sort);
    const qs = params.toString();
    return request<GroupItemsResponse>(
      `/api/v1/groups/${encodeURIComponent(id)}/items${qs ? `?${qs}` : ""}`
    );
  },
  addItemsToGroup: (groupId: string, media_item_ids: string[]) =>
    request<MediaGroup>(`/api/v1/groups/${encodeURIComponent(groupId)}/items`, {
      method: "POST",
      body: JSON.stringify({ media_item_ids }),
    }),
  addFolderToGroup: (groupId: string, library_id: string, folder_path: string) =>
    request<MediaGroup>(`/api/v1/groups/${encodeURIComponent(groupId)}/folder`, {
      method: "POST",
      body: JSON.stringify({ library_id, folder_path }),
    }),
  removeFolderFromGroup: (groupId: string, library_id: string, folder_path: string) => {
    const params = new URLSearchParams({ library_id, folder_path });
    return request<void>(
      `/api/v1/groups/${encodeURIComponent(groupId)}/folder?${params.toString()}`,
      { method: "DELETE" }
    );
  },
  removeItemFromGroup: (groupId: string, itemId: string) =>
    request<void>(
      `/api/v1/groups/${encodeURIComponent(groupId)}/items/${encodeURIComponent(itemId)}`,
      { method: "DELETE" }
    ),
  getItemGroups: (itemId: string) =>
    request<string[]>(`/api/v1/items/${encodeURIComponent(itemId)}/groups`),
  getFolderGroups: (library_id: string, folder_path: string) => {
    const params = new URLSearchParams({ library_id, folder_path });
    return request<string[]>(`/api/v1/folders/groups?${params.toString()}`);
  },

  // Admin: Users, Hardware, Settings & Metadata Review
  listUsers: () => request<User[]>("/api/v1/admin/users"),
  createUser: (username: string, password: string, role: UserRole, library_ids: string[]) =>
    request<User>("/api/v1/admin/users", {
      method: "POST",
      body: JSON.stringify({ username, password, role, library_ids }),
    }),
  setUserLibraries: (userId: string, library_ids: string[]) =>
    request<User>(`/api/v1/admin/users/${encodeURIComponent(userId)}/libraries`, {
      method: "PUT",
      body: JSON.stringify({ library_ids }),
    }),
  deleteUser: (userId: string) =>
    request<void>(`/api/v1/admin/users/${encodeURIComponent(userId)}`, { method: "DELETE" }),
  getHardware: () => request<HardwareProfile>("/api/v1/system/hardware"),
  reprobeHardware: () =>
    request<HardwareProfile>("/api/v1/system/hardware/reprobe", { method: "POST" }),
  getServerSettings: () => request<ServerSettings>("/api/v1/admin/settings"),
  updateServerSettings: (settings: ServerSettings) =>
    request<ServerSettings>("/api/v1/admin/settings", {
      method: "PUT",
      body: JSON.stringify(settings),
    }),
  listPendingMetadata: () => request<PendingReviewEntry[]>("/api/v1/admin/metadata/pending"),
  searchMetadata: (q: string, provider: "tmdb" | "bangumi", year?: number | null) =>
    request<MetadataCandidate[]>(
      `/api/v1/admin/metadata/search?q=${encodeURIComponent(q)}&provider=${encodeURIComponent(provider)}${year ? `&year=${year}` : ""}`
    ),
  matchItemMetadata: (itemId: string, candidate: MetadataCandidate) =>
    request<void>(`/api/v1/admin/items/${encodeURIComponent(itemId)}/metadata/match`, {
      method: "POST",
      body: JSON.stringify(candidate),
    }),
  unmatchItemMetadata: (itemId: string) =>
    request<void>(`/api/v1/admin/items/${encodeURIComponent(itemId)}/metadata/unmatch`, {
      method: "POST",
    }),
  updateItemNaming: (
    itemId: string,
    payload: {
      custom_title: string | null;
      custom_original_title: string | null;
      version_note: string | null;
    }
  ) =>
    request<void>(`/api/v1/admin/items/${encodeURIComponent(itemId)}/naming`, {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
  updateFolderNaming: (payload: {
    library_id: string;
    folder_path: string;
    custom_title: string | null;
    custom_original_title: string | null;
    version_note: string | null;
  }) =>
    request<void>("/api/v1/admin/folders/naming", {
      method: "PUT",
      body: JSON.stringify(payload),
    }),
};

/** Detects iOS / iPadOS devices (all iOS browsers run on Apple WebKit). */
export function isIosDevice(): boolean {
  if (typeof navigator === "undefined") return false;
  const ua = navigator.userAgent;
  return (
    /iPad|iPhone|iPod/.test(ua) ||
    (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
  );
}

/** Detects coarse-pointer / touch-primary devices (phones & tablets). */
export function isTouchDevice(): boolean {
  if (typeof window === "undefined") return false;
  return (
    "ontouchstart" in window ||
    navigator.maxTouchPoints > 0 ||
    window.matchMedia?.("(pointer: coarse)").matches
  );
}

/** Probes real browser codec & HDR capabilities so Safari/mobile gets optimal Remux vs Transcode. */
export function detectClientCapabilities(): ClientCapabilities {
  const ua = navigator.userAgent;
  // All iOS browsers (Safari, Chrome CriOS, Firefox FxiOS, PWA, WebViews) share Apple WebKit
  const isIos = isIosDevice();
  const isSafari = isIos || /^((?!chrome|android|crios|fxios).)*safari/i.test(ua);

  const video = document.createElement("video");
  const mse =
    typeof window !== "undefined"
      ? (window as unknown as { ManagedMediaSource?: typeof MediaSource }).ManagedMediaSource ??
        window.MediaSource
      : undefined;

  const canCodec = (mime: string) => {
    if (mse && typeof mse.isTypeSupported === "function" && mse.isTypeSupported(mime)) {
      return true;
    }
    return video.canPlayType(mime) === "probably" || video.canPlayType(mime) === "maybe";
  };

  const supportsHevc =
    canCodec('video/mp4; codecs="hvc1.1.6.L120.90"') ||
    canCodec('video/mp4; codecs="hvc1.2.4.L153.B0"');
  const supportsAv1 = canCodec('video/mp4; codecs="av01.0.08M.08"');
  const supportsOpus = !isSafari && canCodec('audio/webm; codecs="opus"');
  const supportsHdr10 =
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(dynamic-range: high)").matches;

  return {
    is_safari: isSafari,
    supports_hevc: supportsHevc,
    supports_av1: supportsAv1,
    supports_hdr10: supportsHdr10,
    supports_opus: supportsOpus,
  };
}

export function formatDuration(ms: number | null | undefined): string {
  if (!ms || ms <= 0) return "--:--";
  const totalSec = Math.floor(ms / 1000);
  const h = Math.floor(totalSec / 3600);
  const m = Math.floor((totalSec % 3600) / 60);
  const s = totalSec % 60;
  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${m}:${String(s).padStart(2, "0")}`;
}

export function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const idx = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const val = bytes / 1024 ** idx;
  return `${val.toFixed(idx >= 2 ? 2 : 0)} ${units[idx]}`;
}

export function formatCompactBytes(bytes: number): string {
  if (bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const idx = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), units.length - 1);
  const val = bytes / 1024 ** idx;
  const digits = idx >= 3 ? (val >= 10 ? 0 : 1) : 0;
  return `${val.toFixed(digits)} ${units[idx]}`;
}

export function resolutionLabel(width: number | null, height: number | null): string | null {
  if (!width || !height) return null;
  if (width >= 3800 || height >= 2100) return "4K";
  if (width >= 1900 || height >= 1040) return "1080p";
  if (width >= 1260 || height >= 700) return "720p";
  return `${height}p`;
}
