import { create } from "zustand";

export type Locale = "en" | "zh";

const LOCALE_STORAGE_KEY = "prism:locale";

function loadInitialLocale(): Locale {
  if (typeof window === "undefined") return "en";
  try {
    const saved = localStorage.getItem(LOCALE_STORAGE_KEY);
    if (saved === "zh" || saved === "en") return saved;
  } catch {
    // ignore storage errors
  }
  return "en";
}

function syncDocumentLang(locale: Locale) {
  if (typeof document !== "undefined") {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
  }
}

const en = {
  // Common
  "common.loading": "Loading...",
  "common.cancel": "Cancel",
  "common.confirm": "Confirm",
  "common.save": "Save",
  "common.saved": "Saved",
  "common.reset": "Reset",
  "common.delete": "Delete",
  "common.create": "Create",
  "common.add": "Add",
  "common.search": "Search",
  "common.apply": "Apply",
  "common.close": "Close",
  "common.off": "Off",
  "common.on": "On",
  "common.none": "None",
  "common.all": "All",
  "common.new": "New",
  "common.go": "Go",
  "common.back": "Back",
  "common.default": "Default",
  "common.auto": "Auto",
  "common.optional": "Optional",

  // Header & Navigation
  "nav.taskQueue": "Task Queue",
  "nav.manage": "Manage",
  "nav.idle": "Idle",
  "nav.queued": "{count} queued",
  "nav.settings": "Settings",
  "nav.switchUser": "Switch user ({username})",
  "nav.signOut": "Sign out",
  "nav.language": "Language",

  // Auth
  "auth.setup": "Setup",
  "auth.username": "Username",
  "auth.password": "Password",
  "auth.signIn": "Sign In",
  "auth.failed": "Authentication failed",

  // Home
  "home.noLibraries": "No libraries.",
  "home.continueWatching": "Continue Watching",
  "home.folders": "Folders",
  "home.root": "Root",
  "home.folderTree": "Folder tree",
  "home.searchPlaceholder": "Search...",
  "home.collapseSearch": "Collapse",
  "home.backToTop": "Back to top",
  "home.mode.smart": "Smart",
  "home.mode.folders": "Folders",
  "home.mode.flat": "Flat",
  "home.mode.smartTip": "Smart: unwrap single-video folders",
  "home.mode.foldersTip": "Folders: strict directory hierarchy",
  "home.mode.flatTip": "Flat: show all videos recursively",
  "home.sortBy": "Sort by",
  "home.sort.recent": "Recent",
  "home.sort.name": "Name",
  "home.sort.size": "Size",
  "home.sort.duration": "Duration",
  "home.itemsPerPage": "Items per page",
  "home.perPage": "{n} / page",
  "home.listView": "List view",
  "home.gridView": "Grid view",
  "home.defaultView": "Default view",
  "home.uncategorized": "Uncategorized",
  "home.groupSettings": "{name} settings",
  "home.addFolderToGroup": "Add this folder to group",
  "home.editFolderTitle": "Edit folder title & version note",
  "home.noItems": "No items",
  "home.prevPage": "Previous page",
  "home.nextPage": "Next page",
  "home.jumpToPage": "Jump to page",
  "home.watched": "Watched",

  // Toasts
  "toast.removedFromGroup": "Removed from group",
  "toast.removeFromGroupFailed": "Failed to remove from group",
  "toast.markedWatched": "Marked as watched",
  "toast.updateWatchStatusFailed": "Failed to update watch status",
  "toast.markedUnwatched": "Marked as unwatched",
  "toast.progressReset": "Watch progress reset",
  "toast.progressResetFailed": "Failed to reset progress",
  "toast.linkCopied": "Link copied",
  "toast.copyFailed": "Copy failed",
  "toast.removedFolderFromGroup": "Removed folder from group",
  "toast.removeFolderFailed": "Failed to remove folder from group",
  "toast.groupUpdated": "Group updated",
  "toast.groupCreated": "Created \"{name}\"",
  "toast.groupDeleted": "Group deleted",
  "toast.groupsUpdated": "Groups updated",
  "toast.filePathCopied": "File path copied",
  "toast.titleUpdated": "Title updated",
  "toast.folderTitleUpdated": "Folder title updated",
  "toast.metadataMatched": "Metadata matched",
  "toast.metadataCleared": "Metadata cleared",

  // Menus
  "menu.moreActions": "More actions",
  "menu.folderActions": "Folder actions",
  "menu.play": "Play",
  "menu.resume": "Resume ({time})",
  "menu.playFromStart": "Play from start",
  "menu.addToGroup": "Add to group",
  "menu.removeFromGroup": "Remove from {name}",
  "menu.markWatched": "Mark as watched",
  "menu.markUnwatched": "Mark as unwatched",
  "menu.resetProgress": "Reset progress",
  "menu.openFolder": "Open folder",
  "menu.mediaInfo": "Media info",
  "menu.download": "Download",
  "menu.copyLink": "Copy link",
  "menu.rename": "Rename",
  "menu.renameFolder": "Rename folder",
  "menu.identify": "Identify",

  // Dialogs & Watch Page
  "dialog.group": "Group",
  "dialog.newGroupPlaceholder": "New group...",
  "dialog.groupSettings": "Group Settings",
  "dialog.newGroup": "New Group",
  "dialog.name": "Name",
  "dialog.description": "Description",
  "dialog.hideFromContinue": "Hide from Continue Watching",
  "dialog.hideFromContinueDesc":
    "Don't show videos in this group in the home page Continue Watching row. Playback progress is still saved.",
  "dialog.confirmDelete": "Confirm Delete",
  "dialog.watch": "Watch",
  "dialog.copyPath": "Copy path",
  "dialog.resolution": "Resolution",
  "dialog.duration": "Duration",
  "dialog.fileSize": "File Size",
  "dialog.video": "Video",
  "dialog.audio": "Audio",
  "dialog.hdr": "HDR",
  "dialog.container": "Container",
  "dialog.bitrate": "Bitrate",
  "dialog.library": "Library",
  "dialog.path": "Path",
  "dialog.overview": "Overview",
  "dialog.videoStreams": "Video Streams ({count})",
  "dialog.audioTracks": "Audio Tracks ({count})",
  "dialog.subtitlesCount": "Subtitles ({count})",
  "dialog.renameTitle": "Rename / Version Note",
  "dialog.renameFolder": "Rename Folder",
  "dialog.title": "Title",
  "dialog.originalTitle": "Original title",
  "dialog.versionNote": "Version note",
  "dialog.swapTitles": "Swap titles",
  "dialog.resetAutoName": "Reset to automatic name",
  "dialog.identifyTitle": "Identify Metadata",
  "dialog.titlePlaceholder": "Title...",
  "dialog.unmatch": "Unmatch",
  "dialog.clearMetadata": "Clear metadata",
  "dialog.noResults": "No results",
  "dialog.createGroupFailed": "Failed to create group",
  "dialog.updateGroupsFailed": "Failed to update groups",
  "dialog.saveGroupFailed": "Failed to save group",
  "dialog.deleteGroupFailed": "Failed to delete group",
  "watch.unavailable": "Media unavailable.",
  "watch.mediaDetails": "Media Info",
  "watch.streamsAndTracks": "Streams & Tracks",
  "watch.chaptersCount": "Chapters ({count})",
  "watch.copied": "Copied",
  "watch.nextEpisode": "Up Next",

  // Admin
  "admin.settings": "Settings",
  "admin.tab.libraries": "Libraries",
  "admin.tab.queue": "Queue",
  "admin.tab.users": "Users",
  "admin.tab.system": "System",
  "admin.kind.mixed": "Mixed",
  "admin.kind.movie": "Movies",
  "admin.kind.tv": "TV",
  "admin.kind.anime": "Anime",
  "admin.noLibraries": "No libraries",
  "admin.scan": "Scan",
  "admin.scrape": "Scrape",
  "admin.backgroundTasks": "Background Tasks",
  "admin.scanAll": "Scan All",
  "admin.scrapeAll": "Scrape All",
  "admin.queueIdle": "Queue idle",
  "admin.metadataReview": "Metadata Review ({count})",
  "admin.skip": "Skip",
  "admin.role.user": "User",
  "admin.role.admin": "Admin",
  "admin.addUser": "Add User",
  "admin.threads": "{count} threads",
  "admin.probe": "Probe",
  "admin.metadataLanguage": "Metadata Language",
  "admin.hardware": "Hardware",
  "admin.authBypassCidrs": "Auth Bypass CIDRs",
  "admin.addLibraryFailed": "Failed to add library",
  "admin.createUserFailed": "Failed to create user",

  // Player
  "player.original": "Original",
  "player.uncapped": "Uncapped",
  "player.quality": "Quality",
  "player.qualityCeilingHint": "Preferred cap: {limit} (source is lower, playing Original)",
  "player.switchToUnlimited": "Uncap",
  "player.subtitles": "Subtitles",
  "player.audio": "Audio",
  "player.chapters": "Chapters",
  "player.speed": "Speed",
  "player.mute": "Mute",
  "player.fullscreen": "Fullscreen",
  "player.exitFullscreen": "Exit fullscreen",
  "player.lockScreen": "Lock screen",
  "player.brightnessHud": "Brightness {pct}%",
  "player.volumeHud": "Volume {pct}%",
  "player.speedPlaying": "speed",
  "player.retryTranscode": "Retry Transcode",
  "player.audioTrackFallback": "Audio #{index}",
  "player.chapterFallback": "Chapter {index}",
  "player.tabTracks": "Tracks",
  "player.tabSyncStyle": "Sync & Style",
  "player.primarySub": "Primary Subtitle",
  "player.secondarySub": "Secondary Subtitle",
  "player.trackCount": "{count} tracks",
  "player.subOff": "Disable Subtitles",
  "player.secondarySubOff": "Disable Secondary Subtitle",
  "player.uploadingSub": "Uploading...",
  "player.uploadSub": "Upload Local Subtitle",
  "player.timeOffset": "Time Offset",
  "player.earlierHint": "0.1s earlier",
  "player.laterHint": "0.1s later",
  "player.offsetAria": "Subtitle time offset (seconds)",
  "player.secUnit": "s",
  "player.fontSize": "Font Size",
  "player.outline": "Black Outline",
  "player.bgBox": "Background",
  "player.bottomMargin": "Bottom Margin",
  "player.brightness": "Brightness",
  "player.loadingSubs": "Loading subtitles...",
  "player.subExternalBadge": "EXT",
  "player.subUploadedBadge": "UP",
  "player.subExternalFallback": "External Subtitle",
  "player.subUploadedFallback": "Uploaded Subtitle",
  "player.subEmbeddedFallback": "Embedded Subtitle",
  "player.stats.title": "Stats for Nerds",
  "player.stats.playMethod": "Play Method",
  "player.stats.video": "Video",
  "player.stats.audio": "Audio",
  "player.stats.hdrTonemap": "HDR Tonemap",
  "player.stats.resolution": "Resolution",
  "player.stats.bitrate": "Bitrate",
  "player.stats.subOffset": "Sub Offset",
} as const;

