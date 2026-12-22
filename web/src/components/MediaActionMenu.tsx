import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  CheckCircle2,
  Circle,
  Download,
  FolderMinus,
  FolderOpen,
  FolderPlus,
  Info,
  Link2,
  MoreVertical,
  Pencil,
  Play,
  RotateCcw,
  Sparkles,
} from "lucide-react";
import { formatDuration } from "@/api/client";
import type { FolderEntry, MediaItemSummary } from "@/api/types";
import { useI18n } from "@/i18n";

export type MediaMenuAction =
  | { type: "play"; item: MediaItemSummary }
  | { type: "play_from_start"; item: MediaItemSummary }
  | { type: "add_to_group"; item: MediaItemSummary }
  | { type: "remove_from_group"; item: MediaItemSummary; groupId: string }
  | { type: "mark_watched"; item: MediaItemSummary }
  | { type: "mark_unwatched"; item: MediaItemSummary }
  | { type: "reset_progress"; item: MediaItemSummary }
  | { type: "open_folder"; item: MediaItemSummary }
  | { type: "info"; item: MediaItemSummary }
  | { type: "download"; item: MediaItemSummary }
  | { type: "copy_link"; item: MediaItemSummary }
  | { type: "rename"; item: MediaItemSummary }
  | { type: "identify"; item: MediaItemSummary };

export type FolderMenuAction =
  | { type: "open"; folder: FolderEntry }
  | { type: "add_to_group"; folder: FolderEntry }
  | { type: "remove_from_group"; folder: FolderEntry; groupId: string }
  | { type: "rename"; folder: FolderEntry };

interface PopoverPos {
  top: number;
  left: number;
}

function usePortalMenu(open: boolean, onClose: () => void, menuWidth = 224) {
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const [pos, setPos] = useState<PopoverPos>({ top: -9999, left: -9999 });

  useLayoutEffect(() => {
    if (!open || !triggerRef.current) return;
    const updatePosition = () => {
      const trigger = triggerRef.current;
      if (!trigger) return;
      const rect = trigger.getBoundingClientRect();
      const menuHeight = menuRef.current?.offsetHeight ?? 320;
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const margin = 8;

      let left = rect.right - menuWidth;
      if (left < margin) left = Math.min(rect.left, vw - menuWidth - margin);
      if (left + menuWidth > vw - margin) left = vw - menuWidth - margin;
      if (left < margin) left = margin;

      let top = rect.bottom + 6;
      if (top + menuHeight > vh - margin && rect.top - menuHeight - 6 >= margin) {
        top = rect.top - menuHeight - 6;
      } else if (top + menuHeight > vh - margin) {
        top = Math.max(margin, vh - menuHeight - margin);
      }

      setPos((prev) => (prev.top === top && prev.left === left ? prev : { top, left }));
    };

    const handleScroll = () => onCloseRef.current();

    updatePosition();
    const raf = requestAnimationFrame(updatePosition);
    window.addEventListener("resize", updatePosition);
    window.addEventListener("scroll", handleScroll, true);
    return () => {
      cancelAnimationFrame(raf);
      window.removeEventListener("resize", updatePosition);
      window.removeEventListener("scroll", handleScroll, true);
    };
  }, [open, menuWidth]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") onCloseRef.current();
    };
    const onPointerDown = (e: PointerEvent) => {
      const target = e.target as Node | null;
      if (
        target &&
        !menuRef.current?.contains(target) &&
        !triggerRef.current?.contains(target)
      ) {
        onCloseRef.current();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("pointerdown", onPointerDown, true);
    };
  }, [open]);

  return { triggerRef, menuRef, pos };
}

function MenuItem({
  icon,
  label,
  badge,
  danger = false,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  badge?: string | number | null;
  danger?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        onClick();
      }}
      className={`flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-xs font-medium transition ${
        danger
          ? "text-red-300 hover:bg-red-500/15 hover:text-red-200"
          : "text-zinc-200 hover:bg-zinc-800/90 hover:text-white"
      }`}
    >
      <span className={danger ? "text-red-400" : "text-zinc-400"}>{icon}</span>
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {badge !== undefined && badge !== null && badge !== "" && (
        <span className="shrink-0 rounded-md bg-indigo-500/20 px-1.5 py-0.5 text-[10px] font-semibold tabular-nums text-indigo-300">
          {badge}
        </span>
      )}
    </button>
  );
}

