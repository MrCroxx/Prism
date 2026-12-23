use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

use chrono::Utc;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::models::{
    Breadcrumb, BrowseResponse, ChapterInfo, FolderEntry, FolderOverrideInfo, FolderTreeNode,
    GroupItemsResponse, GroupMembershipsResponse, Library, LibraryKind, MediaGroup,
    MediaItemDetail, MediaItemSummary, MediaStreamInfo, MetaStatus, MetadataCandidate,
    SubtitleTrack, UpsertMediaItem, UpsertSubtitleTrack, User, UserRole, UserWithHash,
    WatchProgress,
};
use crate::naming::{
    eq_normalized, extract_hdr_hint, parse_display_title, parse_media_name,
    parse_media_name_with_context,
};
use crate::{PrismError, Result};

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
    write_lock: Arc<Mutex<()>>,
}

impl Database {
    pub async fn connect(db_path: &Path) -> Result<Self> {
        let options = SqliteConnectOptions::from_str(&format!("sqlite://{}", db_path.display()))?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(30));

        let pool = SqlitePoolOptions::new()
            .max_connections(6)
            .connect_with(options)
            .await?;

        sqlx::migrate!("./migrations").run(&pool).await?;

        Ok(Self {
            pool,
            write_lock: Arc::new(Mutex::new(())),
        })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    // ---------------- Users & Isolation ACLs ----------------

