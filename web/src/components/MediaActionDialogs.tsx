import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  ArrowLeftRight,
  Check,
  Copy,
  Download,
  Film,
  FolderPlus,
  Play,
  Plus,
  RotateCcw,
  Search,
  Trash2,
  X,
} from "lucide-react";
import {
  api,
  ApiError,
  formatBytes,
  formatDuration,
  resolutionLabel,
} from "@/api/client";
import type {
  FolderEntry,
  MediaGroup,
  MediaItemSummary,
  MetadataCandidate,
} from "@/api/types";
import { useI18n } from "@/i18n";

function ModalFrame({
  title,
  subtitle,
  maxWidth = "max-w-md",
  footer,
  onClose,
  children,
}: {
  title: string;
  subtitle?: string | null;
  maxWidth?: string;
  footer?: React.ReactNode;
  onClose: () => void;
  children: React.ReactNode;
}) {
  const { t } = useI18n();
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCloseRef.current();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm"
      onClick={onClose}
    >
      <div
        className={`w-full ${maxWidth} max-h-[85vh] flex flex-col overflow-hidden rounded-2xl border border-zinc-700/85 bg-zinc-900 shadow-2xl shadow-black/80 ring-1 ring-white/10`}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="flex items-start justify-between gap-3 border-b border-zinc-800 px-5 py-4">
          <div className="min-w-0">
            <h3 className="truncate text-sm font-semibold text-white">{title}</h3>
            {subtitle && (
              <p className="mt-0.5 truncate text-xs text-zinc-400">{subtitle}</p>
            )}
          </div>
          <button
            type="button"
            onClick={onClose}
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-zinc-400 hover:bg-zinc-900 hover:text-white"
            aria-label={t("common.close")}
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto p-5">{children}</div>
        {footer && (
          <div className="shrink-0 border-t border-zinc-800/80 px-5 py-3.5">{footer}</div>
        )}
      </div>
    </div>,
    document.body
  );
}

// ---------------- Add to Group Picker Modal ----------------

export type GroupPickerTarget =
  | { kind: "item"; item: MediaItemSummary }
  | {
      kind: "folder";
      folder: {
        library_id: string;
        path: string;
        display_name: string;
        item_count?: number;
      };
    };