function MenuDivider() {
  return <div className="my-1 border-t border-zinc-800/80" />;
}

export function MediaCardMenu({
  item,
  isAdmin = false,
  groupCount = 0,
  activeGroup = null,
  showOpenFolder = true,
  variant = "title",
  onAction,
}: {
  item: MediaItemSummary;
  isAdmin?: boolean;
  groupCount?: number;
  activeGroup?: { id: string; name: string } | null;
  showOpenFolder?: boolean;
  variant?: "title" | "inline";
  onAction: (action: MediaMenuAction) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  const { triggerRef, menuRef, pos } = usePortalMenu(open, close, 228);

  const isCompleted = Boolean(item.progress?.completed);
  const hasPartialProgress = Boolean(
    item.progress && !item.progress.completed && item.progress.position_ms > 5000
  );

  const trigger = (action: MediaMenuAction) => {
    setOpen(false);
    onAction(action);
  };

  const buttonClass =
    variant === "title"
      ? `flex h-6 w-6 items-center justify-center rounded-md transition ${
          open
            ? "bg-zinc-800 text-white"
            : "text-zinc-500 hover:bg-zinc-800/90 hover:text-zinc-100 group-hover:text-zinc-300"
        }`
      : `flex h-8 w-8 items-center justify-center rounded-lg text-zinc-400 transition hover:bg-zinc-800 hover:text-white ${
          open ? "bg-zinc-800 text-white" : ""
        }`;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-label={t("menu.moreActions")}
        aria-haspopup="menu"
        aria-expanded={open}
        title={t("menu.moreActions")}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          setOpen((v) => !v);
        }}
        className={buttonClass}
      >
        <MoreVertical className="h-4 w-4" />
      </button>

      {open &&
        createPortal(
          <div
            ref={menuRef}
            role="menu"
            style={{ top: pos.top, left: pos.left, width: 228 }}
            onClick={(e) => e.stopPropagation()}
            className="fixed z-50 rounded-xl border border-zinc-700/85 bg-zinc-900/98 p-1.5 shadow-2xl shadow-black/80 ring-1 ring-white/10 backdrop-blur-xl"
          >
            <MenuItem
              icon={<Play className="h-3.5 w-3.5" />}
              label={
                hasPartialProgress
                  ? t("menu.resume", { time: formatDuration(item.progress?.position_ms) })
                  : t("menu.play")
              }
              onClick={() => trigger({ type: "play", item })}
            />
            {hasPartialProgress && (
              <MenuItem
                icon={<RotateCcw className="h-3.5 w-3.5" />}
                label={t("menu.playFromStart")}
                onClick={() => trigger({ type: "play_from_start", item })}
              />
            )}

            <MenuDivider />

            <MenuItem
              icon={<FolderPlus className="h-3.5 w-3.5" />}
              label={t("menu.addToGroup")}
              badge={groupCount > 0 ? groupCount : null}
              onClick={() => trigger({ type: "add_to_group", item })}
            />
            {activeGroup && (
              <MenuItem
                icon={<FolderMinus className="h-3.5 w-3.5" />}
                label={t("menu.removeFromGroup", { name: activeGroup.name })}
                danger
                onClick={() =>
                  trigger({ type: "remove_from_group", item, groupId: activeGroup.id })
                }
              />
            )}

            <MenuDivider />

            {isCompleted ? (
              <MenuItem
                icon={<Circle className="h-3.5 w-3.5" />}
                label={t("menu.markUnwatched")}
                onClick={() => trigger({ type: "mark_unwatched", item })}
              />
            ) : (
              <MenuItem
                icon={<CheckCircle2 className="h-3.5 w-3.5" />}
                label={t("menu.markWatched")}
                onClick={() => trigger({ type: "mark_watched", item })}
              />
            )}
            {hasPartialProgress && (
              <MenuItem
                icon={<RotateCcw className="h-3.5 w-3.5" />}
                label={t("menu.resetProgress")}
                onClick={() => trigger({ type: "reset_progress", item })}
              />
            )}
            {showOpenFolder && (
              <MenuItem
                icon={<FolderOpen className="h-3.5 w-3.5" />}
                label={t("menu.openFolder")}
                onClick={() => trigger({ type: "open_folder", item })}
              />
            )}

            <MenuDivider />

            <MenuItem
              icon={<Info className="h-3.5 w-3.5" />}
              label={t("menu.mediaInfo")}
              onClick={() => trigger({ type: "info", item })}
            />
            <MenuItem
              icon={<Download className="h-3.5 w-3.5" />}
              label={t("menu.download")}
              onClick={() => trigger({ type: "download", item })}
            />
            <MenuItem
              icon={<Link2 className="h-3.5 w-3.5" />}
              label={t("menu.copyLink")}
              onClick={() => trigger({ type: "copy_link", item })}
            />

            {isAdmin && (
              <>
                <MenuDivider />
                <MenuItem
                  icon={<Pencil className="h-3.5 w-3.5" />}
                  label={t("menu.rename")}
                  onClick={() => trigger({ type: "rename", item })}
                />
                <MenuItem
                  icon={<Sparkles className="h-3.5 w-3.5" />}
                  label={t("menu.identify")}
                  onClick={() => trigger({ type: "identify", item })}
                />
              </>
            )}
          </div>,
          document.body
        )}
    </>
  );
}