    pub async fn count_users(&self) -> Result<i64> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(count)
    }

    pub async fn get_first_admin_user(&self) -> Result<Option<User>> {
        let row = sqlx::query(
            "SELECT id, username, role, created_at FROM users WHERE role = 'admin' ORDER BY created_at ASC LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };
        let id: String = row.try_get("id")?;
        let library_ids = self.get_user_library_ids(&id).await?;
        Ok(Some(User {
            id,
            username: row.try_get("username")?,
            role: UserRole::from_db(&row.try_get::<String, _>("role")?),
            created_at: row.try_get("created_at")?,
            library_ids,
        }))
    }

    pub async fn create_user(
        &self,
        username: &str,
        password_hash: &str,
        role: UserRole,
        library_ids: &[String],
    ) -> Result<User> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;

        let insert_res = sqlx::query(
            "INSERT INTO users (id, username, password_hash, role, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(username.trim())
        .bind(password_hash)
        .bind(role.as_str())
        .bind(&now)
        .execute(&mut *tx)
        .await;

        if let Err(e) = insert_res {
            if let sqlx::Error::Database(ref db_err) = e {
                if db_err.is_unique_violation() {
                    return Err(PrismError::Conflict(format!(
                        "username '{username}' already exists"
                    )));
                }
            }
            return Err(e.into());
        }

        for lib_id in library_ids {
            sqlx::query(
                "INSERT OR IGNORE INTO user_library_access (user_id, library_id, created_at) VALUES (?, ?, ?)",
            )
            .bind(&id)
            .bind(lib_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        self.get_user_by_id(&id)
            .await?
            .ok_or_else(|| PrismError::Internal("newly created user not found".to_string()))
    }

    pub async fn get_user_by_username(&self, username: &str) -> Result<Option<UserWithHash>> {
        let row = sqlx::query(
            "SELECT id, username, password_hash, role, created_at FROM users WHERE username = ?",
        )
        .bind(username.trim())
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let id: String = row.try_get("id")?;
        let library_ids = self.get_user_library_ids(&id).await?;
        Ok(Some(UserWithHash {
            user: User {
                id,
                username: row.try_get("username")?,
                role: UserRole::from_db(&row.try_get::<String, _>("role")?),
                created_at: row.try_get("created_at")?,
                library_ids,
            },
            password_hash: row.try_get("password_hash")?,
        }))
    }

    pub async fn get_user_by_id(&self, user_id: &str) -> Result<Option<User>> {
        let row = sqlx::query("SELECT id, username, role, created_at FROM users WHERE id = ?")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await?;

        let Some(row) = row else {
            return Ok(None);
        };

        let library_ids = self.get_user_library_ids(user_id).await?;
        Ok(Some(User {
            id: row.try_get("id")?,
            username: row.try_get("username")?,
            role: UserRole::from_db(&row.try_get::<String, _>("role")?),
            created_at: row.try_get("created_at")?,
            library_ids,
        }))
    }

    pub async fn list_users(&self) -> Result<Vec<User>> {
        let rows = sqlx::query(
            "SELECT id, username, role, created_at FROM users ORDER BY created_at ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut users = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.try_get("id")?;
            let library_ids = self.get_user_library_ids(&id).await?;
            users.push(User {
                id,
                username: row.try_get("username")?,
                role: UserRole::from_db(&row.try_get::<String, _>("role")?),
                created_at: row.try_get("created_at")?,
                library_ids,
            });
        }
        Ok(users)
    }

    pub async fn set_user_libraries(&self, user_id: &str, library_ids: &[String]) -> Result<User> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM user_library_access WHERE user_id = ?")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

        let now = Utc::now().to_rfc3339();
        for lib_id in library_ids {
            sqlx::query(
                "INSERT OR IGNORE INTO user_library_access (user_id, library_id, created_at) VALUES (?, ?, ?)",
            )
            .bind(user_id)
            .bind(lib_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;

        self.get_user_by_id(user_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("user not found".to_string()))
    }

    pub async fn delete_user(&self, user_id: &str) -> Result<()> {
        let res = sqlx::query("DELETE FROM users WHERE id = ?")
            .bind(user_id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(PrismError::NotFound("user not found".to_string()));
        }
        Ok(())
    }

    pub async fn get_user_library_ids(&self, user_id: &str) -> Result<Vec<String>> {
        let rows = sqlx::query(
            "SELECT library_id FROM user_library_access WHERE user_id = ? ORDER BY library_id",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await?;
        let mut ids = Vec::with_capacity(rows.len());
        for row in rows {
            ids.push(row.try_get("library_id")?);
        }
        Ok(ids)
    }

    /// Strict resource isolation check: admins can access all libraries; regular users can ONLY
    /// access explicitly granted libraries.
    pub async fn user_can_access_library(&self, user: &User, library_id: &str) -> Result<bool> {
        if user.role == UserRole::Admin {
            return Ok(true);
        }
        let exists: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_library_access WHERE user_id = ? AND library_id = ?",
        )
        .bind(&user.id)
        .bind(library_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(exists > 0)
    }

    // ---------------- Libraries ----------------

    pub async fn create_library(
        &self,
        name: &str,
        root_path: &str,
        kind: LibraryKind,
    ) -> Result<Library> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let normalized_root = root_path.trim().trim_end_matches('/').to_string();
        let root = if normalized_root.is_empty() {
            "/".to_string()
        } else {
            normalized_root
        };

        let res = sqlx::query(
            "INSERT INTO libraries (id, name, root_path, kind, created_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(name.trim())
        .bind(&root)
        .bind(kind.as_str())
        .bind(&now)
        .execute(&self.pool)
        .await;

        if let Err(e) = res {
            if let sqlx::Error::Database(ref db_err) = e {
                if db_err.is_unique_violation() {
                    return Err(PrismError::Conflict(format!(
                        "library with root path '{root}' already exists"
                    )));
                }
            }
            return Err(e.into());
        }

        self.get_library_by_id(&id)
            .await?
            .ok_or_else(|| PrismError::Internal("library not found after creation".to_string()))
    }

    pub async fn delete_library(&self, library_id: &str) -> Result<()> {
        let res = sqlx::query("DELETE FROM libraries WHERE id = ?")
            .bind(library_id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(PrismError::NotFound("library not found".to_string()));
        }
        Ok(())
    }

    pub async fn get_library_by_id(&self, library_id: &str) -> Result<Option<Library>> {
        let row = sqlx::query(
            "SELECT l.id, l.name, l.root_path, l.kind, l.created_at, l.last_scanned_at,
                    (SELECT COUNT(*) FROM media_items m WHERE m.library_id = l.id) AS item_count
             FROM libraries l WHERE l.id = ?",
        )
        .bind(library_id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(Self::row_to_library).transpose()
    }

    pub async fn list_libraries_for_user(&self, user: &User) -> Result<Vec<Library>> {
        let rows = if user.role == UserRole::Admin {
            sqlx::query(
                "SELECT l.id, l.name, l.root_path, l.kind, l.created_at, l.last_scanned_at,
                        (SELECT COUNT(*) FROM media_items m WHERE m.library_id = l.id) AS item_count
                 FROM libraries l ORDER BY l.name COLLATE NOCASE ASC",
            )
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT l.id, l.name, l.root_path, l.kind, l.created_at, l.last_scanned_at,
                        (SELECT COUNT(*) FROM media_items m WHERE m.library_id = l.id) AS item_count
                 FROM libraries l
                 INNER JOIN user_library_access a ON a.library_id = l.id
                 WHERE a.user_id = ?
                 ORDER BY l.name COLLATE NOCASE ASC",
            )
            .bind(&user.id)
            .fetch_all(&self.pool)
            .await?
        };

        rows.into_iter().map(Self::row_to_library).collect()
    }

    pub async fn mark_library_scanned(&self, library_id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE libraries SET last_scanned_at = ? WHERE id = ?")
            .bind(&now)
            .bind(library_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    fn row_to_library(row: sqlx::sqlite::SqliteRow) -> Result<Library> {
        Ok(Library {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            root_path: row.try_get("root_path")?,
            kind: LibraryKind::from_db(&row.try_get::<String, _>("kind")?),
            created_at: row.try_get("created_at")?,
            last_scanned_at: row.try_get("last_scanned_at")?,
            item_count: row.try_get("item_count")?,
        })
    }

    // ---------------- Media Items & Scanner Persistence ----------------

    pub async fn get_existing_item_fingerprint(
        &self,
        library_id: &str,
        rel_path: &str,
    ) -> Result<Option<(String, i64, i64)>> {
        let row = sqlx::query(
            "SELECT id, file_size, mtime_secs FROM media_items WHERE library_id = ? AND rel_path = ?",
        )
        .bind(library_id)
        .bind(rel_path)
        .fetch_optional(&self.pool)
        .await?;

        Ok(match row {
            Some(r) => Some((
                r.try_get("id")?,
                r.try_get("file_size")?,
                r.try_get("mtime_secs")?,
            )),
            None => None,
        })
    }

    /// Upsert media item, preserving ID & watch history if the file was moved/renamed (matched by quick_hash)
    /// and never overwriting user-confirmed ('matched') metadata with filename guesses.
    pub async fn upsert_media_item(
        &self,
        item: &UpsertMediaItem,
        subtitles: &[UpsertSubtitleTrack],
    ) -> Result<String> {
        let now = Utc::now().to_rfc3339();
        let streams_json = serde_json::to_string(&item.streams)?;
        let chapters_json = serde_json::to_string(&item.chapters)?;

        let _guard = self.write_lock.lock().await;
        let mut tx = self.pool.begin().await?;

        // Check existing by (library_id, rel_path)
        let existing_id: Option<String> = sqlx::query_scalar(
            "SELECT id FROM media_items WHERE library_id = ? AND rel_path = ?",
        )
        .bind(&item.library_id)
        .bind(&item.rel_path)
        .fetch_optional(&mut *tx)
        .await?;

        let item_id = if let Some(id) = existing_id {
            sqlx::query(
                "UPDATE media_items SET
                    dir_path = ?, file_name = ?, source_path = ?, is_bluray = ?,
                    file_size = ?, quick_hash = ?, mtime_secs = ?,
                    duration_ms = ?, width = ?, height = ?, video_codec = ?, audio_codec = ?,
                    hdr_format = ?, container = ?, bitrate = ?,
                    streams_json = ?, chapters_json = ?,
                    display_title = CASE WHEN meta_status = 'matched' THEN display_title ELSE ? END,
                    original_title = CASE WHEN meta_status = 'matched' THEN original_title ELSE ? END,
                    year = CASE WHEN meta_status = 'matched' THEN year ELSE ? END,
                    thumb_key = COALESCE(?, thumb_key),
                    updated_at = ?
                 WHERE id = ?",
            )
            .bind(&item.dir_path)
            .bind(&item.file_name)
            .bind(&item.source_path)
            .bind(if item.is_bluray { 1 } else { 0 })
            .bind(item.file_size)
            .bind(&item.quick_hash)
            .bind(item.mtime_secs)
            .bind(item.duration_ms)
            .bind(item.width)
            .bind(item.height)
            .bind(&item.video_codec)
            .bind(&item.audio_codec)
            .bind(&item.hdr_format)
            .bind(&item.container)
            .bind(item.bitrate)
            .bind(&streams_json)
            .bind(&chapters_json)
            .bind(&item.display_title)
            .bind(&item.original_title)
            .bind(item.year)
            .bind(&item.thumb_key)
            .bind(&now)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
            id
        } else {
            let id = Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO media_items (
                    id, library_id, rel_path, dir_path, file_name, source_path, is_bluray,
                    file_size, quick_hash, mtime_secs,
                    duration_ms, width, height, video_codec, audio_codec, hdr_format,
                    container, bitrate, streams_json, chapters_json,
                    meta_status, display_title, original_title, year, thumb_key, created_at, updated_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'unmatched', ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&item.library_id)
            .bind(&item.rel_path)
            .bind(&item.dir_path)
            .bind(&item.file_name)
            .bind(&item.source_path)
            .bind(if item.is_bluray { 1 } else { 0 })
            .bind(item.file_size)
            .bind(&item.quick_hash)
            .bind(item.mtime_secs)
            .bind(item.duration_ms)
            .bind(item.width)
            .bind(item.height)
            .bind(&item.video_codec)
            .bind(&item.audio_codec)
            .bind(&item.hdr_format)
            .bind(&item.container)
            .bind(item.bitrate)
            .bind(&streams_json)
            .bind(&chapters_json)
            .bind(&item.display_title)
            .bind(&item.original_title)
            .bind(item.year)
            .bind(&item.thumb_key)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
            id
        };

        // Preserve existing subtitle IDs so user_progress.preferred_sub_id survives rescans
        let existing_sub_rows = sqlx::query(
            "SELECT id, source, stream_index, file_path
             FROM media_subtitles
             WHERE media_item_id = ? AND source IN ('embedded', 'external')",
        )
        .bind(&item_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut existing_embedded_ids: HashMap<i32, String> = HashMap::new();
        let mut existing_external_ids: HashMap<(String, Option<i32>), String> = HashMap::new();
        for r in existing_sub_rows {
            let sub_id: String = r.try_get("id")?;
            let src: String = r.try_get("source")?;
            if src == "embedded" {
                if let Some(idx) = r.try_get::<Option<i32>, _>("stream_index")? {
                    existing_embedded_ids.insert(idx, sub_id);
                }
            } else if src == "external" {
                if let Some(fp) = r.try_get::<Option<String>, _>("file_path")? {
                    let idx = r.try_get::<Option<i32>, _>("stream_index")?;
                    existing_external_ids.insert((fp, idx), sub_id);
                }
            }
        }

        // Refresh discovered embedded + external subtitle tracks (keep user 'uploaded' tracks)
        sqlx::query(
            "DELETE FROM media_subtitles WHERE media_item_id = ? AND source IN ('embedded', 'external')",
        )
        .bind(&item_id)
        .execute(&mut *tx)
        .await?;

        for sub in subtitles {
            let sub_id = if sub.source == "embedded" {
                sub.stream_index
                    .and_then(|idx| existing_embedded_ids.remove(&idx))
                    .unwrap_or_else(|| Uuid::new_v4().to_string())
            } else if sub.source == "external" {
                sub.file_path
                    .as_deref()
                    .and_then(|fp| existing_external_ids.remove(&(fp.to_string(), sub.stream_index)))
                    .unwrap_or_else(|| Uuid::new_v4().to_string())
            } else {
                Uuid::new_v4().to_string()
            };

            sqlx::query(
                "INSERT INTO media_subtitles (
                    id, media_item_id, source, stream_index, file_path, codec, language, title, is_default, is_forced
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(sub_id)
            .bind(&item_id)
            .bind(&sub.source)
            .bind(sub.stream_index)
            .bind(&sub.file_path)
            .bind(&sub.codec)
            .bind(&sub.language)
            .bind(&sub.title)
            .bind(if sub.is_default { 1 } else { 0 })
            .bind(if sub.is_forced { 1 } else { 0 })
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(item_id)
    }

    /// Incrementally syncs only `source = 'external'` subtitle tracks for an item.
    /// Preserves existing track IDs by `(file_path, stream_index)` (supporting multi-track VobSub `.idx+.sub`),
    /// skips writes entirely when unchanged, and returns `Ok(true)` if any track was added, updated, or removed.
    pub async fn sync_external_subtitles(
        &self,
        item_id: &str,
        external_subs: &[UpsertSubtitleTrack],
    ) -> Result<bool> {
        let rows = sqlx::query(
            "SELECT id, stream_index, file_path, codec, language, title, is_default, is_forced
             FROM media_subtitles
             WHERE media_item_id = ? AND source = 'external'",
        )
        .bind(item_id)
        .fetch_all(&self.pool)
        .await?;

        struct ExistingExtSub {
            id: String,
            codec: String,
            language: Option<String>,
            title: Option<String>,
            is_default: bool,
            is_forced: bool,
        }

        let mut existing: HashMap<(String, Option<i32>), ExistingExtSub> =
            HashMap::with_capacity(rows.len());
        let mut orphan_ids: Vec<String> = Vec::new();
        for r in rows {
            let id: String = r.try_get("id")?;
            let fp: Option<String> = r.try_get("file_path")?;
            let stream_index: Option<i32> = r.try_get("stream_index")?;
            let Some(fp) = fp else {
                orphan_ids.push(id);
                continue;
            };
            existing.insert(
                (fp, stream_index),
                ExistingExtSub {
                    id,
                    codec: r.try_get("codec")?,
                    language: r.try_get("language")?,
                    title: r.try_get("title")?,
                    is_default: r.try_get::<i64, _>("is_default")? != 0,
                    is_forced: r.try_get::<i64, _>("is_forced")? != 0,
                },
            );
        }

        // Fast no-write check when external subtitles on disk match DB exactly
        let incoming: Vec<&UpsertSubtitleTrack> = external_subs
            .iter()
            .filter(|s| s.source == "external" && s.file_path.is_some())
            .collect();

        if orphan_ids.is_empty()
            && existing.len() == incoming.len()
            && incoming.iter().all(|sub| {
                let key = (
                    sub.file_path.clone().unwrap_or_default(),
                    sub.stream_index,
                );
                existing.get(&key).is_some_and(|ex| {
                    ex.codec == sub.codec
                        && ex.language == sub.language
                        && ex.title == sub.title
                        && ex.is_default == sub.is_default
                        && ex.is_forced == sub.is_forced
                })
            })
        {
            return Ok(false);
        }

        let _guard = self.write_lock.lock().await;
        let mut tx = self.pool.begin().await?;

        for id in orphan_ids {
            sqlx::query("DELETE FROM media_subtitles WHERE id = ?")
                .bind(&id)
                .execute(&mut *tx)
                .await?;
        }

        let mut seen_keys = HashSet::with_capacity(incoming.len());
        for sub in incoming {
            let Some(ref fp) = sub.file_path else {
                continue;
            };
            let key = (fp.clone(), sub.stream_index);
            if !seen_keys.insert(key.clone()) {
                continue;
            }
            if let Some(ex) = existing.remove(&key) {
                if ex.codec != sub.codec
                    || ex.language != sub.language
                    || ex.title != sub.title
                    || ex.is_default != sub.is_default
                    || ex.is_forced != sub.is_forced
                {
                    sqlx::query(
                        "UPDATE media_subtitles
                         SET codec = ?, language = ?, title = ?, is_default = ?, is_forced = ?
                         WHERE id = ?",
                    )
                    .bind(&sub.codec)
                    .bind(&sub.language)
                    .bind(&sub.title)
                    .bind(if sub.is_default { 1 } else { 0 })
                    .bind(if sub.is_forced { 1 } else { 0 })
                    .bind(&ex.id)
                    .execute(&mut *tx)
                    .await?;
                }
            } else {
                sqlx::query(
                    "INSERT INTO media_subtitles (
                        id, media_item_id, source, stream_index, file_path, codec, language, title, is_default, is_forced
                    ) VALUES (?, ?, 'external', ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(Uuid::new_v4().to_string())
                .bind(item_id)
                .bind(sub.stream_index)
                .bind(fp)
                .bind(&sub.codec)
                .bind(&sub.language)
                .bind(&sub.title)
                .bind(if sub.is_default { 1 } else { 0 })
                .bind(if sub.is_forced { 1 } else { 0 })
                .execute(&mut *tx)
                .await?;
            }
        }

        // Delete any previously stored external subtitles that no longer exist on disk
        for (_, stale) in existing {
            sqlx::query("DELETE FROM media_subtitles WHERE id = ?")
                .bind(&stale.id)
                .execute(&mut *tx)
                .await?;
        }

        tx.commit().await?;
        Ok(true)
    }

    pub async fn update_item_thumb_key(&self, item_id: &str, thumb_key: &str) -> Result<()> {
        let _guard = self.write_lock.lock().await;
        sqlx::query("UPDATE media_items SET thumb_key = ? WHERE id = ?")
            .bind(thumb_key)
            .bind(item_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_all_libraries(&self) -> Result<Vec<Library>> {
        let rows = sqlx::query(
            "SELECT l.id, l.name, l.root_path, l.kind, l.created_at, l.last_scanned_at,
                    (SELECT COUNT(*) FROM media_items m WHERE m.library_id = l.id) AS item_count
             FROM libraries l ORDER BY l.name COLLATE NOCASE ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(Self::row_to_library).collect()
    }

    pub async fn list_items_missing_thumbs(
        &self,
        library_id: &str,
    ) -> Result<Vec<(String, String, Option<i64>)>> {
        let rows = sqlx::query(
            "SELECT id, source_path, duration_ms FROM media_items WHERE library_id = ? AND thumb_key IS NULL",
        )
        .bind(library_id)
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push((
                r.try_get("id")?,
                r.try_get("source_path")?,
                r.try_get("duration_ms")?,
            ));
        }
        Ok(out)
    }

    pub async fn prune_missing_items(
        &self,
        library_id: &str,
        seen_rel_paths: &HashSet<String>,
    ) -> Result<u64> {
        let rows = sqlx::query("SELECT id, rel_path FROM media_items WHERE library_id = ?")
            .bind(library_id)
            .fetch_all(&self.pool)
            .await?;

        let mut removed = 0u64;
        for row in rows {
            let id: String = row.try_get("id")?;
            let rel_path: String = row.try_get("rel_path")?;
            if !seen_rel_paths.contains(&rel_path) {
                sqlx::query("DELETE FROM media_items WHERE id = ?")
                    .bind(&id)
                    .execute(&self.pool)
                    .await?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    // ---------------- Folder-First Browsing, Search & Detail (ACL Enforced) ----------------

    pub async fn browse_library(
        &self,
        user: &User,
        library_id: &str,
        rel_dir: &str,
        mode: &str,
        filter_q: Option<&str>,
        sort: &str,
        category: &str,
    ) -> Result<BrowseResponse> {
        self.browse_unified(
            user,
            Some(library_id),
            rel_dir,
            mode,
            filter_q,
            sort,
            category,
        )
        .await
    }

    /// Unified browsing across ALL authorized libraries (when `library_id` is `None`)
    /// or scoped to a single source library (when `library_id` is `Some`), supporting
    /// Smart 1-file folder unwrapping, nested directory browsing, recursive flattening,
    /// `uncategorized` filtering, and `recent` (newest file `mtime_secs` first) sorting.
    #[allow(clippy::too_many_arguments)]
    pub async fn browse_unified(
        &self,
        user: &User,
        library_id: Option<&str>,
        rel_dir: &str,
        mode: &str,
        filter_q: Option<&str>,
        sort: &str,
        category: &str,
    ) -> Result<BrowseResponse> {
        let library = if let Some(lib_id) = library_id {
            if !self.user_can_access_library(user, lib_id).await? {
                return Err(PrismError::Forbidden(
                    "no access to this library".to_string(),
                ));
            }
            Some(
                self.get_library_by_id(lib_id)
                    .await?
                    .ok_or_else(|| PrismError::NotFound("library not found".to_string()))?,
            )
        } else {
            None
        };

        let current_path = if library.is_some() {
            normalize_rel_dir(rel_dir)
        } else {
            String::new()
        };
        let effective_mode = match mode {
            "folders" | "flat" => mode,
            _ => "smart",
        };
        let q_lower = filter_q
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

        let order_clause = match sort {
            "recent" => "m.mtime_secs DESC, m.updated_at DESC, m.file_name COLLATE NOCASE ASC",
            "size" => "m.file_size DESC, m.file_name COLLATE NOCASE ASC",
            "duration" => "COALESCE(m.duration_ms, 0) DESC, m.file_name COLLATE NOCASE ASC",
            _ => "m.display_title COLLATE NOCASE ASC, m.file_name COLLATE NOCASE ASC",
        };

        let folder_overrides = self.load_folder_overrides(library_id).await?;
        let only_uncategorized = category == "uncategorized";
        let (categorized_items, categorized_folders): (HashSet<String>, Vec<(String, String)>) =
            if only_uncategorized {
                let item_ids: Vec<String> = sqlx::query_scalar(
                    "SELECT DISTINCT gi.media_item_id
                     FROM media_group_items gi
                     INNER JOIN media_groups g ON g.id = gi.group_id
                     WHERE g.user_id = ?",
                )
                .bind(&user.id)
                .fetch_all(&self.pool)
                .await?;

                let folder_rows = sqlx::query(
                    "SELECT DISTINCT gf.library_id, gf.folder_path
                     FROM media_group_folders gf
                     INNER JOIN media_groups g ON g.id = gf.group_id
                     WHERE g.user_id = ?",
                )
                .bind(&user.id)
                .fetch_all(&self.pool)
                .await?;

                let mut folder_list = Vec::with_capacity(folder_rows.len());
                for r in folder_rows {
                    folder_list.push((
                        r.try_get::<String, _>("library_id")?,
                        r.try_get::<String, _>("folder_path")?,
                    ));
                }
                (item_ids.into_iter().collect(), folder_list)
            } else {
                (HashSet::new(), Vec::new())
            };

        let rows = if let Some(lib_id) = library_id {
            let sql = format!(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.mtime_secs, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM media_items m
                 INNER JOIN libraries l ON l.id = m.library_id
                 LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
                 WHERE m.library_id = ?
                 ORDER BY {order_clause}"
            );
            sqlx::query(&sql)
                .bind(&user.id)
                .bind(lib_id)
                .fetch_all(&self.pool)
                .await?
        } else if user.role == UserRole::Admin {
            let sql = format!(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.mtime_secs, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM media_items m
                 INNER JOIN libraries l ON l.id = m.library_id
                 LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
                 ORDER BY {order_clause}"
            );
            sqlx::query(&sql)
                .bind(&user.id)
                .fetch_all(&self.pool)
                .await?
        } else {
            let sql = format!(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.mtime_secs, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM media_items m
                 INNER JOIN libraries l ON l.id = m.library_id
                 INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = ?
                 LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
                 ORDER BY {order_clause}"
            );
            sqlx::query(&sql)
                .bind(&user.id)
                .bind(&user.id)
                .fetch_all(&self.pool)
                .await?
        };

        let prefix = if current_path.is_empty() {
            String::new()
        } else {
            format!("{current_path}/")
        };

        struct FolderAcc {
            library_id: String,
            library_name: Option<String>,
            name: String,
            item_count: i64,
            total_size: i64,
            max_mtime: i64,
            max_duration: i64,
            max_width: Option<i32>,
            max_height: Option<i32>,
            video_codec: Option<String>,
            hdr_format: Option<String>,
            year: Option<i32>,
            is_bluray: bool,
            subfolders: HashSet<String>,
            cover_item_id: Option<String>,
            first_item: Option<(MediaItemSummary, i64)>,
        }

        let mut direct_items: Vec<(MediaItemSummary, i64)> = Vec::new();
        let mut flat_items: Vec<MediaItemSummary> = Vec::new();
        let mut folders_map: BTreeMap<(String, String), FolderAcc> = BTreeMap::new();
        let mut total_items_in_subtree: i64 = 0;

        for row in rows {
            let mtime_secs: i64 = row.try_get("mtime_secs")?;
            let item = Self::row_to_item_summary(&row)?;
            let in_subtree = current_path.is_empty()
                || item.dir_path == current_path
                || item.dir_path.starts_with(&prefix);
            if !in_subtree {
                continue;
            }

            if only_uncategorized {
                if categorized_items.contains(&item.id) {
                    continue;
                }
                let in_categorized_folder = categorized_folders.iter().any(|(lib, fpath)| {
                    item.library_id == *lib
                        && (item.dir_path == *fpath
                            || (item.dir_path.len() > fpath.len()
                                && item.dir_path.starts_with(fpath.as_str())
                                && item.dir_path.as_bytes()[fpath.len()] == b'/'))
                });
                if in_categorized_folder {
                    continue;
                }
            }

            if let Some(ref q) = q_lower {
                let folder_override_match = folder_overrides
                    .get(&(item.library_id.clone(), item.dir_path.clone()))
                    .map(|ov| ov.matches_query(q))
                    .unwrap_or(false);
                let matches = item.display_title.to_lowercase().contains(q)
                    || item
                        .original_title
                        .as_deref()
                        .map(|s| s.to_lowercase().contains(q))
                        .unwrap_or(false)
                    || item
                        .version_note
                        .as_deref()
                        .map(|s| s.to_lowercase().contains(q))
                        .unwrap_or(false)
                    || item
                        .version_tags
                        .iter()
                        .any(|t| t.to_lowercase().contains(q))
                    || item.file_name.to_lowercase().contains(q)
                    || item.rel_path.to_lowercase().contains(q)
                    || folder_override_match;
                if !matches {
                    continue;
                }
            }

            total_items_in_subtree += 1;

            if effective_mode == "flat" {
                flat_items.push(item);
                continue;
            }

            if item.dir_path == current_path {
                direct_items.push((item, mtime_secs));
            } else {
                let remainder = if current_path.is_empty() {
                    item.dir_path.as_str()
                } else {
                    &item.dir_path[prefix.len()..]
                };
                let mut parts = remainder.split('/');
                if let Some(child_folder) = parts.next() {
                    if !child_folder.is_empty() {
                        let nested_sub = parts.next().map(str::to_string);
                        let key = (item.library_id.clone(), child_folder.to_lowercase());
                        let acc = folders_map.entry(key).or_insert_with(|| FolderAcc {
                            library_id: item.library_id.clone(),
                            library_name: item.library_name.clone(),
                            name: child_folder.to_string(),
                            item_count: 0,
                            total_size: 0,
                            max_mtime: 0,
                            max_duration: 0,
                            max_width: None,
                            max_height: None,
                            video_codec: None,
                            hdr_format: None,
                            year: None,
                            is_bluray: false,
                            subfolders: HashSet::new(),
                            cover_item_id: None,
                            first_item: None,
                        });
                        acc.item_count += 1;
                        acc.total_size += item.file_size;
                        acc.max_mtime = acc.max_mtime.max(mtime_secs);
                        acc.max_duration = acc.max_duration.max(item.duration_ms.unwrap_or(0));
                        if let (Some(w), Some(h)) = (item.width, item.height) {
                            if acc.max_height.map(|mh| h > mh).unwrap_or(true) {
                                acc.max_width = Some(w);
                                acc.max_height = Some(h);
                            }
                        }
                        if acc.video_codec.is_none() {
                            acc.video_codec = item.video_codec.clone();
                        }
                        if let Some(ref hdr) = item.hdr_format {
                            acc.hdr_format = merge_hdr_label(acc.hdr_format.as_deref(), hdr);
                        }
                        if acc.year.is_none() {
                            acc.year = item.year;
                        }
                        if item.is_bluray {
                            acc.is_bluray = true;
                        }
                        if let Some(sub) = nested_sub {
                            acc.subfolders.insert(sub.to_lowercase());
                        }
                        if acc.cover_item_id.is_none() && (item.has_poster || item.has_thumb) {
                            acc.cover_item_id = Some(item.id.clone());
                        }
                        if acc.first_item.is_none() {
                            acc.first_item = Some((item, mtime_secs));
                        }
                    }
                }
            }
        }

        let mut folders_with_meta: Vec<(FolderEntry, i64, i64, i64)> = Vec::new();
        let mut items_with_mtime = direct_items;

        if effective_mode != "flat" {
            for acc in folders_map.into_values() {
                if effective_mode == "smart" && acc.item_count == 1 {
                    if let Some((single, mt)) = acc.first_item {
                        items_with_mtime.push((single, mt));
                        continue;
                    }
                }

                let path = if current_path.is_empty() {
                    acc.name.clone()
                } else {
                    format!("{current_path}/{}", acc.name)
                };
                let parsed = parse_media_name(&acc.name);
                let ov = folder_overrides.get(&(acc.library_id.clone(), path.clone()));
                let display_name = ov
                    .and_then(|o| o.custom_title.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(parsed.display_title);
                let original_name = ov
                    .and_then(|o| o.custom_original_title.clone())
                    .filter(|s| !s.is_empty())
                    .or(parsed.secondary_title)
                    .filter(|s| !eq_normalized(&display_name, s));

                let hdr_hint = extract_hdr_hint(&acc.name);
                let effective_hdr = match (hdr_hint, acc.hdr_format) {
                    (Some(h), _) if h.contains('+') => Some(h),
                    (Some(h), Some(p)) => merge_hdr_label(Some(&p), &h),
                    (Some(h), None) => Some(h),
                    (None, p) => p,
                };

                folders_with_meta.push((
                    FolderEntry {
                        library_id: acc.library_id,
                        library_name: acc.library_name,
                        name: acc.name,
                        display_name,
                        original_name,
                        custom_title: ov.and_then(|o| o.custom_title.clone()),
                        custom_original_title: ov.and_then(|o| o.custom_original_title.clone()),
                        version_note: ov.and_then(|o| o.version_note.clone()),
                        version_tags: parsed.version_tags,
                        year: parsed.year.or(acc.year),
                        total_size: acc.total_size,
                        width: acc.max_width,
                        height: acc.max_height,
                        video_codec: acc.video_codec,
                        hdr_format: effective_hdr,
                        is_bluray: acc.is_bluray,
                        path,
                        item_count: acc.item_count,
                        subfolder_count: acc.subfolders.len() as i64,
                        cover_item_id: acc.cover_item_id,
                        single_item: if acc.item_count == 1 {
                            acc.first_item.map(|(s, _)| s)
                        } else {
                            None
                        },
                    },
                    acc.max_mtime,
                    acc.total_size,
                    acc.max_duration,
                ));
            }

            match sort {
                "recent" => {
                    folders_with_meta.sort_by(|a, b| b.1.cmp(&a.1));
                    items_with_mtime.sort_by(|a, b| b.1.cmp(&a.1));
                }
                "size" => {
                    folders_with_meta.sort_by(|a, b| b.2.cmp(&a.2));
                    items_with_mtime.sort_by(|a, b| b.0.file_size.cmp(&a.0.file_size));
                }
                "duration" => {
                    folders_with_meta.sort_by(|a, b| b.3.cmp(&a.3));
                    items_with_mtime.sort_by(|a, b| {
                        b.0.duration_ms
                            .unwrap_or(0)
                            .cmp(&a.0.duration_ms.unwrap_or(0))
                    });
                }
                _ => {
                    folders_with_meta.sort_by(|a, b| {
                        a.0.display_name
                            .to_lowercase()
                            .cmp(&b.0.display_name.to_lowercase())
                    });
                    items_with_mtime.sort_by(|a, b| {
                        a.0.display_title
                            .to_lowercase()
                            .cmp(&b.0.display_title.to_lowercase())
                    });
                }
            }
        }

        let folders = folders_with_meta.into_iter().map(|(f, _, _, _)| f).collect();
        let items = if effective_mode == "flat" {
            flat_items
        } else {
            items_with_mtime.into_iter().map(|(i, _)| i).collect()
        };

        let mut breadcrumbs = Vec::new();
        let mut current_folder = None;
        if let Some(ref lib) = library {
            breadcrumbs.push(Breadcrumb {
                name: lib.name.clone(),
                path: String::new(),
            });
            if !current_path.is_empty() {
                let mut acc = String::new();
                for part in current_path.split('/') {
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(part);
                    let ov = folder_overrides.get(&(lib.id.clone(), acc.clone()));
                    let (clean_part, _) = parse_display_title(part);
                    let label = ov
                        .and_then(|o| o.custom_title.clone())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(clean_part);
                    breadcrumbs.push(Breadcrumb {
                        name: label,
                        path: acc.clone(),
                    });
                }

                let leaf_raw = current_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&current_path)
                    .to_string();
                let parsed = parse_media_name(&leaf_raw);
                let ov = folder_overrides.get(&(lib.id.clone(), current_path.clone()));
                let display_name = ov
                    .and_then(|o| o.custom_title.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(parsed.display_title);
                let original_name = ov
                    .and_then(|o| o.custom_original_title.clone())
                    .filter(|s| !s.is_empty())
                    .or(parsed.secondary_title)
                    .filter(|s| !eq_normalized(&display_name, s));
                current_folder = Some(FolderOverrideInfo {
                    library_id: lib.id.clone(),
                    folder_path: current_path.clone(),
                    raw_name: leaf_raw,
                    display_name,
                    original_name,
                    custom_title: ov.and_then(|o| o.custom_title.clone()),
                    custom_original_title: ov.and_then(|o| o.custom_original_title.clone()),
                    version_note: ov.and_then(|o| o.version_note.clone()),
                    version_tags: parsed.version_tags,
                });
            }
        }

        Ok(BrowseResponse {
            library,
            current_path,
            current_folder,
            mode: effective_mode.to_string(),
            breadcrumbs,
            folders,
            items,
            total_items_in_subtree,
        })
    }

    /// Returns a nested directory tree for multi-item folders so messy multi-level hierarchies
    /// can be navigated effortlessly in the left folder sidebar.
    pub async fn get_folder_tree(
        &self,
        user: &User,
        library_id: &str,
    ) -> Result<Vec<FolderTreeNode>> {
        if !self.user_can_access_library(user, library_id).await? {
            return Err(PrismError::Forbidden(
                "no access to this library".to_string(),
            ));
        }

        let rows = sqlx::query(
            "SELECT dir_path, COUNT(*) AS cnt FROM media_items WHERE library_id = ? AND dir_path != '' GROUP BY dir_path",
        )
        .bind(library_id)
        .fetch_all(&self.pool)
        .await?;

        // Accumulate recursive counts per folder path
        let mut counts: BTreeMap<String, i64> = BTreeMap::new();
        for row in rows {
            let dir_path: String = row.try_get("dir_path")?;
            let cnt: i64 = row.try_get("cnt")?;
            let mut acc = String::new();
            for seg in dir_path.split('/') {
                if seg.is_empty() {
                    continue;
                }
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(seg);
                *counts.entry(acc.clone()).or_insert(0) += cnt;
            }
        }

        let overrides = self.load_folder_overrides(Some(library_id)).await?;

        fn build_children(
            library_id: &str,
            parent: &str,
            counts: &BTreeMap<String, i64>,
            overrides: &HashMap<(String, String), FolderOverrideRow>,
        ) -> Vec<FolderTreeNode> {
            let prefix = if parent.is_empty() {
                String::new()
            } else {
                format!("{parent}/")
            };
            let mut nodes = Vec::new();
            for (path, &item_count) in counts {
                // Skip single-file leaf wrappers in the tree sidebar so the tree stays concise
                if item_count <= 1 {
                    continue;
                }
                if !parent.is_empty() && !path.starts_with(&prefix) {
                    continue;
                }
                let rem = if parent.is_empty() {
                    path.as_str()
                } else {
                    &path[prefix.len()..]
                };
                if rem.is_empty() || rem.contains('/') {
                    continue;
                }
                let (parsed_name, _) = parse_display_title(rem);
                let display_name = overrides
                    .get(&(library_id.to_string(), path.clone()))
                    .and_then(|o| o.custom_title.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(parsed_name);
                nodes.push(FolderTreeNode {
                    name: rem.to_string(),
                    display_name,
                    path: path.clone(),
                    item_count,
                    children: build_children(library_id, path, counts, overrides),
                });
            }
            nodes.sort_by(|a, b| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            });
            nodes
        }

        Ok(build_children(library_id, "", &counts, &overrides))
    }

    pub async fn search_items(
        &self,
        user: &User,
        query: &str,
        limit: i64,
    ) -> Result<Vec<MediaItemSummary>> {
        let pattern = format!("%{}%", query.trim());
        let rows = if user.role == UserRole::Admin {
            sqlx::query(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM media_items m
                 INNER JOIN libraries l ON l.id = m.library_id
                 LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
                 WHERE m.display_title LIKE ?
                    OR COALESCE(m.original_title, '') LIKE ?
                    OR COALESCE(m.custom_title, '') LIKE ?
                    OR COALESCE(m.custom_original_title, '') LIKE ?
                    OR COALESCE(m.version_note, '') LIKE ?
                    OR m.file_name LIKE ?
                    OR m.rel_path LIKE ?
                 ORDER BY m.display_title COLLATE NOCASE ASC
                 LIMIT ?",
            )
            .bind(&user.id)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM media_items m
                 INNER JOIN libraries l ON l.id = m.library_id
                 INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = ?
                 LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
                 WHERE m.display_title LIKE ?
                    OR COALESCE(m.original_title, '') LIKE ?
                    OR COALESCE(m.custom_title, '') LIKE ?
                    OR COALESCE(m.custom_original_title, '') LIKE ?
                    OR COALESCE(m.version_note, '') LIKE ?
                    OR m.file_name LIKE ?
                    OR m.rel_path LIKE ?
                 ORDER BY m.display_title COLLATE NOCASE ASC
                 LIMIT ?",
            )
            .bind(&user.id)
            .bind(&user.id)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(&pattern)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
        };

        rows.iter().map(Self::row_to_item_summary).collect()
    }

    pub async fn get_item_detail_for_user(
        &self,
        user: &User,
        item_id: &str,
    ) -> Result<MediaItemDetail> {
        let row = sqlx::query(
            "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                    m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                    m.hdr_format, m.container, m.bitrate, m.streams_json, m.chapters_json,
                    m.meta_status, m.display_title, m.original_title,
                    m.custom_title, m.custom_original_title, m.version_note,
                    m.year, m.overview, m.thumb_key, m.poster_key, m.backdrop_key, m.candidates_json,
                    p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                    p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                    p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
             FROM media_items m
             INNER JOIN libraries l ON l.id = m.library_id
             LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
             WHERE m.id = ?",
        )
        .bind(&user.id)
        .bind(item_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| PrismError::NotFound("media item not found".to_string()))?;

        let library_id: String = row.try_get("library_id")?;
        if !self.user_can_access_library(user, &library_id).await? {
            return Err(PrismError::NotFound("media item not found".to_string()));
        }

        let summary = Self::row_to_item_summary(&row)?;
        let streams_json: String = row.try_get("streams_json")?;
        let chapters_json: String = row.try_get("chapters_json")?;
        let streams: Vec<MediaStreamInfo> = serde_json::from_str(&streams_json).unwrap_or_default();
        let chapters: Vec<ChapterInfo> = serde_json::from_str(&chapters_json).unwrap_or_default();

        let sub_rows = sqlx::query(
            "SELECT id, media_item_id, source, stream_index, codec, language, title, is_default, is_forced
             FROM media_subtitles
             WHERE media_item_id = ?
             ORDER BY CASE source WHEN 'uploaded' THEN 0 WHEN 'external' THEN 1 ELSE 2 END,
                      stream_index ASC,
                      title COLLATE NOCASE ASC,
                      id ASC",
        )
        .bind(item_id)
        .fetch_all(&self.pool)
        .await?;

        let mut subtitles = Vec::with_capacity(sub_rows.len());
        for s in sub_rows {
            subtitles.push(SubtitleTrack {
                id: s.try_get("id")?,
                media_item_id: s.try_get("media_item_id")?,
                source: s.try_get("source")?,
                stream_index: s.try_get("stream_index")?,
                codec: s.try_get("codec")?,
                language: s.try_get("language")?,
                title: s.try_get("title")?,
                is_default: s.try_get::<i64, _>("is_default")? != 0,
                is_forced: s.try_get::<i64, _>("is_forced")? != 0,
            });
        }

        let backdrop_key: Option<String> = row.try_get("backdrop_key")?;
        let candidates_json: String = row.try_get("candidates_json")?;
        let candidates: Vec<MetadataCandidate> =
            serde_json::from_str(&candidates_json).unwrap_or_default();

        // Find next sibling media item in the same folder (for seamless episode auto-next)
        let next_item_id: Option<String> = sqlx::query_scalar(
            "SELECT id FROM media_items
             WHERE library_id = ? AND dir_path = ? AND file_name > ? COLLATE NOCASE
             ORDER BY file_name COLLATE NOCASE ASC LIMIT 1",
        )
        .bind(&summary.library_id)
        .bind(&summary.dir_path)
        .bind(&summary.file_name)
        .fetch_optional(&self.pool)
        .await?;

        Ok(MediaItemDetail {
            summary,
            bitrate: row.try_get("bitrate")?,
            overview: row.try_get("overview")?,
            has_backdrop: backdrop_key.is_some(),
            streams,
            chapters,
            subtitles,
            candidates,
            next_item_id,
        })
    }

    pub async fn get_subtitle_for_user(
        &self,
        user: &User,
        sub_id: &str,
    ) -> Result<(String, SubtitleTrack, Option<String>)> {
        let row = sqlx::query(
            "SELECT s.id, s.media_item_id, s.source, s.stream_index, s.file_path, s.codec,
                    s.language, s.title, s.is_default, s.is_forced,
                    m.library_id, m.source_path
             FROM media_subtitles s
             INNER JOIN media_items m ON m.id = s.media_item_id
             WHERE s.id = ?",
        )
        .bind(sub_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| PrismError::NotFound("subtitle not found".to_string()))?;

        let library_id: String = row.try_get("library_id")?;
        if !self.user_can_access_library(user, &library_id).await? {
            return Err(PrismError::NotFound("subtitle not found".to_string()));
        }

        let source_path: String = row.try_get("source_path")?;
        let file_path: Option<String> = row.try_get("file_path")?;
        let track = SubtitleTrack {
            id: row.try_get("id")?,
            media_item_id: row.try_get("media_item_id")?,
            source: row.try_get("source")?,
            stream_index: row.try_get("stream_index")?,
            codec: row.try_get("codec")?,
            language: row.try_get("language")?,
            title: row.try_get("title")?,
            is_default: row.try_get::<i64, _>("is_default")? != 0,
            is_forced: row.try_get::<i64, _>("is_forced")? != 0,
        };
        Ok((source_path, track, file_path))
    }

    pub async fn list_embedded_subtitles_for_item(
        &self,
        item_id: &str,
    ) -> Result<Vec<SubtitleTrack>> {
        let rows = sqlx::query(
            "SELECT id, media_item_id, source, stream_index, codec, language, title, is_default, is_forced
             FROM media_subtitles
             WHERE media_item_id = ? AND source = 'embedded' AND stream_index IS NOT NULL
             ORDER BY stream_index ASC",
        )
        .bind(item_id)
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(SubtitleTrack {
                id: row.try_get("id")?,
                media_item_id: row.try_get("media_item_id")?,
                source: row.try_get("source")?,
                stream_index: row.try_get("stream_index")?,
                codec: row.try_get("codec")?,
                language: row.try_get("language")?,
                title: row.try_get("title")?,
                is_default: row.try_get::<i64, _>("is_default")? != 0,
                is_forced: row.try_get::<i64, _>("is_forced")? != 0,
            });
        }
        Ok(out)
    }

    pub async fn add_uploaded_subtitle(
        &self,
        user: &User,
        item_id: &str,
        file_path: &str,
        codec: &str,
        language: Option<&str>,
        title: Option<&str>,
    ) -> Result<SubtitleTrack> {
        let _ = self.get_item_source_path_for_user(user, item_id).await?;
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO media_subtitles (
                id, media_item_id, source, stream_index, file_path, codec, language, title, is_default, is_forced
            ) VALUES (?, ?, 'uploaded', NULL, ?, ?, ?, ?, 0, 0)",
        )
        .bind(&id)
        .bind(item_id)
        .bind(file_path)
        .bind(codec)
        .bind(language)
        .bind(title)
        .execute(&self.pool)
        .await?;

        Ok(SubtitleTrack {
            id,
            media_item_id: item_id.to_string(),
            source: "uploaded".to_string(),
            stream_index: None,
            codec: codec.to_string(),
            language: language.map(str::to_string),
            title: title.map(str::to_string),
            is_default: false,
            is_forced: false,
        })
    }

    // ---------------- Metadata & Artwork (Strictly inside /data) ----------------

    pub async fn get_item_artwork_for_user(
        &self,
        user: &User,
        item_id: &str,
    ) -> Result<(Option<String>, Option<String>)> {
        let row = sqlx::query(
            "SELECT library_id, poster_key, backdrop_key FROM media_items WHERE id = ?",
        )
        .bind(item_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| PrismError::NotFound("media item not found".to_string()))?;

        let library_id: String = row.try_get("library_id")?;
        if !self.user_can_access_library(user, &library_id).await? {
            return Err(PrismError::NotFound("media item not found".to_string()));
        }

        Ok((row.try_get("poster_key")?, row.try_get("backdrop_key")?))
    }

    pub async fn list_items_for_scraping(
        &self,
        library_id: &str,
    ) -> Result<Vec<(String, String, String, String, Option<i32>, String)>> {
        let rows = sqlx::query(
            "SELECT id, rel_path, source_path, display_title, year, meta_status
             FROM media_items WHERE library_id = ? AND meta_status != 'matched'",
        )
        .bind(library_id)
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push((
                r.try_get("id")?,
                r.try_get("rel_path")?,
                r.try_get("source_path")?,
                r.try_get("display_title")?,
                r.try_get("year")?,
                r.try_get("meta_status")?,
            ));
        }
        Ok(out)
    }

    pub async fn apply_metadata_match(
        &self,
        item_id: &str,
        title: &str,
        original_title: Option<&str>,
        year: Option<i32>,
        overview: Option<&str>,
        poster_key: Option<&str>,
        backdrop_key: Option<&str>,
        external_ids: &serde_json::Value,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let ext_json = serde_json::to_string(external_ids)?;
        let clean_orig = original_title
            .map(str::trim)
            .filter(|s| !s.is_empty() && !eq_normalized(title, s));
        sqlx::query(
            "UPDATE media_items SET
                meta_status = 'matched',
                display_title = ?,
                original_title = COALESCE(?, original_title),
                year = COALESCE(?, year),
                overview = ?,
                poster_key = COALESCE(?, poster_key),
                backdrop_key = COALESCE(?, backdrop_key),
                external_ids_json = ?,
                candidates_json = '[]',
                updated_at = ?
             WHERE id = ?",
        )
        .bind(title)
        .bind(clean_orig)
        .bind(year)
        .bind(overview)
        .bind(poster_key)
        .bind(backdrop_key)
        .bind(&ext_json)
        .bind(&now)
        .bind(item_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn save_metadata_candidates(
        &self,
        item_id: &str,
        candidates: &[MetadataCandidate],
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let cand_json = serde_json::to_string(candidates)?;
        let status = if candidates.is_empty() {
            "unmatched"
        } else {
            "pending_review"
        };
        sqlx::query(
            "UPDATE media_items SET meta_status = ?, candidates_json = ?, updated_at = ?
             WHERE id = ? AND meta_status != 'matched'",
        )
        .bind(status)
        .bind(&cand_json)
        .bind(&now)
        .bind(item_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn reset_item_metadata(
        &self,
        item_id: &str,
        fallback_title: &str,
        fallback_original_title: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE media_items SET
                meta_status = 'unmatched',
                display_title = ?,
                original_title = ?,
                overview = NULL,
                poster_key = NULL,
                backdrop_key = NULL,
                external_ids_json = '{}',
                candidates_json = '[]',
                updated_at = ?
             WHERE id = ?",
        )
        .bind(fallback_title)
        .bind(fallback_original_title)
        .bind(&now)
        .bind(item_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Updates user-locked bilingual display names and optional custom version note for an item.
    /// Empty or whitespace-only values clear the override and fall back to automatic naming.
    pub async fn update_item_naming(
        &self,
        item_id: &str,
        custom_title: Option<&str>,
        custom_original_title: Option<&str>,
        version_note: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let ct = custom_title.map(str::trim).filter(|s| !s.is_empty());
        let cot = custom_original_title
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let vn = version_note.map(str::trim).filter(|s| !s.is_empty());

        let res = sqlx::query(
            "UPDATE media_items SET
                custom_title = ?,
                custom_original_title = ?,
                version_note = ?,
                updated_at = ?
             WHERE id = ?",
        )
        .bind(ct)
        .bind(cot)
        .bind(vn)
        .bind(&now)
        .bind(item_id)
        .execute(&self.pool)
        .await?;

        if res.rows_affected() == 0 {
            return Err(PrismError::NotFound("media item not found".to_string()));
        }
        Ok(())
    }

    /// Updates user-locked bilingual display names and optional version note for a folder path.
    /// Clearing all three removes the override row cleanly.
    pub async fn update_folder_naming(
        &self,
        library_id: &str,
        folder_path: &str,
        custom_title: Option<&str>,
        custom_original_title: Option<&str>,
        version_note: Option<&str>,
    ) -> Result<()> {
        let normalized_path = normalize_rel_dir(folder_path);
        if normalized_path.is_empty() {
            return Err(PrismError::BadRequest(
                "folder_path cannot be empty".to_string(),
            ));
        }

        let ct = custom_title.map(str::trim).filter(|s| !s.is_empty());
        let cot = custom_original_title
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let vn = version_note.map(str::trim).filter(|s| !s.is_empty());

        if ct.is_none() && cot.is_none() && vn.is_none() {
            sqlx::query("DELETE FROM folder_overrides WHERE library_id = ? AND folder_path = ?")
                .bind(library_id)
                .bind(&normalized_path)
                .execute(&self.pool)
                .await?;
            return Ok(());
        }

        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO folder_overrides (library_id, folder_path, custom_title, custom_original_title, version_note, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(library_id, folder_path) DO UPDATE SET
                custom_title = excluded.custom_title,
                custom_original_title = excluded.custom_original_title,
                version_note = excluded.version_note,
                updated_at = excluded.updated_at",
        )
        .bind(library_id)
        .bind(&normalized_path)
        .bind(ct)
        .bind(cot)
        .bind(vn)
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn load_folder_overrides(
        &self,
        library_id: Option<&str>,
    ) -> Result<HashMap<(String, String), FolderOverrideRow>> {
        let rows = if let Some(lib_id) = library_id {
            sqlx::query(
                "SELECT library_id, folder_path, custom_title, custom_original_title, version_note
                 FROM folder_overrides WHERE library_id = ?",
            )
            .bind(lib_id)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT library_id, folder_path, custom_title, custom_original_title, version_note
                 FROM folder_overrides",
            )
            .fetch_all(&self.pool)
            .await?
        };

        let mut map = HashMap::with_capacity(rows.len());
        for r in rows {
            let lib_id: String = r.try_get("library_id")?;
            let folder_path: String = r.try_get("folder_path")?;
            map.insert(
                (lib_id, folder_path),
                FolderOverrideRow {
                    custom_title: r.try_get("custom_title")?,
                    custom_original_title: r.try_get("custom_original_title")?,
                    version_note: r.try_get("version_note")?,
                },
            );
        }
        Ok(map)
    }

    pub async fn list_pending_review_items(&self) -> Result<Vec<(MediaItemSummary, Vec<MetadataCandidate>)>> {
        let rows = sqlx::query(
            "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                    m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                    m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                    m.custom_title, m.custom_original_title, m.version_note,
                    m.year, m.thumb_key, m.poster_key, m.candidates_json,
                    NULL AS p_pos, NULL AS p_dur, NULL AS p_completed,
                    NULL AS p_sub_offset, NULL AS p_audio, NULL AS p_sub, NULL AS p_updated
             FROM media_items m
             INNER JOIN libraries l ON l.id = m.library_id
             WHERE m.meta_status = 'pending_review'
             ORDER BY m.updated_at DESC
             LIMIT 100",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let summary = Self::row_to_item_summary(&r)?;
            let cjson: String = r.try_get("candidates_json")?;
            let cands: Vec<MetadataCandidate> = serde_json::from_str(&cjson).unwrap_or_default();
            out.push((summary, cands));
        }
        Ok(out)
    }

    // ---------------- Server Settings ----------------

    pub async fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let val: Option<String> =
            sqlx::query_scalar("SELECT value FROM server_settings WHERE key = ?")
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(val)
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO server_settings (key, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(value)
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_all_settings(&self) -> Result<std::collections::HashMap<String, String>> {
        let rows = sqlx::query("SELECT key, value FROM server_settings")
            .fetch_all(&self.pool)
            .await?;
        let mut map = std::collections::HashMap::new();
        for r in rows {
            map.insert(r.try_get("key")?, r.try_get("value")?);
        }
        Ok(map)
    }

    pub async fn get_item_source_path_for_user(
        &self,
        user: &User,
        item_id: &str,
    ) -> Result<(String, Option<String>)> {
        let row = sqlx::query(
            "SELECT library_id, source_path, thumb_key FROM media_items WHERE id = ?",
        )
        .bind(item_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| PrismError::NotFound("media item not found".to_string()))?;

        let library_id: String = row.try_get("library_id")?;
        if !self.user_can_access_library(user, &library_id).await? {
            return Err(PrismError::NotFound("media item not found".to_string()));
        }

        Ok((row.try_get("source_path")?, row.try_get("thumb_key")?))
    }

    pub async fn get_item_sync_info_for_user(
        &self,
        user: &User,
        item_id: &str,
    ) -> Result<(String, bool)> {
        let row = sqlx::query(
            "SELECT library_id, source_path, is_bluray FROM media_items WHERE id = ?",
        )
        .bind(item_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| PrismError::NotFound("media item not found".to_string()))?;

        let library_id: String = row.try_get("library_id")?;
        if !self.user_can_access_library(user, &library_id).await? {
            return Err(PrismError::NotFound("media item not found".to_string()));
        }

        Ok((
            row.try_get("source_path")?,
            row.try_get::<i64, _>("is_bluray")? != 0,
        ))
    }

    pub async fn get_item_download_info_for_user(
        &self,
        user: &User,
        item_id: &str,
    ) -> Result<(String, String)> {
        let row = sqlx::query(
            "SELECT library_id, source_path, file_name FROM media_items WHERE id = ?",
        )
        .bind(item_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| PrismError::NotFound("media item not found".to_string()))?;

        let library_id: String = row.try_get("library_id")?;
        if !self.user_can_access_library(user, &library_id).await? {
            return Err(PrismError::NotFound("media item not found".to_string()));
        }

        Ok((row.try_get("source_path")?, row.try_get("file_name")?))
    }

    // ---------------- Per-User Media Groups (Collections) ----------------

    pub async fn list_groups_for_user(&self, user: &User) -> Result<Vec<MediaGroup>> {
        let rows = if user.role == UserRole::Admin {
            sqlx::query(
                "SELECT g.id, g.name, g.description, g.hide_from_continue_watching, g.created_at, g.updated_at,
                        (
                            (SELECT COUNT(*) FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             WHERE gi.group_id = g.id)
                            +
                            (SELECT COUNT(*) FROM media_group_folders gf
                             WHERE gf.group_id = g.id
                               AND EXISTS (
                                   SELECT 1 FROM media_items m
                                   WHERE m.library_id = gf.library_id
                                     AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                               ))
                        ) AS item_count,
                        COALESCE(
                            (SELECT gi.media_item_id FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             WHERE gi.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gi.added_at DESC
                             LIMIT 1),
                            (SELECT m.id FROM media_group_folders gf
                             INNER JOIN media_items m
                               ON m.library_id = gf.library_id
                              AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                             WHERE gf.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gf.added_at DESC
                             LIMIT 1)
                        ) AS cover_item_id
                 FROM media_groups g
                 WHERE g.user_id = ?
                 ORDER BY g.updated_at DESC, g.name COLLATE NOCASE ASC",
            )
            .bind(&user.id)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT g.id, g.name, g.description, g.hide_from_continue_watching, g.created_at, g.updated_at,
                        (
                            (SELECT COUNT(*) FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = g.user_id
                             WHERE gi.group_id = g.id)
                            +
                            (SELECT COUNT(*) FROM media_group_folders gf
                             INNER JOIN user_library_access a ON a.library_id = gf.library_id AND a.user_id = g.user_id
                             WHERE gf.group_id = g.id
                               AND EXISTS (
                                   SELECT 1 FROM media_items m
                                   WHERE m.library_id = gf.library_id
                                     AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                               ))
                        ) AS item_count,
                        COALESCE(
                            (SELECT gi.media_item_id FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = g.user_id
                             WHERE gi.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gi.added_at DESC
                             LIMIT 1),
                            (SELECT m.id FROM media_group_folders gf
                             INNER JOIN user_library_access a ON a.library_id = gf.library_id AND a.user_id = g.user_id
                             INNER JOIN media_items m
                               ON m.library_id = gf.library_id
                              AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                             WHERE gf.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gf.added_at DESC
                             LIMIT 1)
                        ) AS cover_item_id
                 FROM media_groups g
                 WHERE g.user_id = ?
                 ORDER BY g.updated_at DESC, g.name COLLATE NOCASE ASC",
            )
            .bind(&user.id)
            .fetch_all(&self.pool)
            .await?
        };

        rows.into_iter().map(Self::row_to_group).collect()
    }

    pub async fn get_group_for_user(
        &self,
        user: &User,
        group_id: &str,
    ) -> Result<Option<MediaGroup>> {
        let row = if user.role == UserRole::Admin {
            sqlx::query(
                "SELECT g.id, g.name, g.description, g.hide_from_continue_watching, g.created_at, g.updated_at,
                        (
                            (SELECT COUNT(*) FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             WHERE gi.group_id = g.id)
                            +
                            (SELECT COUNT(*) FROM media_group_folders gf
                             WHERE gf.group_id = g.id
                               AND EXISTS (
                                   SELECT 1 FROM media_items m
                                   WHERE m.library_id = gf.library_id
                                     AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                               ))
                        ) AS item_count,
                        COALESCE(
                            (SELECT gi.media_item_id FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             WHERE gi.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gi.added_at DESC
                             LIMIT 1),
                            (SELECT m.id FROM media_group_folders gf
                             INNER JOIN media_items m
                               ON m.library_id = gf.library_id
                              AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                             WHERE gf.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gf.added_at DESC
                             LIMIT 1)
                        ) AS cover_item_id
                 FROM media_groups g
                 WHERE g.id = ? AND g.user_id = ?",
            )
            .bind(group_id)
            .bind(&user.id)
            .fetch_optional(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT g.id, g.name, g.description, g.hide_from_continue_watching, g.created_at, g.updated_at,
                        (
                            (SELECT COUNT(*) FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = g.user_id
                             WHERE gi.group_id = g.id)
                            +
                            (SELECT COUNT(*) FROM media_group_folders gf
                             INNER JOIN user_library_access a ON a.library_id = gf.library_id AND a.user_id = g.user_id
                             WHERE gf.group_id = g.id
                               AND EXISTS (
                                   SELECT 1 FROM media_items m
                                   WHERE m.library_id = gf.library_id
                                     AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                               ))
                        ) AS item_count,
                        COALESCE(
                            (SELECT gi.media_item_id FROM media_group_items gi
                             INNER JOIN media_items m ON m.id = gi.media_item_id
                             INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = g.user_id
                             WHERE gi.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gi.added_at DESC
                             LIMIT 1),
                            (SELECT m.id FROM media_group_folders gf
                             INNER JOIN user_library_access a ON a.library_id = gf.library_id AND a.user_id = g.user_id
                             INNER JOIN media_items m
                               ON m.library_id = gf.library_id
                              AND (m.dir_path = gf.folder_path OR m.dir_path LIKE gf.folder_path || '/%')
                             WHERE gf.group_id = g.id
                             ORDER BY (CASE WHEN m.poster_key IS NOT NULL OR m.thumb_key IS NOT NULL THEN 0 ELSE 1 END) ASC,
                                      gf.added_at DESC
                             LIMIT 1)
                        ) AS cover_item_id
                 FROM media_groups g
                 WHERE g.id = ? AND g.user_id = ?",
            )
            .bind(group_id)
            .bind(&user.id)
            .fetch_optional(&self.pool)
            .await?
        };

        row.map(Self::row_to_group).transpose()
    }

    pub async fn create_group(
        &self,
        user: &User,
        name: &str,
        description: Option<&str>,
        hide_from_continue_watching: bool,
    ) -> Result<MediaGroup> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(PrismError::BadRequest(
                "group name cannot be empty".to_string(),
            ));
        }
        if trimmed.chars().count() > 100 {
            return Err(PrismError::BadRequest(
                "group name cannot exceed 100 characters".to_string(),
            ));
        }
        let desc = description
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();

        let res = sqlx::query(
            "INSERT INTO media_groups (id, user_id, name, description, hide_from_continue_watching, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&user.id)
        .bind(trimmed)
        .bind(desc)
        .bind(if hide_from_continue_watching { 1 } else { 0 })
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await;

        if let Err(e) = res {
            if let sqlx::Error::Database(ref db_err) = e {
                if db_err.is_unique_violation() {
                    return Err(PrismError::Conflict(format!(
                        "group '{trimmed}' already exists"
                    )));
                }
            }
            return Err(e.into());
        }

        self.get_group_for_user(user, &id)
            .await?
            .ok_or_else(|| PrismError::Internal("newly created group not found".to_string()))
    }

    pub async fn update_group(
        &self,
        user: &User,
        group_id: &str,
        name: &str,
        description: Option<&str>,
        hide_from_continue_watching: Option<bool>,
    ) -> Result<MediaGroup> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(PrismError::BadRequest(
                "group name cannot be empty".to_string(),
            ));
        }
        if trimmed.chars().count() > 100 {
            return Err(PrismError::BadRequest(
                "group name cannot exceed 100 characters".to_string(),
            ));
        }
        let desc = description
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let now = Utc::now().to_rfc3339();

        let res = if let Some(hide) = hide_from_continue_watching {
            sqlx::query(
                "UPDATE media_groups SET name = ?, description = ?, hide_from_continue_watching = ?, updated_at = ?
                 WHERE id = ? AND user_id = ?",
            )
            .bind(trimmed)
            .bind(desc)
            .bind(if hide { 1 } else { 0 })
            .bind(&now)
            .bind(group_id)
            .bind(&user.id)
            .execute(&self.pool)
            .await
        } else {
            sqlx::query(
                "UPDATE media_groups SET name = ?, description = ?, updated_at = ?
                 WHERE id = ? AND user_id = ?",
            )
            .bind(trimmed)
            .bind(desc)
            .bind(&now)
            .bind(group_id)
            .bind(&user.id)
            .execute(&self.pool)
            .await
        };

        match res {
            Ok(done) => {
                if done.rows_affected() == 0 {
                    return Err(PrismError::NotFound("group not found".to_string()));
                }
            }
            Err(e) => {
                if let sqlx::Error::Database(ref db_err) = e {
                    if db_err.is_unique_violation() {
                        return Err(PrismError::Conflict(format!(
                            "group '{trimmed}' already exists"
                        )));
                    }
                }
                return Err(e.into());
            }
        }

        self.get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))
    }

    pub async fn delete_group(&self, user: &User, group_id: &str) -> Result<()> {
        let res = sqlx::query("DELETE FROM media_groups WHERE id = ? AND user_id = ?")
            .bind(group_id)
            .bind(&user.id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(PrismError::NotFound("group not found".to_string()));
        }
        Ok(())
    }

    pub async fn list_group_items(
        &self,
        user: &User,
        group_id: &str,
        filter_q: Option<&str>,
        sort: &str,
    ) -> Result<GroupItemsResponse> {
        let group = self
            .get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))?;

        let order_clause = match sort {
            "recent" => "gi.added_at DESC, m.file_name COLLATE NOCASE ASC",
            "size" => "m.file_size DESC, m.file_name COLLATE NOCASE ASC",
            "duration" => "COALESCE(m.duration_ms, 0) DESC, m.file_name COLLATE NOCASE ASC",
            _ => "m.display_title COLLATE NOCASE ASC, m.file_name COLLATE NOCASE ASC",
        };

        let rows = if user.role == UserRole::Admin {
            let sql = format!(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM media_group_items gi
                 INNER JOIN media_items m ON m.id = gi.media_item_id
                 INNER JOIN libraries l ON l.id = m.library_id
                 LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
                 WHERE gi.group_id = ?
                 ORDER BY {order_clause}"
            );
            sqlx::query(&sql)
                .bind(&user.id)
                .bind(group_id)
                .fetch_all(&self.pool)
                .await?
        } else {
            let sql = format!(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM media_group_items gi
                 INNER JOIN media_items m ON m.id = gi.media_item_id
                 INNER JOIN libraries l ON l.id = m.library_id
                 INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = ?
                 LEFT JOIN user_progress p ON p.media_item_id = m.id AND p.user_id = ?
                 WHERE gi.group_id = ?
                 ORDER BY {order_clause}"
            );
            sqlx::query(&sql)
                .bind(&user.id)
                .bind(&user.id)
                .bind(group_id)
                .fetch_all(&self.pool)
                .await?
        };

        let q_lower = filter_q
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());

        let mut items = Vec::with_capacity(rows.len());
        for row in &rows {
            let item = Self::row_to_item_summary(row)?;
            if let Some(ref q) = q_lower {
                let matches = item.display_title.to_lowercase().contains(q)
                    || item
                        .original_title
                        .as_deref()
                        .map(|s| s.to_lowercase().contains(q))
                        .unwrap_or(false)
                    || item
                        .version_note
                        .as_deref()
                        .map(|s| s.to_lowercase().contains(q))
                        .unwrap_or(false)
                    || item
                        .version_tags
                        .iter()
                        .any(|t| t.to_lowercase().contains(q))
                    || item.file_name.to_lowercase().contains(q)
                    || item.rel_path.to_lowercase().contains(q);
                if !matches {
                    continue;
                }
            }
            items.push(item);
        }

        if sort == "name" {
            items.sort_by(|a, b| {
                a.display_title
                    .to_lowercase()
                    .cmp(&b.display_title.to_lowercase())
            });
        }

        // Load folder-level entries in this group (preserving them as FolderCard entries)
        let folder_entries_rows = if user.role == UserRole::Admin {
            sqlx::query(
                "SELECT gf.library_id, l.name AS library_name, gf.folder_path, gf.added_at
                 FROM media_group_folders gf
                 INNER JOIN libraries l ON l.id = gf.library_id
                 WHERE gf.group_id = ?
                 ORDER BY gf.added_at DESC",
            )
            .bind(group_id)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT gf.library_id, l.name AS library_name, gf.folder_path, gf.added_at
                 FROM media_group_folders gf
                 INNER JOIN libraries l ON l.id = gf.library_id
                 INNER JOIN user_library_access a ON a.library_id = gf.library_id AND a.user_id = ?
                 WHERE gf.group_id = ?
                 ORDER BY gf.added_at DESC",
            )
            .bind(&user.id)
            .bind(group_id)
            .fetch_all(&self.pool)
            .await?
        };

        let folder_overrides = self.load_folder_overrides(None).await?;
        let mut folders_with_sort: Vec<(FolderEntry, String, i64, i64)> = Vec::new();

        for gf in folder_entries_rows {
            let lib_id: String = gf.try_get("library_id")?;
            let lib_name: Option<String> = gf.try_get("library_name").ok();
            let folder_path: String = gf.try_get("folder_path")?;
            let added_at: String = gf.try_get("added_at")?;
            let prefix_like = format!("{folder_path}/%");

            let child_rows = sqlx::query(
                "SELECT id, dir_path, file_name, is_bluray, file_size, duration_ms,
                        width, height, video_codec, hdr_format, year, thumb_key, poster_key
                 FROM media_items
                 WHERE library_id = ? AND (dir_path = ? OR dir_path LIKE ?)
                 ORDER BY mtime_secs DESC, file_name COLLATE NOCASE ASC",
            )
            .bind(&lib_id)
            .bind(&folder_path)
            .bind(&prefix_like)
            .fetch_all(&self.pool)
            .await?;

            if child_rows.is_empty() {
                continue;
            }

            let mut item_count = 0i64;
            let mut total_size = 0i64;
            let mut max_duration = 0i64;
            let mut max_width: Option<i32> = None;
            let mut max_height: Option<i32> = None;
            let mut video_codec: Option<String> = None;
            let mut hdr_format: Option<String> = None;
            let mut year: Option<i32> = None;
            let mut is_bluray = false;
            let mut subfolders: HashSet<String> = HashSet::new();
            let mut cover_item_id: Option<String> = None;

            let sub_prefix = format!("{folder_path}/");
            for cr in &child_rows {
                item_count += 1;
                let fs: i64 = cr.try_get("file_size")?;
                total_size += fs;
                let dur: Option<i64> = cr.try_get("duration_ms")?;
                max_duration = max_duration.max(dur.unwrap_or(0));
                let w: Option<i32> = cr.try_get("width")?;
                let h: Option<i32> = cr.try_get("height")?;
                if let (Some(w), Some(h)) = (w, h) {
                    if max_height.map(|mh| h > mh).unwrap_or(true) {
                        max_width = Some(w);
                        max_height = Some(h);
                    }
                }
                if video_codec.is_none() {
                    video_codec = cr.try_get("video_codec")?;
                }
                if let Some(hdr) = cr.try_get::<Option<String>, _>("hdr_format")? {
                    hdr_format = merge_hdr_label(hdr_format.as_deref(), &hdr);
                }
                if year.is_none() {
                    year = cr.try_get("year")?;
                }
                if cr.try_get::<i64, _>("is_bluray")? != 0 {
                    is_bluray = true;
                }
                let child_dir: String = cr.try_get("dir_path")?;
                if let Some(rest) = child_dir.strip_prefix(&sub_prefix) {
                    if let Some(sub) = rest.split('/').next() {
                        if !sub.is_empty() {
                            subfolders.insert(sub.to_lowercase());
                        }
                    }
                }
                let has_art = cr.try_get::<Option<String>, _>("poster_key")?.is_some()
                    || cr.try_get::<Option<String>, _>("thumb_key")?.is_some();
                if cover_item_id.is_none() && has_art {
                    cover_item_id = Some(cr.try_get("id")?);
                }
            }

            let leaf_name = folder_path
                .rsplit('/')
                .next()
                .unwrap_or(&folder_path)
                .to_string();
            let parsed = parse_media_name(&leaf_name);
            let ov = folder_overrides.get(&(lib_id.clone(), folder_path.clone()));
            let display_name = ov
                .and_then(|o| o.custom_title.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or(parsed.display_title);
            let original_name = ov
                .and_then(|o| o.custom_original_title.clone())
                .filter(|s| !s.is_empty())
                .or(parsed.secondary_title)
                .filter(|s| !eq_normalized(&display_name, s));
            let version_note = ov.and_then(|o| o.version_note.clone());

            if let Some(ref q) = q_lower {
                let matches = display_name.to_lowercase().contains(q)
                    || original_name
                        .as_deref()
                        .map(|s| s.to_lowercase().contains(q))
                        .unwrap_or(false)
                    || version_note
                        .as_deref()
                        .map(|s| s.to_lowercase().contains(q))
                        .unwrap_or(false)
                    || parsed
                        .version_tags
                        .iter()
                        .any(|t| t.to_lowercase().contains(q))
                    || folder_path.to_lowercase().contains(q);
                if !matches {
                    continue;
                }
            }

            let hdr_hint = extract_hdr_hint(&leaf_name);
            let effective_hdr = match (hdr_hint, hdr_format) {
                (Some(h), _) if h.contains('+') => Some(h),
                (Some(h), Some(p)) => merge_hdr_label(Some(&p), &h),
                (Some(h), None) => Some(h),
                (None, p) => p,
            };

            folders_with_sort.push((
                FolderEntry {
                    library_id: lib_id,
                    library_name: lib_name,
                    name: leaf_name,
                    display_name,
                    original_name,
                    custom_title: ov.and_then(|o| o.custom_title.clone()),
                    custom_original_title: ov.and_then(|o| o.custom_original_title.clone()),
                    version_note,
                    version_tags: parsed.version_tags,
                    year: parsed.year.or(year),
                    total_size,
                    width: max_width,
                    height: max_height,
                    video_codec,
                    hdr_format: effective_hdr,
                    is_bluray,
                    path: folder_path,
                    item_count,
                    subfolder_count: subfolders.len() as i64,
                    cover_item_id,
                    single_item: None,
                },
                added_at,
                total_size,
                max_duration,
            ));
        }

        match sort {
            "size" => folders_with_sort.sort_by(|a, b| b.2.cmp(&a.2)),
            "duration" => folders_with_sort.sort_by(|a, b| b.3.cmp(&a.3)),
            "name" => folders_with_sort.sort_by(|a, b| {
                a.0.display_name
                    .to_lowercase()
                    .cmp(&b.0.display_name.to_lowercase())
            }),
            _ => folders_with_sort.sort_by(|a, b| b.1.cmp(&a.1)),
        }

        let folders = folders_with_sort.into_iter().map(|(f, _, _, _)| f).collect();

        Ok(GroupItemsResponse {
            group,
            folders,
            items,
        })
    }

    pub async fn add_items_to_group(
        &self,
        user: &User,
        group_id: &str,
        item_ids: &[String],
    ) -> Result<MediaGroup> {
        // Verify group ownership
        let _ = self
            .get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))?;

        // Verify ACL for every item before mutating
        for item_id in item_ids {
            let _ = self.get_item_source_path_for_user(user, item_id).await?;
        }

        let now = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;
        for item_id in item_ids {
            sqlx::query(
                "INSERT OR IGNORE INTO media_group_items (group_id, media_item_id, added_at)
                 VALUES (?, ?, ?)",
            )
            .bind(group_id)
            .bind(item_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("UPDATE media_groups SET updated_at = ? WHERE id = ? AND user_id = ?")
            .bind(&now)
            .bind(group_id)
            .bind(&user.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        self.get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))
    }

    pub async fn add_folder_to_group(
        &self,
        user: &User,
        group_id: &str,
        library_id: &str,
        folder_path: &str,
    ) -> Result<MediaGroup> {
        let _ = self
            .get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))?;

        if !self.user_can_access_library(user, library_id).await? {
            return Err(PrismError::Forbidden(
                "no access to this library".to_string(),
            ));
        }

        let norm = normalize_rel_dir(folder_path);
        if norm.is_empty() {
            return Err(PrismError::BadRequest(
                "folder_path cannot be empty".to_string(),
            ));
        }

        let now = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT OR IGNORE INTO media_group_folders (group_id, library_id, folder_path, added_at)
             VALUES (?, ?, ?, ?)",
        )
        .bind(group_id)
        .bind(library_id)
        .bind(&norm)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE media_groups SET updated_at = ? WHERE id = ? AND user_id = ?")
            .bind(&now)
            .bind(group_id)
            .bind(&user.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        self.get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))
    }

    pub async fn remove_folder_from_group(
        &self,
        user: &User,
        group_id: &str,
        library_id: &str,
        folder_path: &str,
    ) -> Result<()> {
        let _ = self
            .get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))?;

        let norm = normalize_rel_dir(folder_path);
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "DELETE FROM media_group_folders
             WHERE group_id = ? AND library_id = ? AND folder_path = ?",
        )
        .bind(group_id)
        .bind(library_id)
        .bind(&norm)
        .execute(&self.pool)
        .await?;
        sqlx::query("UPDATE media_groups SET updated_at = ? WHERE id = ? AND user_id = ?")
            .bind(&now)
            .bind(group_id)
            .bind(&user.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_folder_group_ids(
        &self,
        user: &User,
        library_id: &str,
        folder_path: &str,
    ) -> Result<Vec<String>> {
        if !self.user_can_access_library(user, library_id).await? {
            return Err(PrismError::Forbidden(
                "no access to this library".to_string(),
            ));
        }
        let norm = normalize_rel_dir(folder_path);
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT gf.group_id
             FROM media_group_folders gf
             INNER JOIN media_groups g ON g.id = gf.group_id
             WHERE g.user_id = ? AND gf.library_id = ? AND gf.folder_path = ?",
        )
        .bind(&user.id)
        .bind(library_id)
        .bind(&norm)
        .fetch_all(&self.pool)
        .await?;
        Ok(ids)
    }

    pub async fn remove_item_from_group(
        &self,
        user: &User,
        group_id: &str,
        item_id: &str,
    ) -> Result<()> {
        let _ = self
            .get_group_for_user(user, group_id)
            .await?
            .ok_or_else(|| PrismError::NotFound("group not found".to_string()))?;

        let now = Utc::now().to_rfc3339();
        sqlx::query("DELETE FROM media_group_items WHERE group_id = ? AND media_item_id = ?")
            .bind(group_id)
            .bind(item_id)
            .execute(&self.pool)
            .await?;
        sqlx::query("UPDATE media_groups SET updated_at = ? WHERE id = ? AND user_id = ?")
            .bind(&now)
            .bind(group_id)
            .bind(&user.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn get_item_group_ids(&self, user: &User, item_id: &str) -> Result<Vec<String>> {
        let _ = self.get_item_source_path_for_user(user, item_id).await?;
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT gi.group_id
             FROM media_group_items gi
             INNER JOIN media_groups g ON g.id = gi.group_id
             WHERE g.user_id = ? AND gi.media_item_id = ?",
        )
        .bind(&user.id)
        .bind(item_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(ids)
    }

    pub async fn get_user_group_memberships(
        &self,
        user: &User,
    ) -> Result<GroupMembershipsResponse> {
        let item_rows = sqlx::query(
            "SELECT gi.media_item_id, gi.group_id
             FROM media_group_items gi
             INNER JOIN media_groups g ON g.id = gi.group_id
             WHERE g.user_id = ?",
        )
        .bind(&user.id)
        .fetch_all(&self.pool)
        .await?;

        let mut items: HashMap<String, Vec<String>> = HashMap::new();
        for row in item_rows {
            let item_id: String = row.try_get("media_item_id")?;
            let group_id: String = row.try_get("group_id")?;
            items.entry(item_id).or_default().push(group_id);
        }

        let folder_rows = sqlx::query(
            "SELECT gf.library_id, gf.folder_path, gf.group_id
             FROM media_group_folders gf
             INNER JOIN media_groups g ON g.id = gf.group_id
             WHERE g.user_id = ?",
        )
        .bind(&user.id)
        .fetch_all(&self.pool)
        .await?;

        let mut folders: HashMap<String, Vec<String>> = HashMap::new();
        for row in folder_rows {
            let lib_id: String = row.try_get("library_id")?;
            let folder_path: String = row.try_get("folder_path")?;
            let group_id: String = row.try_get("group_id")?;
            folders
                .entry(format!("{lib_id}:{folder_path}"))
                .or_default()
                .push(group_id);
        }

        Ok(GroupMembershipsResponse { items, folders })
    }

    fn row_to_group(row: sqlx::sqlite::SqliteRow) -> Result<MediaGroup> {
        Ok(MediaGroup {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            description: row.try_get("description")?,
            hide_from_continue_watching: row
                .try_get::<i64, _>("hide_from_continue_watching")?
                != 0,
            item_count: row.try_get("item_count")?,
            cover_item_id: row.try_get("cover_item_id")?,
            created_at: row.try_get("created_at")?,
            updated_at: row.try_get("updated_at")?,
        })
    }

    // ---------------- Per-User Progress & Continue Watching ----------------

    pub async fn save_watch_progress(
        &self,
        user: &User,
        item_id: &str,
        position_ms: i64,
        duration_ms: i64,
        completed: bool,
        subtitle_offset_ms: Option<i64>,
        preferred_audio_track: Option<i32>,
        preferred_sub_id: Option<String>,
    ) -> Result<WatchProgress> {
        // Verify ACL first
        let _ = self.get_item_source_path_for_user(user, item_id).await?;
        let now = Utc::now().to_rfc3339();
        let sub_offset = subtitle_offset_ms.unwrap_or(0);

        sqlx::query(
            "INSERT INTO user_progress (
                user_id, media_item_id, position_ms, duration_ms, completed,
                subtitle_offset_ms, preferred_audio_track, preferred_sub_id, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(user_id, media_item_id) DO UPDATE SET
                position_ms = excluded.position_ms,
                duration_ms = CASE WHEN excluded.duration_ms > 0 THEN excluded.duration_ms ELSE user_progress.duration_ms END,
                completed = excluded.completed,
                subtitle_offset_ms = COALESCE(?, user_progress.subtitle_offset_ms),
                preferred_audio_track = COALESCE(?, user_progress.preferred_audio_track),
                preferred_sub_id = COALESCE(?, user_progress.preferred_sub_id),
                updated_at = excluded.updated_at",
        )
        .bind(&user.id)
        .bind(item_id)
        .bind(position_ms)
        .bind(duration_ms)
        .bind(if completed { 1 } else { 0 })
        .bind(sub_offset)
        .bind(preferred_audio_track)
        .bind(&preferred_sub_id)
        .bind(&now)
        .bind(subtitle_offset_ms)
        .bind(preferred_audio_track)
        .bind(&preferred_sub_id)
        .execute(&self.pool)
        .await?;

        Ok(WatchProgress {
            position_ms,
            duration_ms,
            completed,
            subtitle_offset_ms: sub_offset,
            preferred_audio_track,
            preferred_sub_id,
            updated_at: now,
        })
    }

    pub async fn clear_watch_progress(&self, user: &User, item_id: &str) -> Result<()> {
        let _ = self.get_item_source_path_for_user(user, item_id).await?;
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE user_progress
             SET position_ms = 0, completed = 0, updated_at = ?
             WHERE user_id = ? AND media_item_id = ?",
        )
        .bind(&now)
        .bind(&user.id)
        .bind(item_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_continue_watching(
        &self,
        user: &User,
        limit: i64,
    ) -> Result<Vec<MediaItemSummary>> {
        let rows = if user.role == UserRole::Admin {
            sqlx::query(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM user_progress p
                 INNER JOIN media_items m ON m.id = p.media_item_id
                 INNER JOIN libraries l ON l.id = m.library_id
                 WHERE p.user_id = ? AND p.completed = 0 AND p.position_ms > 5000
                   AND NOT EXISTS (
                       SELECT 1 FROM media_group_items gi
                       INNER JOIN media_groups g ON g.id = gi.group_id
                       WHERE g.user_id = p.user_id
                         AND g.hide_from_continue_watching = 1
                         AND gi.media_item_id = m.id
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM media_group_folders gf
                       INNER JOIN media_groups g ON g.id = gf.group_id
                       WHERE g.user_id = p.user_id
                         AND g.hide_from_continue_watching = 1
                         AND gf.library_id = m.library_id
                         AND (
                             gf.folder_path = ''
                             OR m.dir_path = gf.folder_path
                             OR m.dir_path LIKE gf.folder_path || '/%'
                         )
                   )
                 ORDER BY p.updated_at DESC
                 LIMIT ?",
            )
            .bind(&user.id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT m.id, m.library_id, l.name AS library_name, m.rel_path, m.dir_path, m.file_name, m.is_bluray,
                        m.file_size, m.duration_ms, m.width, m.height, m.video_codec, m.audio_codec,
                        m.hdr_format, m.container, m.meta_status, m.display_title, m.original_title,
                        m.custom_title, m.custom_original_title, m.version_note,
                        m.year, m.thumb_key, m.poster_key,
                        p.position_ms AS p_pos, p.duration_ms AS p_dur, p.completed AS p_completed,
                        p.subtitle_offset_ms AS p_sub_offset, p.preferred_audio_track AS p_audio,
                        p.preferred_sub_id AS p_sub, p.updated_at AS p_updated
                 FROM user_progress p
                 INNER JOIN media_items m ON m.id = p.media_item_id
                 INNER JOIN libraries l ON l.id = m.library_id
                 INNER JOIN user_library_access a ON a.library_id = m.library_id AND a.user_id = ?
                 WHERE p.user_id = ? AND p.completed = 0 AND p.position_ms > 5000
                   AND NOT EXISTS (
                       SELECT 1 FROM media_group_items gi
                       INNER JOIN media_groups g ON g.id = gi.group_id
                       WHERE g.user_id = p.user_id
                         AND g.hide_from_continue_watching = 1
                         AND gi.media_item_id = m.id
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM media_group_folders gf
                       INNER JOIN media_groups g ON g.id = gf.group_id
                       WHERE g.user_id = p.user_id
                         AND g.hide_from_continue_watching = 1
                         AND gf.library_id = m.library_id
                         AND (
                             gf.folder_path = ''
                             OR m.dir_path = gf.folder_path
                             OR m.dir_path LIKE gf.folder_path || '/%'
                         )
                   )
                 ORDER BY p.updated_at DESC
                 LIMIT ?",
            )
            .bind(&user.id)
            .bind(&user.id)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
        };

        rows.iter().map(Self::row_to_item_summary).collect()
    }

    pub async fn get_user_preferences(&self, user_id: &str) -> Result<serde_json::Value> {
        let row: Option<String> =
            sqlx::query_scalar("SELECT prefs_json FROM user_preferences WHERE user_id = ?")
                .bind(user_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(match row {
            Some(s) => serde_json::from_str(&s).unwrap_or_else(|_| serde_json::json!({})),
            None => serde_json::json!({}),
        })
    }

    pub async fn set_user_preferences(
        &self,
        user_id: &str,
        prefs: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let mut merged = self.get_user_preferences(user_id).await?;
        if let (Some(dst), Some(src)) = (merged.as_object_mut(), prefs.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        } else {
            merged = prefs.clone();
        }
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(&merged)?;
        sqlx::query(
            "INSERT INTO user_preferences (user_id, prefs_json, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(user_id) DO UPDATE SET prefs_json = excluded.prefs_json, updated_at = excluded.updated_at",
        )
        .bind(user_id)
        .bind(&json)
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(merged)
    }

    fn row_to_item_summary(row: &sqlx::sqlite::SqliteRow) -> Result<MediaItemSummary> {
        let thumb_key: Option<String> = row.try_get("thumb_key")?;
        let poster_key: Option<String> = row.try_get("poster_key")?;
        let p_pos: Option<i64> = row.try_get("p_pos")?;
        let progress = match p_pos {
            Some(position_ms) => Some(WatchProgress {
                position_ms,
                duration_ms: row.try_get::<Option<i64>, _>("p_dur")?.unwrap_or(0),
                completed: row.try_get::<Option<i64>, _>("p_completed")?.unwrap_or(0) != 0,
                subtitle_offset_ms: row.try_get::<Option<i64>, _>("p_sub_offset")?.unwrap_or(0),
                preferred_audio_track: row.try_get("p_audio")?,
                preferred_sub_id: row.try_get("p_sub")?,
                updated_at: row
                    .try_get::<Option<String>, _>("p_updated")?
                    .unwrap_or_default(),
            }),
            None => None,
        };

        let dir_path: String = row.try_get("dir_path")?;
        let file_name: String = row.try_get("file_name")?;
        let meta_status = MetaStatus::from_db(&row.try_get::<String, _>("meta_status")?);
        let db_display_title: String = row.try_get("display_title")?;
        let db_original_title: Option<String> = row.try_get("original_title")?;
        let custom_title: Option<String> = row.try_get("custom_title")?;
        let custom_original_title: Option<String> = row.try_get("custom_original_title")?;
        let version_note: Option<String> = row.try_get("version_note")?;
        let db_year: Option<i32> = row.try_get("year")?;

        let parsed = parse_media_name_with_context(&file_name, &dir_path);

        let effective_display_title = custom_title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if meta_status == MetaStatus::Matched {
                    db_display_title
                } else if !parsed.display_title.is_empty() {
                    parsed.display_title.clone()
                } else {
                    db_display_title
                }
            });

        let effective_original_title = custom_original_title
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                db_original_title
                    .filter(|s| !s.trim().is_empty() && !eq_normalized(&effective_display_title, s))
            })
            .or_else(|| {
                parsed
                    .secondary_title
                    .filter(|s| !s.trim().is_empty() && !eq_normalized(&effective_display_title, s))
            });

        let library_name: Option<String> = row.try_get("library_name").ok();
        let db_hdr: Option<String> = row.try_get("hdr_format")?;
        let name_hdr = extract_hdr_hint(&file_name).or_else(|| {
            dir_path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .and_then(extract_hdr_hint)
        });
        let effective_hdr = match (name_hdr, db_hdr) {
            (Some(h), _) if h.contains('+') => Some(h),
            (Some(h), Some(p)) => merge_hdr_label(Some(&p), &h),
            (None, p) => p,
            (Some(h), None) => Some(h),
        };

        Ok(MediaItemSummary {
            id: row.try_get("id")?,
            library_id: row.try_get("library_id")?,
            library_name,
            rel_path: row.try_get("rel_path")?,
            dir_path,
            file_name,
            is_bluray: row.try_get::<i64, _>("is_bluray")? != 0,
            file_size: row.try_get("file_size")?,
            duration_ms: row.try_get("duration_ms")?,
            width: row.try_get("width")?,
            height: row.try_get("height")?,
            video_codec: row.try_get("video_codec")?,
            audio_codec: row.try_get("audio_codec")?,
            hdr_format: effective_hdr,
            container: row.try_get("container")?,
            meta_status,
            display_title: effective_display_title,
            original_title: effective_original_title,
            custom_title,
            custom_original_title,
            version_note,
            version_tags: parsed.version_tags,
            year: db_year.or(parsed.year),
            has_thumb: thumb_key.is_some(),
            has_poster: poster_key.is_some(),
            progress,
        })
    }
}

struct FolderOverrideRow {
    custom_title: Option<String>,
    custom_original_title: Option<String>,
    version_note: Option<String>,
}

impl FolderOverrideRow {
    fn matches_query(&self, q_lower: &str) -> bool {
        self.custom_title
            .as_deref()
            .map(|s| s.to_lowercase().contains(q_lower))
            .unwrap_or(false)
            || self
                .custom_original_title
                .as_deref()
                .map(|s| s.to_lowercase().contains(q_lower))
                .unwrap_or(false)
            || self
                .version_note
                .as_deref()
                .map(|s| s.to_lowercase().contains(q_lower))
                .unwrap_or(false)
    }
}

pub fn normalize_rel_dir(input: &str) -> String {
    input
        .trim()
        .replace('\\', "/")
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .collect::<Vec<_>>()
        .join("/")
}

fn merge_hdr_label(existing: Option<&str>, incoming: &str) -> Option<String> {
    let Some(cur) = existing else {
        return Some(incoming.to_string());
    };
    let c_low = cur.to_lowercase();
    let i_low = incoming.to_lowercase();
    if c_low == i_low {
        return Some(cur.to_string());
    }
    let has_dv = c_low.contains("dolby") || c_low.contains("dv") || i_low.contains("dolby") || i_low.contains("dv");
    let has_hdr10p = c_low.contains("hdr10+") || i_low.contains("hdr10+");
    let has_hdr = has_hdr10p || c_low.contains("hdr") || i_low.contains("hdr");
    if has_dv && has_hdr10p {
        Some("DV + HDR10+".to_string())
    } else if has_dv && has_hdr {
        Some("DV + HDR".to_string())
    } else if has_dv {
        Some("Dolby Vision".to_string())
    } else if has_hdr10p {
        Some("HDR10+".to_string())
    } else {
        Some(cur.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::hash_password;

    #[tokio::test]
    async fn enforces_multi_user_library_isolation() {
        let dir = std::env::temp_dir().join(format!("prism_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::connect(&dir.join("test.db")).await.unwrap();

        let lib_a = db
            .create_library("Movies", "/media/movies", LibraryKind::Mixed)
            .await
            .unwrap();
        let lib_b = db
            .create_library("Private", "/media/private", LibraryKind::Movie)
            .await
            .unwrap();

        let pw = hash_password("secret123").unwrap();
        let admin = db
            .create_user("admin", &pw, UserRole::Admin, &[])
            .await
            .unwrap();
        let alice = db
            .create_user("alice", &pw, UserRole::User, &[lib_a.id.clone()])
            .await
            .unwrap();
        let bob = db
            .create_user("bob", &pw, UserRole::User, &[lib_b.id.clone()])
            .await
            .unwrap();

        // Admin sees both libraries; Alice only sees lib_a; Bob only sees lib_b
        assert_eq!(db.list_libraries_for_user(&admin).await.unwrap().len(), 2);
        let alice_libs = db.list_libraries_for_user(&alice).await.unwrap();
        assert_eq!(alice_libs.len(), 1);
        assert_eq!(alice_libs[0].id, lib_a.id);

        let item_b = db
            .upsert_media_item(
                &UpsertMediaItem {
                    library_id: lib_b.id.clone(),
                    rel_path: "SecretMovie.mkv".into(),
                    dir_path: String::new(),
                    file_name: "SecretMovie.mkv".into(),
                    source_path: "/media/private/SecretMovie.mkv".into(),
                    is_bluray: false,
                    file_size: 1024,
                    quick_hash: "abc".into(),
                    mtime_secs: 1,
                    duration_ms: Some(120_000),
                    width: Some(3840),
                    height: Some(2160),
                    video_codec: Some("hevc".into()),
                    audio_codec: Some("truehd".into()),
                    hdr_format: Some("HDR10".into()),
                    container: Some("matroska".into()),
                    bitrate: Some(40_000_000),
                    streams: vec![],
                    chapters: vec![],
                    display_title: "Secret Movie".into(),
                    original_title: Some("秘密电影".into()),
                    year: Some(2024),
                    thumb_key: None,
                },
                &[],
            )
            .await
            .unwrap();

        // Alice must NOT be able to browse lib_b, fetch item_b, or find it via search
        assert!(db
            .browse_library(&alice, &lib_b.id, "", "smart", None, "name", "all")
            .await
            .is_err());
        assert!(db.get_item_detail_for_user(&alice, &item_b).await.is_err());
        assert!(db.search_items(&alice, "Secret", 10).await.unwrap().is_empty());

        // Bob CAN access item_b and search it by either English or Chinese title
        assert!(db.get_item_detail_for_user(&bob, &item_b).await.is_ok());
        assert_eq!(db.search_items(&bob, "Secret", 10).await.unwrap().len(), 1);
        assert_eq!(db.search_items(&bob, "秘密", 10).await.unwrap().len(), 1);

        // Custom bilingual naming and version notes override cleanly and stay searchable
        db.update_item_naming(
            &item_b,
            Some("秘密电影"),
            Some("Secret Movie"),
            Some("Director's Cut"),
        )
        .await
        .unwrap();
        let detail = db.get_item_detail_for_user(&bob, &item_b).await.unwrap();
        assert_eq!(detail.summary.display_title, "秘密电影");
        assert_eq!(detail.summary.original_title.as_deref(), Some("Secret Movie"));
        assert_eq!(detail.summary.version_note.as_deref(), Some("Director's Cut"));
        assert_eq!(db.search_items(&bob, "Director", 10).await.unwrap().len(), 1);

        // Per-user media groups with strict isolation
        let bob_group = db
            .create_group(&bob, "Favorites", Some("Top picks"), false)
            .await
            .unwrap();
        assert_eq!(bob_group.name, "Favorites");
        assert_eq!(bob_group.item_count, 0);
        assert!(!bob_group.hide_from_continue_watching);

        // Duplicate group name for same user conflicts; different user can reuse the same name
        assert!(db.create_group(&bob, "favorites", None, false).await.is_err());
        let alice_group = db
            .create_group(&alice, "Favorites", None, false)
            .await
            .unwrap();

        // Bob adds item_b to his group; Alice cannot add item_b (no library access) or see Bob's group
        let updated = db
            .add_items_to_group(&bob, &bob_group.id, std::slice::from_ref(&item_b))
            .await
            .unwrap();
        assert_eq!(updated.item_count, 1);
        assert_eq!(updated.cover_item_id.as_deref(), Some(item_b.as_str()));
        assert!(db
            .add_items_to_group(&alice, &alice_group.id, std::slice::from_ref(&item_b))
            .await
            .is_err());
        assert!(db
            .list_group_items(&alice, &bob_group.id, None, "recent")
            .await
            .is_err());

        let bob_items = db
            .list_group_items(&bob, &bob_group.id, Some("Director"), "recent")
            .await
            .unwrap();
        assert_eq!(bob_items.items.len(), 1);
        assert_eq!(bob_items.items[0].id, item_b);

        let memberships = db.get_user_group_memberships(&bob).await.unwrap();
        assert_eq!(memberships.items.get(&item_b).unwrap(), &vec![bob_group.id.clone()]);

        // Uncategorized filter excludes grouped items
        let uncat = db
            .browse_unified(&bob, None, "", "smart", None, "recent", "uncategorized")
            .await
            .unwrap();
        assert!(uncat.items.is_empty());

        db.remove_item_from_group(&bob, &bob_group.id, &item_b)
            .await
            .unwrap();
        assert_eq!(
            db.get_group_for_user(&bob, &bob_group.id)
                .await
                .unwrap()
                .unwrap()
                .item_count,
            0
        );

        // Folder-level grouping: adding a folder keeps it as 1 folder entry (not flattened files)
        for ep in ["EP01.mkv", "EP02.mkv"] {
            db.upsert_media_item(
                &UpsertMediaItem {
                    library_id: lib_b.id.clone(),
                    rel_path: format!("AnimeSeries/{ep}"),
                    dir_path: "AnimeSeries".into(),
                    file_name: ep.into(),
                    source_path: format!("/media/private/AnimeSeries/{ep}"),
                    is_bluray: false,
                    file_size: 2048,
                    quick_hash: format!("hash_{ep}"),
                    mtime_secs: 2,
                    duration_ms: Some(1_440_000),
                    width: Some(1920),
                    height: Some(1080),
                    video_codec: Some("hevc".into()),
                    audio_codec: Some("flac".into()),
                    hdr_format: None,
                    container: Some("matroska".into()),
                    bitrate: Some(10_000_000),
                    streams: vec![],
                    chapters: vec![],
                    display_title: ep.into(),
                    original_title: None,
                    year: Some(2025),
                    thumb_key: None,
                },
                &[],
            )
            .await
            .unwrap();
        }
        let with_folder = db
            .add_folder_to_group(&bob, &bob_group.id, &lib_b.id, "AnimeSeries")
            .await
            .unwrap();
        assert_eq!(with_folder.item_count, 1);

        let group_view = db
            .list_group_items(&bob, &bob_group.id, None, "recent")
            .await
            .unwrap();
        assert_eq!(group_view.folders.len(), 1);
        assert_eq!(group_view.folders[0].path, "AnimeSeries");
        assert_eq!(group_view.folders[0].item_count, 2);
        assert!(group_view.items.is_empty());

        // Uncategorized filter hides items inside grouped folders while keeping ungrouped items
        let uncat2 = db
            .browse_unified(&bob, None, "", "smart", None, "recent", "uncategorized")
            .await
            .unwrap();
        assert!(uncat2.folders.is_empty());
        assert_eq!(uncat2.items.len(), 1);
        assert_eq!(uncat2.items[0].id, item_b);

        // Hide-from-continue-watching filters out both folder-grouped and direct-grouped items
        let ep1_id = db
            .browse_library(&bob, &lib_b.id, "AnimeSeries", "flat", None, "name", "all")
            .await
            .unwrap()
            .items[0]
            .id
            .clone();
        db.save_watch_progress(&bob, &item_b, 30_000, 120_000, false, Some(0), None, None)
            .await
            .unwrap();
        db.save_watch_progress(&bob, &ep1_id, 45_000, 1_440_000, false, Some(0), None, None)
            .await
            .unwrap();
        assert_eq!(db.list_continue_watching(&bob, 10).await.unwrap().len(), 2);

        let hidden_group = db
            .update_group(&bob, &bob_group.id, "Favorites", Some("Top picks"), Some(true))
            .await
            .unwrap();
        assert!(hidden_group.hide_from_continue_watching);
        let cw_after_folder_hide = db.list_continue_watching(&bob, 10).await.unwrap();
        assert_eq!(cw_after_folder_hide.len(), 1);
        assert_eq!(cw_after_folder_hide[0].id, item_b);

        db.add_items_to_group(&bob, &bob_group.id, std::slice::from_ref(&item_b))
            .await
            .unwrap();
        assert!(db.list_continue_watching(&bob, 10).await.unwrap().is_empty());

        db.update_group(&bob, &bob_group.id, "Favorites", Some("Top picks"), Some(false))
            .await
            .unwrap();
        assert_eq!(db.list_continue_watching(&bob, 10).await.unwrap().len(), 2);
        db.remove_item_from_group(&bob, &bob_group.id, &item_b)
            .await
            .unwrap();

        db.remove_folder_from_group(&bob, &bob_group.id, &lib_b.id, "AnimeSeries")
            .await
            .unwrap();
        assert!(db
            .get_folder_group_ids(&bob, &lib_b.id, "AnimeSeries")
            .await
            .unwrap()
            .is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn syncs_external_subtitles_preserving_ids_and_other_sources() {
        let dir = std::env::temp_dir().join(format!("prism_sub_sync_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::connect(&dir.join("test.db")).await.unwrap();

        let admin = db
            .create_user("admin", "hash", UserRole::Admin, &[])
            .await
            .unwrap();
        let lib = db
            .create_library("Anime", "/media/anime", LibraryKind::Anime)
            .await
            .unwrap();

        let item_id = db
            .upsert_media_item(
                &UpsertMediaItem {
                    library_id: lib.id.clone(),
                    rel_path: "EP01.mkv".into(),
                    dir_path: "".into(),
                    file_name: "EP01.mkv".into(),
                    source_path: "/media/anime/EP01.mkv".into(),
                    is_bluray: false,
                    file_size: 1000,
                    quick_hash: "h1".into(),
                    mtime_secs: 1,
                    duration_ms: Some(100_000),
                    width: Some(1920),
                    height: Some(1080),
                    video_codec: Some("hevc".into()),
                    audio_codec: Some("aac".into()),
                    hdr_format: None,
                    container: Some("matroska".into()),
                    bitrate: Some(5_000_000),
                    streams: vec![],
                    chapters: vec![],
                    display_title: "EP01".into(),
                    original_title: None,
                    year: None,
                    thumb_key: None,
                },
                &[UpsertSubtitleTrack {
                    source: "embedded".into(),
                    stream_index: Some(2),
                    file_path: None,
                    codec: "subrip".into(),
                    language: Some("eng".into()),
                    title: Some("English".into()),
                    is_default: false,
                    is_forced: false,
                }],
            )
            .await
            .unwrap();

        let uploaded = db
            .add_uploaded_subtitle(
                &admin,
                &item_id,
                "/data/subtitles/uploads/u.srt",
                "srt",
                Some("zh"),
                Some("Uploaded"),
            )
            .await
            .unwrap();

        let ext_v1 = vec![UpsertSubtitleTrack {
            source: "external".into(),
            stream_index: None,
            file_path: Some("/media/anime/EP01.chs.ass".into()),
            codec: "ass".into(),
            language: Some("zh-Hans".into()),
            title: Some("chs".into()),
            is_default: false,
            is_forced: false,
        }];

        // Initial insert returns true
        assert!(db.sync_external_subtitles(&item_id, &ext_v1).await.unwrap());
        // Identical sync is a no-op returning false
        assert!(!db.sync_external_subtitles(&item_id, &ext_v1).await.unwrap());

        let detail1 = db.get_item_detail_for_user(&admin, &item_id).await.unwrap();
        assert_eq!(detail1.subtitles.len(), 3);
        assert_eq!(detail1.subtitles[0].id, uploaded.id);
        assert_eq!(detail1.subtitles[1].source, "external");
        let ext_id = detail1.subtitles[1].id.clone();
        assert_eq!(detail1.subtitles[2].source, "embedded");

        // Updating metadata for same file_path preserves ID
        let ext_v2 = vec![UpsertSubtitleTrack {
            source: "external".into(),
            stream_index: None,
            file_path: Some("/media/anime/EP01.chs.ass".into()),
            codec: "ass".into(),
            language: Some("zh-Hans".into()),
            title: Some("chs.default".into()),
            is_default: true,
            is_forced: false,
        }];
        assert!(db.sync_external_subtitles(&item_id, &ext_v2).await.unwrap());
        let detail2 = db.get_item_detail_for_user(&admin, &item_id).await.unwrap();
        assert_eq!(detail2.subtitles[1].id, ext_id);
        assert!(detail2.subtitles[1].is_default);

        // Removing external subtitle keeps uploaded & embedded untouched
        assert!(db.sync_external_subtitles(&item_id, &[]).await.unwrap());
        let detail3 = db.get_item_detail_for_user(&admin, &item_id).await.unwrap();
        assert_eq!(detail3.subtitles.len(), 2);
        assert_eq!(detail3.subtitles[0].source, "uploaded");
        assert_eq!(detail3.subtitles[1].source, "embedded");

        // Multi-track VobSub shares the same file_path with distinct stream_index values
        let vobsub_tracks = vec![
            UpsertSubtitleTrack {
                source: "external".into(),
                stream_index: Some(0),
                file_path: Some("/media/anime/EP01.sub".into()),
                codec: "vobsub".into(),
                language: Some("en".into()),
                title: Some("English".into()),
                is_default: false,
                is_forced: false,
            },
            UpsertSubtitleTrack {
                source: "external".into(),
                stream_index: Some(1),
                file_path: Some("/media/anime/EP01.sub".into()),
                codec: "vobsub".into(),
                language: Some("zh".into()),
                title: Some("Chinese".into()),
                is_default: false,
                is_forced: false,
            },
        ];
        assert!(db.sync_external_subtitles(&item_id, &vobsub_tracks).await.unwrap());
        assert!(!db.sync_external_subtitles(&item_id, &vobsub_tracks).await.unwrap());
        let detail4 = db.get_item_detail_for_user(&admin, &item_id).await.unwrap();
        let ext_vobsubs: Vec<_> = detail4
            .subtitles
            .iter()
            .filter(|s| s.codec == "vobsub")
            .collect();
        assert_eq!(ext_vobsubs.len(), 2);
        assert_eq!(ext_vobsubs[0].stream_index, Some(0));
        assert_eq!(ext_vobsubs[1].stream_index, Some(1));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
