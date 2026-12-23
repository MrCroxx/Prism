export type UserRole = "admin" | "user";
export type LibraryKind = "mixed" | "movie" | "tv" | "anime";
export type MetaStatus = "unmatched" | "pending_review" | "matched";
export type HwBackend = "nvenc" | "vaapi" | "qsv" | "video_toolbox" | "cpu";
export type PlayMethod = "direct_play" | "direct_stream" | "transcode";

export interface User {
  id: string;
  username: string;
  role: UserRole;
  created_at: string;
  library_ids: string[];
}

export interface AuthResponse {
  token: string;
  user: User;
}

export interface Library {
  id: string;
  name: string;
  root_path: string;
  kind: LibraryKind;
  created_at: string;
  last_scanned_at: string | null;
  item_count: number;
}

export interface WatchProgress {
  position_ms: number;
  duration_ms: number;
  completed: boolean;
  subtitle_offset_ms: number;
  preferred_audio_track: number | null;
  preferred_sub_id: string | null;
  updated_at: string;
}

export interface MetadataCandidate {
  provider: string;
  external_id: string;
  title: string;
  original_title: string | null;
  year: number | null;
  overview: string | null;
  poster_url: string | null;
  backdrop_url: string | null;
  confidence: number;
}

export interface MediaItemSummary {
  id: string;
  library_id: string;
  library_name: string | null;
  rel_path: string;
  dir_path: string;
  file_name: string;
  is_bluray: boolean;
  file_size: number;
  duration_ms: number | null;
  width: number | null;
  height: number | null;
  video_codec: string | null;
  audio_codec: string | null;
  hdr_format: string | null;
  container: string | null;
  meta_status: MetaStatus;
  display_title: string;
  original_title: string | null;
  custom_title: string | null;
  custom_original_title: string | null;
  version_note: string | null;
  version_tags: string[];
  year: number | null;
  has_thumb: boolean;
  has_poster: boolean;
  progress: WatchProgress | null;
}

export interface MediaStreamInfo {
  index: number;
  codec_type: string;
  codec_name: string;
  profile: string | null;
  language: string | null;
  title: string | null;
  width: number | null;
  height: number | null;
  channels: number | null;
  channel_layout: string | null;
  bit_rate: number | null;
  pix_fmt: string | null;
  color_transfer: string | null;
  color_primaries: string | null;
  is_default: boolean;
  is_forced: boolean;
}

export interface ChapterInfo {
  index: number;
  title: string | null;
  start_ms: number;
  end_ms: number;
}

export interface SubtitleTrack {
  id: string;
  media_item_id: string;
  source: string;
  stream_index: number | null;
  codec: string;
  language: string | null;
  title: string | null;
  is_default: boolean;
  is_forced: boolean;
}

export interface MediaItemDetail {
  summary: MediaItemSummary;
  bitrate: number | null;
  overview: string | null;
  has_backdrop: boolean;
  streams: MediaStreamInfo[];
  chapters: ChapterInfo[];
  subtitles: SubtitleTrack[];
  candidates: MetadataCandidate[];
  next_item_id: string | null;
}

export interface Breadcrumb {
  name: string;
  path: string;
}

export interface FolderEntry {
  library_id: string;
  library_name: string | null;
  name: string;
  display_name: string;
  original_name: string | null;
  custom_title: string | null;
  custom_original_title: string | null;
  version_note: string | null;
  version_tags: string[];
  year: number | null;
  total_size: number;
  width: number | null;
  height: number | null;
  video_codec: string | null;
  hdr_format: string | null;
  is_bluray: boolean;
  path: string;
  item_count: number;
  subfolder_count: number;
  cover_item_id: string | null;
  single_item: MediaItemSummary | null;
}

export interface FolderOverrideInfo {
  library_id: string;
  folder_path: string;
  raw_name: string;
  display_name: string;
  original_name: string | null;
  custom_title: string | null;
  custom_original_title: string | null;
  version_note: string | null;
  version_tags: string[];
}