export function FolderCardMenu({
  folder,
  isAdmin = false,
  groupCount = 0,
  activeGroup = null,
  variant = "title",
  onAction,
}: {
  folder: FolderEntry;
  isAdmin?: boolean;
  groupCount?: number;
  activeGroup?: { id: string; name: string } | null;
  variant?: "title" | "inline";
  onAction: (action: FolderMenuAction) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  const { triggerRef, menuRef, pos } = usePortalMenu(open, close, 224);

  const trigger = (action: FolderMenuAction) => {
    setOpen(false);
    onAction(action);
  };

  const buttonClass =
    variant === "title"
      ? `flex h-6 w-6 items-center justify-center rounded-md transition ${
          open
            ? "bg-zinc-800 text-white"
            : "text-zinc-500 hover:bg-zinc-800/90 hover:text-zinc-100 group-hover:text-zinc-300"
        }`
      : `flex h-8 w-8 items-center justify-center rounded-lg text-zinc-400 transition hover:bg-zinc-800 hover:text-white ${
          open ? "bg-zinc-800 text-white" : ""
        }`;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-label={t("menu.folderActions")}
        aria-haspopup="menu"
        aria-expanded={open}
        title={t("menu.folderActions")}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          setOpen((v) => !v);
        }}
        className={buttonClass}
      >
        <MoreVertical className="h-4 w-4" />
      </button>

      {open &&
        createPortal(
          <div
            ref={menuRef}
            role="menu"
            style={{ top: pos.top, left: pos.left, width: 224 }}
            onClick={(e) => e.stopPropagation()}
            className="fixed z-50 rounded-xl border border-zinc-700/85 bg-zinc-900/98 p-1.5 shadow-2xl shadow-black/80 ring-1 ring-white/10 backdrop-blur-xl"
          >
            <MenuItem
              icon={<FolderOpen className="h-3.5 w-3.5" />}
              label={t("menu.openFolder")}
              onClick={() => trigger({ type: "open", folder })}
            />
            <MenuItem
              icon={<FolderPlus className="h-3.5 w-3.5" />}
              label={t("menu.addToGroup")}
              badge={groupCount > 0 ? groupCount : null}
              onClick={() => trigger({ type: "add_to_group", folder })}
            />
            {activeGroup && (
              <MenuItem
                icon={<FolderMinus className="h-3.5 w-3.5" />}
                label={t("menu.removeFromGroup", { name: activeGroup.name })}
                danger
                onClick={() =>
                  trigger({ type: "remove_from_group", folder, groupId: activeGroup.id })
                }
              />
            )}
            {isAdmin && (
              <>
                <MenuDivider />
                <MenuItem
                  icon={<Pencil className="h-3.5 w-3.5" />}
                  label={t("menu.renameFolder")}
                  onClick={() => trigger({ type: "rename", folder })}
                />
              </>
            )}
          </div>,
          document.body
        )}
    </>
  );
}