export function GroupPickerModal({
  target,
  onClose,
  onToast,
}: {
  target: GroupPickerTarget;
  onClose: () => void;
  onToast?: (msg: string) => void;
}) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const [newName, setNewName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [saving, setSaving] = useState(false);
  const [initialized, setInitialized] = useState(false);
  const [initialIds, setInitialIds] = useState<Set<string>>(() => new Set());
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());

  const groupsQuery = useQuery({
    queryKey: ["groups"],
    queryFn: api.listGroups,
  });

  const itemGroupsQuery = useQuery({
    queryKey: ["item-groups", target.kind === "item" ? target.item.id : ""],
    queryFn: () =>
      target.kind === "item" ? api.getItemGroups(target.item.id) : Promise.resolve([]),
    enabled: target.kind === "item",
  });

  const folderGroupsQuery = useQuery({
    queryKey: [
      "folder-groups",
      target.kind === "folder" ? target.folder.library_id : "",
      target.kind === "folder" ? target.folder.path : "",
    ],
    queryFn: () =>
      target.kind === "folder"
        ? api.getFolderGroups(target.folder.library_id, target.folder.path)
        : Promise.resolve([]),
    enabled: target.kind === "folder",
  });

  const membershipQuery = target.kind === "item" ? itemGroupsQuery : folderGroupsQuery;

  useEffect(() => {
    if (!initialized && membershipQuery.isSuccess) {
      const next = new Set(membershipQuery.data ?? []);
      setInitialIds(next);
      setSelectedIds(new Set(next));
      setInitialized(true);
    }
  }, [initialized, membershipQuery.isSuccess, membershipQuery.data]);

  const invalidateGroupQueries = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: ["groups"] }),
      qc.invalidateQueries({ queryKey: ["group-memberships"] }),
      qc.invalidateQueries({ queryKey: ["group-items"] }),
      qc.invalidateQueries({ queryKey: ["browse"] }),
      qc.invalidateQueries({ queryKey: ["continue-watching"] }),
      target.kind === "item"
        ? qc.invalidateQueries({ queryKey: ["item-groups", target.item.id] })
        : qc.invalidateQueries({
            queryKey: ["folder-groups", target.folder.library_id, target.folder.path],
          }),
    ]);
  };

  const toggleGroup = (groupId: string) => {
    setError(null);
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(groupId)) next.delete(groupId);
      else next.add(groupId);
      return next;
    });
  };

  const createGroupInline = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newName.trim();
    if (!trimmed) return;
    setError(null);
    setCreating(true);
    try {
      const created = await api.createGroup(trimmed);
      setNewName("");
      setSelectedIds((prev) => {
        const next = new Set(prev);
        next.add(created.id);
        return next;
      });
      await qc.invalidateQueries({ queryKey: ["groups"] });
    } catch (err) {
      setError(err instanceof ApiError ? err.message : t("dialog.createGroupFailed"));
    } finally {
      setCreating(false);
    }
  };

  const toAdd = Array.from(selectedIds).filter((id) => !initialIds.has(id));
  const toRemove = Array.from(initialIds).filter((id) => !selectedIds.has(id));
  const hasChanges = toAdd.length > 0 || toRemove.length > 0;

  const confirmChanges = async () => {
    if (!hasChanges) {
      onClose();
      return;
    }
    setError(null);
    setSaving(true);
    try {
      const ops: Promise<unknown>[] = [];
      if (target.kind === "item") {
        for (const gid of toAdd) {
          ops.push(api.addItemsToGroup(gid, [target.item.id]));
        }
        for (const gid of toRemove) {
          ops.push(api.removeItemFromGroup(gid, target.item.id));
        }
      } else {
        for (const gid of toAdd) {
          ops.push(api.addFolderToGroup(gid, target.folder.library_id, target.folder.path));
        }
        for (const gid of toRemove) {
          ops.push(api.removeFolderFromGroup(gid, target.folder.library_id, target.folder.path));
        }
      }
      await Promise.all(ops);
      await invalidateGroupQueries();
      onToast?.(t("toast.groupsUpdated"));
      onClose();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : t("dialog.updateGroupsFailed"));
    } finally {
      setSaving(false);
    }
  };

  const groups = groupsQuery.data ?? [];
  const subtitle =
    target.kind === "item"
      ? target.item.display_title
      : target.folder.item_count !== undefined
        ? `${target.folder.display_name} (${target.folder.item_count})`
        : target.folder.display_name;

  return (
    <ModalFrame
      title={t("dialog.group")}
      subtitle={subtitle}
      onClose={onClose}
      footer={
        <div className="flex items-center justify-end gap-2">
          <button
            type="button"
            disabled={saving}
            onClick={onClose}
            className="rounded-lg border border-zinc-800 px-3.5 py-1.5 text-xs font-medium text-zinc-300 hover:bg-zinc-900 hover:text-white disabled:opacity-40"
          >
            {t("common.cancel")}
          </button>
          <button
            type="button"
            disabled={saving || !initialized}
            onClick={() => void confirmChanges()}
            className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-400 disabled:opacity-40"
          >
            <Check className="h-3.5 w-3.5" />
            {saving ? "..." : t("common.confirm")}
          </button>
        </div>
      }
    >
      <div className="space-y-4">
        <form onSubmit={(e) => void createGroupInline(e)} className="flex items-center gap-2">
          <input
            type="text"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder={t("dialog.newGroupPlaceholder")}
            maxLength={100}
            className="min-w-0 flex-1 rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-2 text-xs text-white placeholder-zinc-500 outline-none focus:border-indigo-500"
          />
          <button
            type="submit"
            disabled={!newName.trim() || creating || saving}
            className="inline-flex h-8.5 shrink-0 items-center gap-1.5 rounded-lg bg-zinc-800 px-3 text-xs font-medium text-zinc-100 transition hover:bg-zinc-700 disabled:opacity-40"
          >
            <Plus className="h-3.5 w-3.5" />
            {t("common.create")}
          </button>
        </form>

        {error && (
          <div className="rounded-lg border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-300">
            {error}
          </div>
        )}

        {groupsQuery.isLoading || !initialized ? (
          <div className="py-6 text-center text-xs text-zinc-500">{t("common.loading")}</div>
        ) : groups.length > 0 ? (
          <div className="space-y-1.5">
            {groups.map((g) => {
              const checked = selectedIds.has(g.id);
              return (
                <button
                  key={g.id}
                  type="button"
                  disabled={saving}
                  onClick={() => toggleGroup(g.id)}
                  className={`flex w-full items-center gap-3 rounded-xl border px-3 py-2.5 text-left transition ${
                    checked
                      ? "border-indigo-500/50 bg-indigo-500/10 text-white"
                      : "border-zinc-800/80 bg-zinc-900/50 text-zinc-200 hover:border-zinc-700 hover:bg-zinc-900"
                  } disabled:opacity-60`}
                >
                  <div
                    className={`flex h-5 w-5 shrink-0 items-center justify-center rounded-md border transition ${
                      checked
                        ? "border-indigo-500 bg-indigo-500 text-white"
                        : "border-zinc-700 bg-zinc-950 text-transparent"
                    }`}
                  >
                    <Check className="h-3 w-3" />
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-xs font-medium">{g.name}</div>
                    {g.description && (
                      <div className="truncate text-[11px] text-zinc-500">{g.description}</div>
                    )}
                  </div>
                  <span className="shrink-0 text-[11px] tabular-nums text-zinc-500">
                    {g.item_count}
                  </span>
                </button>
              );
            })}
          </div>
        ) : null}
      </div>
    </ModalFrame>
  );
}

