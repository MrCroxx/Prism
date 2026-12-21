-- Prism initial schema: Multi-user isolation, Folder-first media library,
-- Restraint-first metadata, Subtitles, Per-user watch progress & preferences.

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY NOT NULL,
    username TEXT NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS libraries (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    root_path TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL DEFAULT 'mixed' CHECK (kind IN ('mixed', 'movie', 'tv', 'anime')),
    created_at TEXT NOT NULL,
    last_scanned_at TEXT
);

-- Strict per-user library isolation
CREATE TABLE IF NOT EXISTS user_library_access (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (user_id, library_id)
);

CREATE TABLE IF NOT EXISTS media_items (
    id TEXT PRIMARY KEY NOT NULL,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    -- Relative POSIX path inside library root (e.g. "Movies/Interstellar/Interstellar.mkv" or "BDMV_Movie")
    rel_path TEXT NOT NULL,
    -- Parent directory relative POSIX path ("" for library root)
    dir_path TEXT NOT NULL,
    file_name TEXT NOT NULL,
    -- Absolute playback source path (for BDMV, points to selected main .m2ts for now)
    source_path TEXT NOT NULL,
    is_bluray INTEGER NOT NULL DEFAULT 0,
    file_size INTEGER NOT NULL DEFAULT 0,
    quick_hash TEXT NOT NULL,
    mtime_secs INTEGER NOT NULL DEFAULT 0,

    -- Probed media characteristics
    duration_ms INTEGER,
    width INTEGER,
    height INTEGER,
    video_codec TEXT,
    audio_codec TEXT,
    hdr_format TEXT,
    container TEXT,
    bitrate INTEGER,
    streams_json TEXT NOT NULL DEFAULT '[]',
    chapters_json TEXT NOT NULL DEFAULT '[]',

    -- Restraint-first metadata state machine
    meta_status TEXT NOT NULL DEFAULT 'unmatched' CHECK (meta_status IN ('unmatched', 'pending_review', 'matched')),
    display_title TEXT NOT NULL,
    year INTEGER,
    overview TEXT,
    -- Stored in /data/metadata/thumbs/<thumb_key>, NEVER inside media folders
    thumb_key TEXT,
    poster_key TEXT,
    backdrop_key TEXT,
    external_ids_json TEXT NOT NULL DEFAULT '{}',
    candidates_json TEXT NOT NULL DEFAULT '[]',

    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(library_id, rel_path)
);

CREATE INDEX IF NOT EXISTS idx_media_items_library_dir ON media_items(library_id, dir_path);
CREATE INDEX IF NOT EXISTS idx_media_items_quick_hash ON media_items(quick_hash);
CREATE INDEX IF NOT EXISTS idx_media_items_meta_status ON media_items(meta_status);
CREATE INDEX IF NOT EXISTS idx_media_items_title ON media_items(display_title COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS media_subtitles (
    id TEXT PRIMARY KEY NOT NULL,
    media_item_id TEXT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    source TEXT NOT NULL CHECK (source IN ('embedded', 'external', 'uploaded')),
    stream_index INTEGER,
    file_path TEXT,
    codec TEXT NOT NULL,
    language TEXT,
    title TEXT,
    is_default INTEGER NOT NULL DEFAULT 0,
    is_forced INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_media_subtitles_item ON media_subtitles(media_item_id);

-- Per-user isolated watch progress & per-item track/offset memory
CREATE TABLE IF NOT EXISTS user_progress (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    media_item_id TEXT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    position_ms INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    completed INTEGER NOT NULL DEFAULT 0,
    subtitle_offset_ms INTEGER NOT NULL DEFAULT 0,
    preferred_audio_track INTEGER,
    preferred_sub_id TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, media_item_id)
);

CREATE INDEX IF NOT EXISTS idx_user_progress_recent ON user_progress(user_id, updated_at DESC);

-- Per-user player & subtitle appearance preferences
CREATE TABLE IF NOT EXISTS user_preferences (
    user_id TEXT PRIMARY KEY NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    prefs_json TEXT NOT NULL DEFAULT '{}',
    updated_at TEXT NOT NULL
);
