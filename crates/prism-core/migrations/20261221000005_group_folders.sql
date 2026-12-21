-- Folder-level entries in per-user media groups so adding a folder keeps it as a folder entry.

CREATE TABLE IF NOT EXISTS media_group_folders (
    group_id TEXT NOT NULL REFERENCES media_groups(id) ON DELETE CASCADE,
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    folder_path TEXT NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (group_id, library_id, folder_path)
);

CREATE INDEX IF NOT EXISTS idx_media_group_folders_group ON media_group_folders(group_id, added_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_group_folders_path ON media_group_folders(library_id, folder_path);