// ---------------- Create / Edit Group Modal ----------------

export function GroupFormModal({
  group,
  onClose,
  onSaved,
  onDeleted,
}: {
  group: MediaGroup | null;
  onClose: () => void;
  onSaved?: (saved: MediaGroup) => void;
  onDeleted?: (groupId: string) => void;
}) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const [name, setName] = useState(group?.name ?? "");
  const [description, setDescription] = useState(group?.description ?? "");
  const [hideFromContinue, setHideFromContinue] = useState(
    Boolean(group?.hide_from_continue_watching)
  );
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const mut = useMutation({
    mutationFn: () =>
      group
        ? api.updateGroup(group.id, name, description || null, hideFromContinue)
        : api.createGroup(name, description || null, hideFromContinue),
    onSuccess: async (saved) => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["groups"] }),
        qc.invalidateQueries({ queryKey: ["group-items"] }),
        qc.invalidateQueries({ queryKey: ["continue-watching"] }),
      ]);
      onSaved?.(saved);
      onClose();
    },
    onError: (e) => {
      setError(e instanceof ApiError ? e.message : t("dialog.saveGroupFailed"));
    },
  });

  const deleteMut = useMutation({
    mutationFn: () => {
      if (!group) return Promise.resolve();
      return api.deleteGroup(group.id);
    },
    onSuccess: async () => {
      const deletedId = group?.id;
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["groups"] }),
        qc.invalidateQueries({ queryKey: ["group-memberships"] }),
        qc.invalidateQueries({ queryKey: ["group-items"] }),
        qc.invalidateQueries({ queryKey: ["browse"] }),
        qc.invalidateQueries({ queryKey: ["continue-watching"] }),
      ]);
      if (deletedId) onDeleted?.(deletedId);
      onClose();
    },
    onError: (e) => {
      setError(e instanceof ApiError ? e.message : t("dialog.deleteGroupFailed"));
    },
  });

  return (
    <ModalFrame
      title={group ? t("dialog.groupSettings") : t("dialog.newGroup")}
      onClose={onClose}
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!name.trim()) return;
          mut.mutate();
        }}
        className="space-y-4"
      >
        <div className="space-y-1.5">
          <label className="block text-xs font-medium text-zinc-300">{t("dialog.name")}</label>
          <input
            type="text"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={t("dialog.name")}
            maxLength={100}
            autoFocus
            className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-white placeholder-zinc-500 outline-none focus:border-indigo-500"
          />
        </div>

        <div className="space-y-1.5">
          <label className="block text-xs font-medium text-zinc-300">
            {t("dialog.description")}
          </label>
          <input
            type="text"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            placeholder={t("common.optional")}
            maxLength={200}
            className="w-full rounded-lg border border-zinc-700 bg-zinc-950 px-3 py-2 text-sm text-white placeholder-zinc-500 outline-none focus:border-indigo-500"
          />
        </div>

        <button
          type="button"
          role="switch"
          aria-checked={hideFromContinue}
          onClick={() => setHideFromContinue((v) => !v)}
          className="flex w-full items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-zinc-950/70 px-3.5 py-2.5 text-left transition hover:border-zinc-700"
        >
          <div className="min-w-0">
            <div className="text-xs font-medium text-zinc-200">
              {t("dialog.hideFromContinue")}
            </div>
            <div className="mt-0.5 text-[11px] text-zinc-400">
              {t("dialog.hideFromContinueDesc")}
            </div>
          </div>
          <span
            className={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full transition ${
              hideFromContinue ? "bg-indigo-500" : "bg-zinc-700"
            }`}
          >
            <span
              className={`inline-block h-3.5 w-3.5 rounded-full bg-white shadow transition-transform ${
                hideFromContinue ? "translate-x-[18px]" : "translate-x-[3px]"
              }`}
            />
          </span>
        </button>

        {error && (
          <div className="rounded-lg border border-red-500/30 bg-red-500/10 px-3 py-2 text-xs text-red-300">
            {error}
          </div>
        )}

        <div className="flex items-center justify-between gap-2 pt-1">
          <div>
            {group &&
              (confirmDelete ? (
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    disabled={deleteMut.isPending}
                    onClick={() => deleteMut.mutate()}
                    className="rounded-lg bg-red-500/90 px-2.5 py-1.5 text-xs font-medium text-white hover:bg-red-500 disabled:opacity-40"
                  >
                    {t("dialog.confirmDelete")}
                  </button>
                  <button
                    type="button"
                    onClick={() => setConfirmDelete(false)}
                    className="rounded-lg border border-zinc-700 px-2 py-1.5 text-xs text-zinc-400 hover:text-white"
                  >
                    {t("common.cancel")}
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  onClick={() => setConfirmDelete(true)}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-400 transition hover:border-red-500/40 hover:bg-red-500/10 hover:text-red-300"
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  {t("common.delete")}
                </button>
              ))}
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-zinc-700 px-3.5 py-1.5 text-xs font-medium text-zinc-300 hover:bg-zinc-800 hover:text-white"
            >
              {t("common.cancel")}
            </button>
            <button
              type="submit"
              disabled={!name.trim() || mut.isPending}
              className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-400 disabled:opacity-40"
            >
              <FolderPlus className="h-3.5 w-3.5" />
              {group ? t("common.save") : t("common.create")}
            </button>
          </div>
        </div>
      </form>
    </ModalFrame>
  );
}

// ---------------- Media Info Modal ----------------

export function MediaInfoModal({
  item,
  onClose,
  onToast,
}: {
  item: MediaItemSummary;
  onClose: () => void;
  onToast?: (msg: string) => void;
}) {
  const { t } = useI18n();
  const detailQuery = useQuery({
    queryKey: ["item", item.id],
    queryFn: () => api.getItem(item.id),
  });

  const detail = detailQuery.data;
  const summary = detail?.summary ?? item;
  const res = resolutionLabel(summary.width, summary.height);
  const videoStreams = (detail?.streams ?? []).filter((s) => s.codec_type === "video");
  const audioStreams = (detail?.streams ?? []).filter((s) => s.codec_type === "audio");
  const subtitles = detail?.subtitles ?? [];

  const copyPath = async () => {
    try {
      await navigator.clipboard.writeText(summary.rel_path || summary.file_name);
      onToast?.(t("toast.filePathCopied"));
    } catch {
      // ignore
    }
  };

  return (
    <ModalFrame
      title={summary.display_title}
      subtitle={summary.original_title}
      maxWidth="max-w-lg"
      onClose={onClose}
    >
      <div className="space-y-4 text-xs">
        {/* Quick actions */}
        <div className="flex flex-wrap items-center gap-2">
          <Link
            to="/watch/$itemId"
            params={{ itemId: summary.id }}
            onClick={onClose}
            className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3 py-1.5 text-xs font-medium text-white hover:bg-indigo-400"
          >
            <Play className="h-3.5 w-3.5 fill-current" />
            {t("dialog.watch")}
          </Link>
          <a
            href={`/api/v1/stream/${encodeURIComponent(summary.id)}/direct?download=1`}
            download={summary.file_name}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-1.5 text-xs font-medium text-zinc-200 hover:border-zinc-700 hover:text-white"
          >
            <Download className="h-3.5 w-3.5" />
            {t("menu.download")}
          </a>
          <button
            type="button"
            onClick={() => void copyPath()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-zinc-800 bg-zinc-900 px-3 py-1.5 text-xs font-medium text-zinc-300 hover:border-zinc-700 hover:text-white"
          >
            <Copy className="h-3.5 w-3.5" />
            {t("dialog.copyPath")}
          </button>
        </div>

        {/* File & Basic Metadata */}
        <div className="rounded-xl border border-zinc-800/80 bg-zinc-900/40 p-3.5 space-y-2">
          <div className="grid grid-cols-2 gap-x-4 gap-y-2 sm:grid-cols-3">
            <InfoCell label={t("dialog.resolution")} value={summary.width && summary.height ? `${summary.width}×${summary.height}${res ? ` (${res})` : ""}` : "—"} />
            <InfoCell label={t("dialog.duration")} value={formatDuration(summary.duration_ms)} />
            <InfoCell label={t("dialog.fileSize")} value={formatBytes(summary.file_size)} />
            <InfoCell label={t("dialog.video")} value={summary.video_codec?.toUpperCase() ?? "—"} />
            <InfoCell label={t("dialog.audio")} value={summary.audio_codec?.toUpperCase() ?? "—"} />
            <InfoCell label={t("dialog.hdr")} value={summary.hdr_format ?? "SDR"} />
            <InfoCell label={t("dialog.container")} value={summary.container?.toUpperCase() ?? "—"} />
            <InfoCell
              label={t("dialog.bitrate")}
              value={detail?.bitrate ? `${(detail.bitrate / 1_000_000).toFixed(1)} Mbps` : "—"}
            />
            <InfoCell label={t("dialog.library")} value={summary.library_name ?? "—"} />
          </div>

          <div className="border-t border-zinc-800/80 pt-2">
            <div className="text-[10px] font-medium uppercase tracking-wider text-zinc-500">
              {t("dialog.path")}
            </div>
            <div className="mt-0.5 break-all font-mono text-[11px] text-zinc-300">
              {summary.rel_path || summary.file_name}
            </div>
          </div>
        </div>

        {detailQuery.isLoading && (
          <div className="py-3 text-center text-zinc-500">{t("common.loading")}</div>
        )}

        {detail?.overview && (
          <div className="space-y-1">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
              {t("dialog.overview")}
            </div>
            <p className="leading-relaxed text-zinc-300">{detail.overview}</p>
          </div>
        )}

        {videoStreams.length > 0 && (
          <div className="space-y-1.5">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
              {t("dialog.videoStreams", { count: videoStreams.length })}
            </div>
            <div className="space-y-1">
              {videoStreams.map((s) => (
                <div
                  key={s.index}
                  className="flex flex-wrap items-center gap-x-2 gap-y-0.5 rounded-lg border border-zinc-800/70 bg-zinc-900/40 px-2.5 py-1.5 text-[11px] text-zinc-300"
                >
                  <Film className="h-3 w-3 text-indigo-400" />
                  <span className="font-medium text-white">{s.codec_name.toUpperCase()}</span>
                  {s.profile && <span className="text-zinc-400">{s.profile}</span>}
                  {s.width && s.height && (
                    <span className="tabular-nums text-zinc-400">
                      {s.width}×{s.height}
                    </span>
                  )}
                  {s.pix_fmt && <span className="font-mono text-zinc-500">{s.pix_fmt}</span>}
                </div>
              ))}
            </div>
          </div>
        )}

        {audioStreams.length > 0 && (
          <div className="space-y-1.5">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
              {t("dialog.audioTracks", { count: audioStreams.length })}
            </div>
            <div className="space-y-1">
              {audioStreams.map((s) => (
                <div
                  key={s.index}
                  className="flex flex-wrap items-center gap-x-2 gap-y-0.5 rounded-lg border border-zinc-800/70 bg-zinc-900/40 px-2.5 py-1.5 text-[11px] text-zinc-300"
                >
                  <span className="font-medium text-white">
                    {s.language ? s.language.toUpperCase() : `#${s.index}`}
                  </span>
                  <span>{s.codec_name.toUpperCase()}</span>
                  {s.channel_layout && <span className="text-zinc-400">{s.channel_layout}</span>}
                  {s.title && <span className="truncate text-zinc-400">· {s.title}</span>}
                  {s.is_default && (
                    <span className="rounded bg-indigo-500/20 px-1 text-[10px] text-indigo-300">
                      {t("common.default")}
                    </span>
                  )}
                </div>
              ))}
            </div>
          </div>
        )}

        {subtitles.length > 0 && (
          <div className="space-y-1.5">
            <div className="text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
              {t("dialog.subtitlesCount", { count: subtitles.length })}
            </div>
            <div className="space-y-1">
              {subtitles.map((sub) => (
                <div
                  key={sub.id}
                  className="flex flex-wrap items-center gap-x-2 gap-y-0.5 rounded-lg border border-zinc-800/70 bg-zinc-900/40 px-2.5 py-1.5 text-[11px] text-zinc-300"
                >
                  <span className="font-medium text-white">
                    {sub.language ? sub.language.toUpperCase() : "UND"}
                  </span>
                  <span className="uppercase text-zinc-400">{sub.codec}</span>
                  <span className="rounded bg-zinc-800 px-1 text-[10px] text-zinc-400">
                    {sub.source}
                  </span>
                  {sub.title && <span className="truncate text-zinc-400">· {sub.title}</span>}
                </div>
              ))}
            </div>
          </div>
        )}
      </div>
    </ModalFrame>
  );
}

