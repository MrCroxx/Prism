-- Server-level settings persisted in SQLite (TMDB key, Bangumi token, HW mode override)
CREATE TABLE IF NOT EXISTS server_settings (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