export interface FolderTreeNode {
  name: string;
  display_name: string;
  path: string;
  item_count: number;
  children: FolderTreeNode[];
}

export interface BrowseResponse {
  library: Library | null;
  current_path: string;
  current_folder: FolderOverrideInfo | null;
  mode: "smart" | "folders" | "flat";
  breadcrumbs: Breadcrumb[];
  folders: FolderEntry[];
  items: MediaItemSummary[];
  total_items_in_subtree: number;
}

export interface JobRecord {
  id: string;
  kind: "scan" | "thumbnails" | "scrape" | string;
  library_id: string;
  library_name: string;
  status: "queued" | "running" | "completed" | "failed" | string;
  progress_current: number;
  progress_total: number;
  message: string | null;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
}

export interface HwEncoderCapabilities {
  backend: HwBackend;
  display_name: string;
  available: boolean;
  device_path: string | null;
  h264_encode: boolean;
  hevc_encode: boolean;
  hevc_10bit: boolean;
  av1_encode: boolean;
  hdr_tonemap: boolean;
  notes: string;
}

export interface HardwareProfile {
  ffmpeg_version: string;
  cpu_threads: number;
  requested_mode: string;
  active_backend: HwBackend;
  active_device: string | null;
  backends: HwEncoderCapabilities[];
}

export interface ScanEvent {
  library_id: string;
  status: string;
  scanned_files: number;
  added_or_updated: number;
  removed: number;
  message: string | null;
}

export interface ClientCapabilities {
  is_safari: boolean;
  supports_hevc: boolean;
  supports_av1: boolean;
  supports_hdr10: boolean;
  supports_opus: boolean;
  max_bitrate_bps?: number | null;
  max_height?: number | null;
  audio_stream_index?: number | null;
  start_time_secs?: number | null;
  force_transcode?: boolean;
  burn_sub_id?: string | null;
  burn_sub_offset_ms?: number | null;
}

export interface PlaybackDecision {
  play_method: PlayMethod;
  video_copy: boolean;
  audio_copy: boolean;
  target_video_codec: string;
  target_audio_codec: string;
  target_height: number | null;
  target_bitrate_bps: number | null;
  hdr_tonemap: boolean;
  hw_backend: HwBackend;
  selected_audio_stream: number | null;
  user_quality_capped?: boolean;
  effective_output_height?: number | null;
  source_color_transfer?: string | null;
  reasons: string[];
}

export interface PlaybackPlanResponse {
  play_method: PlayMethod;
  stream_url: string;
  session_id: string | null;
  start_offset_secs: number;
  decision: PlaybackDecision;
}

export interface TrickplayManifest {
  interval_secs: number;
  thumb_width: number;
  thumb_height: number;
  columns: number;
  rows: number;
  count: number;
  sprite_url: string;
}

export interface FontsListResponse {
  fonts: string[];
  fallback_url: string | null;
}

export interface PendingReviewEntry {
  item: MediaItemSummary;
  candidates: MetadataCandidate[];
}

export interface ServerSettings {
  tmdb_api_key: string;
  bangumi_token: string;
  metadata_language: string;
  hw_accel_mode: string;
  auth_bypass_cidrs: string;
}

export interface SubtitleStylePrefs {
  fontSizePx: number;
  color: string;
  bgOpacity: number;
  bottomMarginPx: number;
  outline: boolean;
  styleVersion?: number;
}

export interface MediaGroup {
  id: string;
  name: string;
  description: string | null;
  hide_from_continue_watching: boolean;
  item_count: number;
  cover_item_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface GroupItemsResponse {
  group: MediaGroup;
  folders: FolderEntry[];
  items: MediaItemSummary[];
}

export interface GroupMemberships {
  items: Record<string, string[]>;
  folders: Record<string, string[]>;
}