function InfoCell({ label, value }: { label: string; value: string }) {
  return (
    <div>
      <div className="text-[10px] font-medium uppercase tracking-wider text-zinc-500">{label}</div>
      <div className="mt-0.5 truncate text-xs font-medium text-zinc-200">{value}</div>
    </div>
  );
}

// ---------------- Admin Rename Item / Folder Modal ----------------

export function ItemRenameModal({
  item,
  onClose,
  onToast,
}: {
  item: MediaItemSummary;
  onClose: () => void;
  onToast?: (msg: string) => void;
}) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const [title, setTitle] = useState(item.custom_title ?? item.display_title);
  const [origTitle, setOrigTitle] = useState(item.custom_original_title ?? item.original_title ?? "");
  const [note, setNote] = useState(item.version_note ?? "");

  const mut = useMutation({
    mutationFn: (payload: {
      custom_title: string | null;
      custom_original_title: string | null;
      version_note: string | null;
    }) => api.updateItemNaming(item.id, payload),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["browse"] }),
        qc.invalidateQueries({ queryKey: ["group-items"] }),
        qc.invalidateQueries({ queryKey: ["continue-watching"] }),
        qc.invalidateQueries({ queryKey: ["item", item.id] }),
      ]);
      onToast?.(t("toast.titleUpdated"));
      onClose();
    },
  });

  return (
    <ModalFrame
      title={t("dialog.renameTitle")}
      subtitle={item.file_name}
      maxWidth="max-w-lg"
      onClose={onClose}
    >
      <div className="space-y-3">
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-[1fr_auto_1fr]">
          <input
            type="text"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={t("dialog.title")}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
          />
          <button
            type="button"
            onClick={() => {
              const a = title;
              setTitle(origTitle);
              setOrigTitle(a);
            }}
            className="flex h-9 items-center justify-center rounded-lg border border-zinc-800 px-2.5 text-zinc-400 hover:text-white"
            title={t("dialog.swapTitles")}
          >
            <ArrowLeftRight className="h-3.5 w-3.5" />
          </button>
          <input
            type="text"
            value={origTitle}
            onChange={(e) => setOrigTitle(e.target.value)}
            placeholder={t("dialog.originalTitle")}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
          />
        </div>
        <input
          type="text"
          value={note}
          onChange={(e) => setNote(e.target.value)}
          placeholder={t("dialog.versionNote")}
          className="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
        />
        <div className="flex items-center justify-between gap-2 pt-1">
          <button
            type="button"
            disabled={mut.isPending}
            onClick={() =>
              mut.mutate({
                custom_title: null,
                custom_original_title: null,
                version_note: null,
              })
            }
            className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-400 hover:text-white"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            {t("common.reset")}
          </button>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-zinc-800 px-3 py-1.5 text-xs text-zinc-300 hover:text-white"
            >
              {t("common.cancel")}
            </button>
            <button
              type="button"
              disabled={mut.isPending}
              onClick={() =>
                mut.mutate({
                  custom_title: title.trim() || null,
                  custom_original_title: origTitle.trim() || null,
                  version_note: note.trim() || null,
                })
              }
              className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-400"
            >
              <Check className="h-3.5 w-3.5" />
              {t("common.save")}
            </button>
          </div>
        </div>
      </div>
    </ModalFrame>
  );
}

