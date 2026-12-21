-- Bilingual title support (original/English + localized), user custom title overrides,
-- custom version notes, and folder-level naming/version overrides (strictly in Prism DB,
-- never touching read-only media mounts).

ALTER TABLE media_items ADD COLUMN original_title TEXT;
ALTER TABLE media_items ADD COLUMN custom_title TEXT;
ALTER TABLE media_items ADD COLUMN custom_original_title TEXT;
ALTER TABLE media_items ADD COLUMN version_note TEXT;

CREATE INDEX IF NOT EXISTS idx_media_items_original_title ON media_items(original_title COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS folder_overrides (
    library_id TEXT NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    folder_path TEXT NOT NULL,
    custom_title TEXT,
    custom_original_title TEXT,
    version_note TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (library_id, folder_path)
);