export type TranslationKey = keyof typeof en;

const zh: Record<TranslationKey, string> = {
  // Common
  "common.loading": "加载中...",
  "common.cancel": "取消",
  "common.confirm": "确认",
  "common.save": "保存",
  "common.saved": "已保存",
  "common.reset": "重置",
  "common.delete": "删除",
  "common.create": "创建",
  "common.add": "添加",
  "common.search": "搜索",
  "common.apply": "应用",
  "common.close": "关闭",
  "common.off": "关闭",
  "common.on": "开启",
  "common.none": "无",
  "common.all": "全部",
  "common.new": "新建",
  "common.go": "跳转",
  "common.back": "返回",
  "common.default": "默认",
  "common.auto": "自动",
  "common.optional": "可选",

  // Header & Navigation
  "nav.taskQueue": "任务队列",
  "nav.manage": "管理",
  "nav.idle": "空闲",
  "nav.queued": "{count} 个排队中",
  "nav.settings": "设置",
  "nav.switchUser": "切换用户 ({username})",
  "nav.signOut": "退出登录",
  "nav.language": "语言",

  // Auth
  "auth.setup": "初始化",
  "auth.username": "用户名",
  "auth.password": "密码",
  "auth.signIn": "登录",
  "auth.failed": "登录失败",

  // Home
  "home.noLibraries": "暂无媒体库。",
  "home.continueWatching": "继续观看",
  "home.folders": "文件夹",
  "home.root": "根目录",
  "home.folderTree": "目录树",
  "home.searchPlaceholder": "搜索...",
  "home.collapseSearch": "收起",
  "home.backToTop": "回到顶部",
  "home.mode.smart": "智能",
  "home.mode.folders": "目录",
  "home.mode.flat": "平铺",
  "home.mode.smartTip": "智能：自动展开单视频目录",
  "home.mode.foldersTip": "目录：严格按文件夹层级浏览",
  "home.mode.flatTip": "平铺：递归显示全部视频",
  "home.sortBy": "排序方式",
  "home.sort.recent": "最近",
  "home.sort.name": "名称",
  "home.sort.size": "大小",
  "home.sort.duration": "时长",
  "home.itemsPerPage": "每页数量",
  "home.perPage": "{n} / 页",
  "home.listView": "列表视图",
  "home.gridView": "网格视图",
  "home.defaultView": "默认视图",
  "home.uncategorized": "未分组",
  "home.groupSettings": "{name} 设置",
  "home.addFolderToGroup": "将此文件夹加入分组",
  "home.editFolderTitle": "编辑文件夹标题与版本备注",
  "home.noItems": "暂无内容",
  "home.prevPage": "上一页",
  "home.nextPage": "下一页",
  "home.jumpToPage": "跳转页码",
  "home.watched": "已看",

  // Toasts
  "toast.removedFromGroup": "已移出分组",
  "toast.removeFromGroupFailed": "移出分组失败",
  "toast.markedWatched": "已标记为已看",
  "toast.updateWatchStatusFailed": "更新观看状态失败",
  "toast.markedUnwatched": "已标记为未看",
  "toast.progressReset": "观看进度已重置",
  "toast.progressResetFailed": "重置进度失败",
  "toast.linkCopied": "链接已复制",
  "toast.copyFailed": "复制失败",
  "toast.removedFolderFromGroup": "已将文件夹移出分组",
  "toast.removeFolderFailed": "移出文件夹失败",
  "toast.groupUpdated": "分组已更新",
  "toast.groupCreated": "已创建「{name}」",
  "toast.groupDeleted": "分组已删除",
  "toast.groupsUpdated": "分组已更新",
  "toast.filePathCopied": "文件路径已复制",
  "toast.titleUpdated": "标题已更新",
  "toast.folderTitleUpdated": "文件夹标题已更新",
  "toast.metadataMatched": "元数据已匹配",
  "toast.metadataCleared": "元数据已清除",

  // Menus
  "menu.moreActions": "更多操作",
  "menu.folderActions": "文件夹操作",
  "menu.play": "播放",
  "menu.resume": "继续播放 ({time})",
  "menu.playFromStart": "从头播放",
  "menu.addToGroup": "加入分组",
  "menu.removeFromGroup": "从「{name}」移出",
  "menu.markWatched": "标记为已看",
  "menu.markUnwatched": "标记为未看",
  "menu.resetProgress": "重置进度",
  "menu.openFolder": "打开所在目录",
  "menu.mediaInfo": "媒体信息",
  "menu.download": "下载",
  "menu.copyLink": "复制链接",
  "menu.rename": "重命名",
  "menu.renameFolder": "重命名文件夹",
  "menu.identify": "刮削识别",

  // Dialogs & Watch Page
  "dialog.group": "分组",
  "dialog.newGroupPlaceholder": "新建分组...",
  "dialog.groupSettings": "分组设置",
  "dialog.newGroup": "新建分组",
  "dialog.name": "名称",
  "dialog.description": "描述",
  "dialog.hideFromContinue": "在「继续观看」中隐藏",
  "dialog.hideFromContinueDesc":
    "不在首页「继续观看」栏显示该分组内的视频，观看进度仍会正常保存。",
  "dialog.confirmDelete": "确认删除",
  "dialog.watch": "播放",
  "dialog.copyPath": "复制路径",
  "dialog.resolution": "分辨率",
  "dialog.duration": "时长",
  "dialog.fileSize": "文件大小",
  "dialog.video": "视频",
  "dialog.audio": "音频",
  "dialog.hdr": "HDR",
  "dialog.container": "封装格式",
  "dialog.bitrate": "码率",
  "dialog.library": "媒体库",
  "dialog.path": "路径",
  "dialog.overview": "简介",
  "dialog.videoStreams": "视频流 ({count})",
  "dialog.audioTracks": "音轨 ({count})",
  "dialog.subtitlesCount": "字幕 ({count})",
  "dialog.renameTitle": "重命名 / 版本备注",
  "dialog.renameFolder": "重命名文件夹",
  "dialog.title": "标题",
  "dialog.originalTitle": "原标题",
  "dialog.versionNote": "版本备注",
  "dialog.swapTitles": "交换主原标题",
  "dialog.resetAutoName": "恢复自动识别名称",
  "dialog.identifyTitle": "识别元数据",
  "dialog.titlePlaceholder": "片名...",
  "dialog.unmatch": "取消匹配",
  "dialog.clearMetadata": "清除元数据",
  "dialog.noResults": "无结果",
  "dialog.createGroupFailed": "创建分组失败",
  "dialog.updateGroupsFailed": "更新分组失败",
  "dialog.saveGroupFailed": "保存分组失败",
  "dialog.deleteGroupFailed": "删除分组失败",
  "watch.unavailable": "媒体不可用。",
  "watch.mediaDetails": "媒体信息",
  "watch.streamsAndTracks": "流与轨道",
  "watch.chaptersCount": "章节（{count}）",
  "watch.copied": "已复制",
  "watch.nextEpisode": "下一集",

  // Admin
  "admin.settings": "设置",
  "admin.tab.libraries": "媒体库",
  "admin.tab.queue": "队列",
  "admin.tab.users": "用户",
  "admin.tab.system": "系统",
  "admin.kind.mixed": "综合",
  "admin.kind.movie": "电影",
  "admin.kind.tv": "剧集",
  "admin.kind.anime": "动漫",
  "admin.noLibraries": "暂无媒体库",
  "admin.scan": "扫描",
  "admin.scrape": "刮削",
  "admin.backgroundTasks": "后台任务",
  "admin.scanAll": "全部扫描",
  "admin.scrapeAll": "全部刮削",
  "admin.queueIdle": "队列空闲",
  "admin.metadataReview": "待审核元数据 ({count})",
  "admin.skip": "跳过",
  "admin.role.user": "普通用户",
  "admin.role.admin": "管理员",
  "admin.addUser": "添加用户",
  "admin.threads": "{count} 线程",
  "admin.probe": "重新检测",
  "admin.metadataLanguage": "刮削语言",
  "admin.hardware": "硬件加速",
  "admin.authBypassCidrs": "免登录网段 (CIDR)",
  "admin.addLibraryFailed": "添加媒体库失败",
  "admin.createUserFailed": "创建用户失败",

  // Player
  "player.original": "原画",
  "player.uncapped": "无码率上限",
  "player.quality": "画质",
  "player.qualityCeilingHint": "全局上限：{limit}（片源低于上限，已按原画播放）",
  "player.switchToUnlimited": "改为无限制",
  "player.subtitles": "字幕",
  "player.audio": "音轨",
  "player.chapters": "章节",
  "player.speed": "倍速",
  "player.mute": "静音",
  "player.fullscreen": "全屏",
  "player.exitFullscreen": "退出全屏",
  "player.lockScreen": "锁定屏幕",
  "player.brightnessHud": "亮度 {pct}%",
  "player.volumeHud": "音量 {pct}%",
  "player.speedPlaying": "倍速播放中",
  "player.retryTranscode": "转码重试",
  "player.audioTrackFallback": "音轨 #{index}",
  "player.chapterFallback": "章节 {index}",
  "player.tabTracks": "轨道",
  "player.tabSyncStyle": "同步与样式",
  "player.primarySub": "主字幕",
  "player.secondarySub": "副字幕",
  "player.trackCount": "{count} 轨",
  "player.subOff": "关闭字幕",
  "player.secondarySubOff": "关闭副字幕",
  "player.uploadingSub": "上传中...",
  "player.uploadSub": "上传本地字幕",
  "player.timeOffset": "时间偏移",
  "player.earlierHint": "提前 0.1 秒",
  "player.laterHint": "延后 0.1 秒",
  "player.offsetAria": "字幕时间偏移（秒）",
  "player.secUnit": "秒",
  "player.fontSize": "字号",
  "player.outline": "黑色描边",
  "player.bgBox": "背景框",
  "player.bottomMargin": "底部距离",
  "player.brightness": "画面亮度",
  "player.loadingSubs": "字幕加载中...",
  "player.subExternalBadge": "外挂",
  "player.subUploadedBadge": "上传",
  "player.subExternalFallback": "外挂字幕",
  "player.subUploadedFallback": "已上传字幕",
  "player.subEmbeddedFallback": "内封字幕",
  "player.stats.title": "Stats for Nerds",
  "player.stats.playMethod": "播放方式",
  "player.stats.video": "视频",
  "player.stats.audio": "音频",
  "player.stats.hdrTonemap": "HDR 映射",
  "player.stats.resolution": "分辨率",
  "player.stats.bitrate": "码率",
  "player.stats.subOffset": "字幕偏移",
};