export function FolderRenameModal({
  folder,
  onClose,
  onToast,
}: {
  folder: FolderEntry;
  onClose: () => void;
  onToast?: (msg: string) => void;
}) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const [title, setTitle] = useState(folder.custom_title ?? folder.display_name);
  const [origTitle, setOrigTitle] = useState(
    folder.custom_original_title ?? folder.original_name ?? ""
  );
  const [note, setNote] = useState(folder.version_note ?? "");

  const mut = useMutation({
    mutationFn: (payload: {
      custom_title: string | null;
      custom_original_title: string | null;
      version_note: string | null;
    }) =>
      api.updateFolderNaming({
        library_id: folder.library_id,
        folder_path: folder.path,
        ...payload,
      }),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["browse"] }),
        qc.invalidateQueries({ queryKey: ["folder-tree"] }),
      ]);
      onToast?.(t("toast.folderTitleUpdated"));
      onClose();
    },
  });

  return (
    <ModalFrame
      title={t("dialog.renameFolder")}
      subtitle={folder.path || folder.name}
      maxWidth="max-w-lg"
      onClose={onClose}
    >
      <div className="space-y-3">
        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-[1fr_auto_1fr]">
          <input
            type="text"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
            placeholder={t("dialog.title")}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
          />
          <button
            type="button"
            onClick={() => {
              const a = title;
              setTitle(origTitle);
              setOrigTitle(a);
            }}
            className="flex h-9 items-center justify-center rounded-lg border border-zinc-800 px-2.5 text-zinc-400 hover:text-white"
            title={t("dialog.swapTitles")}
          >
            <ArrowLeftRight className="h-3.5 w-3.5" />
          </button>
          <input
            type="text"
            value={origTitle}
            onChange={(e) => setOrigTitle(e.target.value)}
            placeholder={t("dialog.originalTitle")}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
          />
        </div>
        <input
          type="text"
          value={note}
          onChange={(e) => setNote(e.target.value)}
          placeholder={t("dialog.versionNote")}
          className="w-full rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-sm text-white outline-none focus:border-indigo-500"
        />
        <div className="flex items-center justify-between gap-2 pt-1">
          <button
            type="button"
            disabled={mut.isPending}
            onClick={() =>
              mut.mutate({
                custom_title: null,
                custom_original_title: null,
                version_note: null,
              })
            }
            className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-400 hover:text-white"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            {t("common.reset")}
          </button>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border border-zinc-800 px-3 py-1.5 text-xs text-zinc-300 hover:text-white"
            >
              {t("common.cancel")}
            </button>
            <button
              type="button"
              disabled={mut.isPending}
              onClick={() =>
                mut.mutate({
                  custom_title: title.trim() || null,
                  custom_original_title: origTitle.trim() || null,
                  version_note: note.trim() || null,
                })
              }
              className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-400"
            >
              <Check className="h-3.5 w-3.5" />
              {t("common.save")}
            </button>
          </div>
        </div>
      </div>
    </ModalFrame>
  );
}

