-- Per-user custom media groups (collections) with strict user isolation.

CREATE TABLE IF NOT EXISTS media_groups (
    id TEXT PRIMARY KEY NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    description TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(user_id, name COLLATE NOCASE)
);

CREATE INDEX IF NOT EXISTS idx_media_groups_user ON media_groups(user_id, updated_at DESC);

CREATE TABLE IF NOT EXISTS media_group_items (
    group_id TEXT NOT NULL REFERENCES media_groups(id) ON DELETE CASCADE,
    media_item_id TEXT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    added_at TEXT NOT NULL,
    PRIMARY KEY (group_id, media_item_id)
);

CREATE INDEX IF NOT EXISTS idx_media_group_items_group ON media_group_items(group_id, added_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_group_items_item ON media_group_items(media_item_id);