const dictionaries: Record<Locale, Record<TranslationKey, string>> = { en, zh };

interface LocaleState {
  locale: Locale;
  setLocale: (locale: Locale) => void;
  toggleLocale: () => void;
}

const initialLocale = loadInitialLocale();
syncDocumentLang(initialLocale);

export const useLocaleStore = create<LocaleState>((set) => ({
  locale: initialLocale,
  setLocale: (locale) => {
    try {
      localStorage.setItem(LOCALE_STORAGE_KEY, locale);
    } catch {
      // ignore
    }
    syncDocumentLang(locale);
    set({ locale });
  },
  toggleLocale: () =>
    set((s) => {
      const next: Locale = s.locale === "en" ? "zh" : "en";
      try {
        localStorage.setItem(LOCALE_STORAGE_KEY, next);
      } catch {
        // ignore
      }
      syncDocumentLang(next);
      return { locale: next };
    }),
}));

export function translate(
  locale: Locale,
  key: TranslationKey,
  vars?: Record<string, string | number>
): string {
  const template = dictionaries[locale][key] ?? en[key];
  if (!vars) return template;
  return template.replace(/\{(\w+)\}/g, (_, name: string) =>
    vars[name] !== undefined ? String(vars[name]) : `{${name}}`
  );
}

export function useI18n() {
  const locale = useLocaleStore((s) => s.locale);
  const setLocale = useLocaleStore((s) => s.setLocale);
  const toggleLocale = useLocaleStore((s) => s.toggleLocale);
  const t = (key: TranslationKey, vars?: Record<string, string | number>) =>
    translate(locale, key, vars);
  return { locale, setLocale, toggleLocale, t };
}