// ---------------- Admin Identify Metadata Modal ----------------

export function ItemIdentifyModal({
  item,
  onClose,
  onToast,
}: {
  item: MediaItemSummary;
  onClose: () => void;
  onToast?: (msg: string) => void;
}) {
  const { t } = useI18n();
  const qc = useQueryClient();
  const [searchQ, setSearchQ] = useState(item.display_title);
  const [provider, setProvider] = useState<"tmdb" | "bangumi">("tmdb");
  const [results, setResults] = useState<MetadataCandidate[]>([]);
  const [searched, setSearched] = useState(false);
  const [searching, setSearching] = useState(false);

  const matchMut = useMutation({
    mutationFn: (cand: MetadataCandidate) => api.matchItemMetadata(item.id, cand),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["browse"] }),
        qc.invalidateQueries({ queryKey: ["group-items"] }),
        qc.invalidateQueries({ queryKey: ["continue-watching"] }),
        qc.invalidateQueries({ queryKey: ["item", item.id] }),
      ]);
      onToast?.(t("toast.metadataMatched"));
      onClose();
    },
  });

  const unmatchMut = useMutation({
    mutationFn: () => api.unmatchItemMetadata(item.id),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["browse"] }),
        qc.invalidateQueries({ queryKey: ["group-items"] }),
        qc.invalidateQueries({ queryKey: ["continue-watching"] }),
        qc.invalidateQueries({ queryKey: ["item", item.id] }),
      ]);
      onToast?.(t("toast.metadataCleared"));
      onClose();
    },
  });

  const runSearch = async () => {
    if (!searchQ.trim()) return;
    setSearching(true);
    try {
      const list = await api.searchMetadata(searchQ.trim(), provider, item.year);
      setResults(list);
      setSearched(true);
    } finally {
      setSearching(false);
    }
  };

  return (
    <ModalFrame
      title={t("dialog.identifyTitle")}
      subtitle={item.file_name}
      maxWidth="max-w-xl"
      onClose={onClose}
    >
      <div className="space-y-4">
        <div className="flex flex-wrap items-center gap-2">
          <input
            type="text"
            value={searchQ}
            onChange={(e) => setSearchQ(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void runSearch();
            }}
            placeholder={t("dialog.titlePlaceholder")}
            className="min-w-0 flex-1 rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-sm text-white outline-none focus:border-indigo-500"
          />
          <select
            value={provider}
            onChange={(e) => setProvider(e.target.value as "tmdb" | "bangumi")}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-2.5 py-1.5 text-sm text-white"
          >
            <option value="tmdb">TMDB</option>
            <option value="bangumi">Bangumi</option>
          </select>
          <button
            type="button"
            onClick={() => void runSearch()}
            disabled={searching}
            className="inline-flex items-center gap-1.5 rounded-lg bg-indigo-500 px-3.5 py-1.5 text-xs font-medium text-white hover:bg-indigo-400"
          >
            <Search className="h-3.5 w-3.5" />
            {searching ? "..." : t("common.search")}
          </button>
          {item.meta_status === "matched" && (
            <button
              type="button"
              onClick={() => unmatchMut.mutate()}
              disabled={unmatchMut.isPending}
              className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-400 hover:text-white"
              title={t("dialog.unmatch")}
            >
              <RotateCcw className="h-3.5 w-3.5" />
              {t("dialog.unmatch")}
            </button>
          )}
        </div>

        {results.length === 0 ? (
          searched ? (
            <div className="py-6 text-center text-xs text-zinc-500">{t("dialog.noResults")}</div>
          ) : null
        ) : (
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            {results.map((c) => (
              <div
                key={`${c.provider}-${c.external_id}`}
                className="flex items-center gap-3 rounded-xl border border-zinc-800 bg-zinc-900/60 p-2.5"
              >
                {c.poster_url && (
                  <img
                    src={c.poster_url}
                    alt={c.title}
                    className="h-14 w-10 shrink-0 rounded object-cover"
                  />
                )}
                <div className="min-w-0 flex-1">
                  <div className="truncate text-xs font-medium text-white">
                    {c.title} {c.year ? `(${c.year})` : ""}
                  </div>
                  {c.original_title && c.original_title !== c.title && (
                    <div className="truncate text-[11px] text-zinc-400">{c.original_title}</div>
                  )}
                  <div className="text-[10px] uppercase text-zinc-500">{c.provider}</div>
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
    </ModalFrame>
  );
}
