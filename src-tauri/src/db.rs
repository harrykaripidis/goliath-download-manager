//! SQLite persistence (WAL). All migrations are idempotent.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{named_params, Connection, OptionalExtension, Row};

use crate::models::{
    Category, DownloadSource, DownloadStatus, GrabbedLink, GrabbedSource, SegmentInfo, Settings,
};

/// Internal persisted representation of a download. Hidden fields (cookies,
/// user agent, validators) never cross the Tauri boundary.
#[derive(Debug, Clone)]
pub struct DownloadRecord {
    pub id: String,
    pub url: String,
    pub final_url: Option<String>,
    pub filename: String,
    pub category: Category,
    pub category_locked: bool,
    pub save_path: String,
    pub temp_path: String,
    pub status: DownloadStatus,
    pub total_size: u64,
    pub downloaded: u64,
    pub segments: Vec<SegmentInfo>,
    pub connections: u32,
    /// Per-download speed limit in KB/s (0 = unlimited).
    pub speed_limit_kbps: u64,
    pub supports_ranges: bool,
    pub resumable: bool,
    pub mime_type: Option<String>,
    pub error: Option<String>,
    pub error_code: Option<String>,
    pub source: DownloadSource,
    pub referrer: Option<String>,
    pub created_at: u64,
    pub started_at: Option<u64>,
    pub completed_at: Option<u64>,
    pub peak_speed_bps: f64,
    pub total_time_ms: u64,
    // Hidden fields.
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
    pub custom_filename: bool,
    /// Explicit destination folder chosen for this download (confirmation
    /// dialog "save folder"); overrides the category download folder.
    pub save_dir_override: Option<String>,
    /// Optional user note shown with the download.
    pub note: Option<String>,
}

/// A grabbed link plus hidden headers kept for the eventual download.
#[derive(Debug, Clone)]
pub struct GrabbedRecord {
    pub link: GrabbedLink,
    pub cookies: Option<String>,
    pub user_agent: Option<String>,
}

pub struct Database {
    conn: Mutex<Connection>,
}

fn db_err(context: &str, err: impl std::fmt::Display) -> String {
    format!("Database error ({context}): {err}")
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| db_err("create data directory", e))?;
        }
        let conn = Connection::open(path).map_err(|e| db_err("open", e))?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| db_err("open memory", e))?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;",
        )
        .map_err(|e| db_err("pragmas", e))?;
        let db = Database {
            conn: Mutex::new(conn),
        };
        db.migrate()?;
        Ok(db)
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn migrate(&self) -> Result<(), String> {
        let conn = self.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (
                 key TEXT PRIMARY KEY,
                 value_json TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS downloads (
                 id TEXT PRIMARY KEY,
                 url TEXT NOT NULL,
                 final_url TEXT,
                 filename TEXT NOT NULL,
                 category TEXT NOT NULL,
                 category_locked INTEGER NOT NULL DEFAULT 0,
                 save_path TEXT NOT NULL,
                 temp_path TEXT NOT NULL,
                 status TEXT NOT NULL,
                 total_size INTEGER NOT NULL DEFAULT 0,
                 downloaded INTEGER NOT NULL DEFAULT 0,
                 segments_json TEXT NOT NULL DEFAULT '[]',
                 connections INTEGER NOT NULL DEFAULT 8,
                 speed_limit_kbps INTEGER NOT NULL DEFAULT 0,
                 supports_ranges INTEGER NOT NULL DEFAULT 0,
                 resumable INTEGER NOT NULL DEFAULT 0,
                 mime_type TEXT,
                 error TEXT,
                 error_code TEXT,
                 source TEXT NOT NULL DEFAULT 'manual',
                 referrer TEXT,
                 created_at INTEGER NOT NULL,
                 started_at INTEGER,
                 completed_at INTEGER,
                 peak_speed_bps REAL NOT NULL DEFAULT 0,
                 total_time_ms INTEGER NOT NULL DEFAULT 0,
                 etag TEXT,
                 last_modified TEXT,
                 cookies TEXT,
                 user_agent TEXT,
                 custom_filename INTEGER NOT NULL DEFAULT 0,
                 save_dir_override TEXT,
                 note TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_downloads_created_at ON downloads(created_at DESC);
             CREATE INDEX IF NOT EXISTS idx_downloads_url ON downloads(url);
             CREATE TABLE IF NOT EXISTS grabbed_links (
                 id TEXT PRIMARY KEY,
                 url TEXT NOT NULL,
                 filename TEXT,
                 mime_type TEXT,
                 size INTEGER,
                 source TEXT NOT NULL,
                 page_url TEXT,
                 referrer TEXT,
                 cookies TEXT,
                 user_agent TEXT,
                 created_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_grabbed_created_at ON grabbed_links(created_at DESC);",
        )
        .map_err(|e| db_err("migrate", e))?;

        // Idempotent column migrations for databases created by earlier versions.
        Self::ensure_column(&conn, "downloads", "speed_limit_kbps", "INTEGER NOT NULL DEFAULT 0")?;
        Self::ensure_column(&conn, "downloads", "save_dir_override", "TEXT")?;
        Self::ensure_column(&conn, "downloads", "note", "TEXT")?;

        conn.execute_batch("PRAGMA user_version = 3;")
            .map_err(|e| db_err("migrate user_version", e))?;
        Ok(())
    }

    fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(|e| db_err("inspect table", e))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| db_err("inspect table", e))?;
        for name in rows {
            if name.map_err(|e| db_err("inspect table", e))? == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn ensure_column(
        conn: &Connection,
        table: &str,
        column: &str,
        column_ddl: &str,
    ) -> Result<(), String> {
        if !Self::has_column(conn, table, column)? {
            conn.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {column_ddl}"
            ))
            .map_err(|e| db_err("add column", e))?;
        }
        Ok(())
    }

    // -- settings ----------------------------------------------------------

    pub fn load_settings(&self) -> Option<Settings> {
        let conn = self.lock();
        let raw: Option<String> = conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = 'settings'",
                [],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let raw = raw?;
        match serde_json::from_str::<Settings>(&raw) {
            Ok(mut s) => {
                s.normalize();
                Some(s)
            }
            Err(_) => None,
        }
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), String> {
        let json = serde_json::to_string(settings).map_err(|e| db_err("serialize settings", e))?;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings (key, value_json) VALUES ('settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
            [json],
        )
        .map_err(|e| db_err("save settings", e))?;
        Ok(())
    }

    // -- downloads ---------------------------------------------------------

    fn row_to_download(row: &Row<'_>) -> rusqlite::Result<DownloadRecord> {
        let category: String = row.get("category")?;
        let status: String = row.get("status")?;
        let source: String = row.get("source")?;
        let segments_json: String = row.get("segments_json")?;
        let segments: Vec<SegmentInfo> = serde_json::from_str(&segments_json).unwrap_or_default();
        let peak: f64 = row.get("peak_speed_bps")?;
        let total_size: i64 = row.get("total_size")?;
        let downloaded: i64 = row.get("downloaded")?;
        let connections: i64 = row.get("connections")?;
        let speed_limit_kbps: i64 = row.get("speed_limit_kbps")?;
        let total_time_ms: i64 = row.get("total_time_ms")?;
        Ok(DownloadRecord {
            id: row.get("id")?,
            url: row.get("url")?,
            final_url: row.get("final_url")?,
            filename: row.get("filename")?,
            category: category.parse().unwrap_or(Category::Other),
            category_locked: row.get::<_, i64>("category_locked")? != 0,
            save_path: row.get("save_path")?,
            temp_path: row.get("temp_path")?,
            status: DownloadStatus::parse(&status).unwrap_or(DownloadStatus::Failed),
            total_size: total_size.max(0) as u64,
            downloaded: downloaded.max(0) as u64,
            segments,
            connections: connections.clamp(1, 32) as u32,
            speed_limit_kbps: speed_limit_kbps.max(0) as u64,
            supports_ranges: row.get::<_, i64>("supports_ranges")? != 0,
            resumable: row.get::<_, i64>("resumable")? != 0,
            mime_type: row.get("mime_type")?,
            error: row.get("error")?,
            error_code: row.get("error_code")?,
            source: DownloadSource::parse(&source).unwrap_or(DownloadSource::Manual),
            referrer: row.get("referrer")?,
            created_at: row.get::<_, i64>("created_at")?.max(0) as u64,
            started_at: row.get::<_, Option<i64>>("started_at")?.map(|v| v.max(0) as u64),
            completed_at: row
                .get::<_, Option<i64>>("completed_at")?
                .map(|v| v.max(0) as u64),
            peak_speed_bps: if peak.is_finite() { peak.max(0.0) } else { 0.0 },
            total_time_ms: total_time_ms.max(0) as u64,
            etag: row.get("etag")?,
            last_modified: row.get("last_modified")?,
            cookies: row.get("cookies")?,
            user_agent: row.get("user_agent")?,
            custom_filename: row.get::<_, i64>("custom_filename")? != 0,
            save_dir_override: row.get("save_dir_override")?,
            note: row.get("note")?,
        })
    }

    pub fn load_downloads(&self) -> Result<Vec<DownloadRecord>, String> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare("SELECT * FROM downloads ORDER BY created_at DESC, rowid DESC")
            .map_err(|e| db_err("prepare load downloads", e))?;
        let rows = stmt
            .query_map([], Self::row_to_download)
            .map_err(|e| db_err("load downloads", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| db_err("read download row", e))?);
        }
        Ok(out)
    }

    pub fn upsert_download(&self, r: &DownloadRecord) -> Result<(), String> {
        let segments_json =
            serde_json::to_string(&r.segments).map_err(|e| db_err("serialize segments", e))?;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO downloads (
                 id, url, final_url, filename, category, category_locked, save_path, temp_path,
                 status, total_size, downloaded, segments_json, connections, speed_limit_kbps,
                 supports_ranges, resumable, mime_type, error, error_code, source, referrer,
                 created_at, started_at, completed_at, peak_speed_bps, total_time_ms, etag,
                 last_modified, cookies, user_agent, custom_filename, save_dir_override, note
             ) VALUES (
                 :id, :url, :final_url, :filename, :category, :category_locked, :save_path, :temp_path,
                 :status, :total_size, :downloaded, :segments_json, :connections, :speed_limit_kbps,
                 :supports_ranges, :resumable, :mime_type, :error, :error_code, :source, :referrer,
                 :created_at, :started_at, :completed_at, :peak_speed_bps, :total_time_ms, :etag,
                 :last_modified, :cookies, :user_agent, :custom_filename, :save_dir_override, :note
             )
             ON CONFLICT(id) DO UPDATE SET
                 url = excluded.url, final_url = excluded.final_url, filename = excluded.filename,
                 category = excluded.category, category_locked = excluded.category_locked,
                 save_path = excluded.save_path, temp_path = excluded.temp_path,
                 status = excluded.status, total_size = excluded.total_size,
                 downloaded = excluded.downloaded, segments_json = excluded.segments_json,
                 connections = excluded.connections, speed_limit_kbps = excluded.speed_limit_kbps,
                 supports_ranges = excluded.supports_ranges,
                 resumable = excluded.resumable, mime_type = excluded.mime_type,
                 error = excluded.error, error_code = excluded.error_code, source = excluded.source,
                 referrer = excluded.referrer, created_at = excluded.created_at,
                 started_at = excluded.started_at, completed_at = excluded.completed_at,
                 peak_speed_bps = excluded.peak_speed_bps, total_time_ms = excluded.total_time_ms,
                 etag = excluded.etag, last_modified = excluded.last_modified,
                 cookies = excluded.cookies, user_agent = excluded.user_agent,
                 custom_filename = excluded.custom_filename,
                 save_dir_override = excluded.save_dir_override, note = excluded.note",
            named_params! {
                ":id": r.id,
                ":url": r.url,
                ":final_url": r.final_url,
                ":filename": r.filename,
                ":category": r.category.as_str(),
                ":category_locked": r.category_locked as i64,
                ":save_path": r.save_path,
                ":temp_path": r.temp_path,
                ":status": r.status.as_str(),
                ":total_size": r.total_size as i64,
                ":downloaded": r.downloaded as i64,
                ":segments_json": segments_json,
                ":connections": r.connections as i64,
                ":speed_limit_kbps": r.speed_limit_kbps as i64,
                ":supports_ranges": r.supports_ranges as i64,
                ":resumable": r.resumable as i64,
                ":mime_type": r.mime_type,
                ":error": r.error,
                ":error_code": r.error_code,
                ":source": r.source.as_str(),
                ":referrer": r.referrer,
                ":created_at": r.created_at as i64,
                ":started_at": r.started_at.map(|v| v as i64),
                ":completed_at": r.completed_at.map(|v| v as i64),
                ":peak_speed_bps": r.peak_speed_bps,
                ":total_time_ms": r.total_time_ms as i64,
                ":etag": r.etag,
                ":last_modified": r.last_modified,
                ":cookies": r.cookies,
                ":user_agent": r.user_agent,
                ":custom_filename": r.custom_filename as i64,
                ":save_dir_override": r.save_dir_override,
                ":note": r.note,
            },
        )
        .map_err(|e| db_err("upsert download", e))?;
        Ok(())
    }

    pub fn delete_download(&self, id: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM downloads WHERE id = ?1", [id])
            .map_err(|e| db_err("delete download", e))?;
        Ok(())
    }

    // -- grabbed links -----------------------------------------------------

    fn row_to_grabbed(row: &Row<'_>) -> rusqlite::Result<GrabbedRecord> {
        let source: String = row.get("source")?;
        let size: Option<i64> = row.get("size")?;
        Ok(GrabbedRecord {
            link: GrabbedLink {
                id: row.get("id")?,
                url: row.get("url")?,
                filename: row.get("filename")?,
                mime_type: row.get("mime_type")?,
                size: size.map(|v| v.max(0) as u64),
                source: GrabbedSource::parse(&source).unwrap_or(GrabbedSource::Manual),
                page_url: row.get("page_url")?,
                referrer: row.get("referrer")?,
                created_at: row.get::<_, i64>("created_at")?.max(0) as u64,
            },
            cookies: row.get("cookies")?,
            user_agent: row.get("user_agent")?,
        })
    }

    pub fn load_grabbed(&self) -> Result<Vec<GrabbedRecord>, String> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare("SELECT * FROM grabbed_links ORDER BY created_at DESC, rowid DESC")
            .map_err(|e| db_err("prepare load grabbed", e))?;
        let rows = stmt
            .query_map([], Self::row_to_grabbed)
            .map_err(|e| db_err("load grabbed", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| db_err("read grabbed row", e))?);
        }
        Ok(out)
    }

    pub fn upsert_grabbed(&self, r: &GrabbedRecord) -> Result<(), String> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO grabbed_links (
                 id, url, filename, mime_type, size, source, page_url, referrer, cookies,
                 user_agent, created_at
             ) VALUES (
                 :id, :url, :filename, :mime_type, :size, :source, :page_url, :referrer, :cookies,
                 :user_agent, :created_at
             )
             ON CONFLICT(id) DO UPDATE SET
                 url = excluded.url, filename = excluded.filename, mime_type = excluded.mime_type,
                 size = excluded.size, source = excluded.source, page_url = excluded.page_url,
                 referrer = excluded.referrer, cookies = excluded.cookies,
                 user_agent = excluded.user_agent, created_at = excluded.created_at",
            named_params! {
                ":id": r.link.id,
                ":url": r.link.url,
                ":filename": r.link.filename,
                ":mime_type": r.link.mime_type,
                ":size": r.link.size.map(|v| v as i64),
                ":source": r.link.source.as_str(),
                ":page_url": r.link.page_url,
                ":referrer": r.link.referrer,
                ":cookies": r.cookies,
                ":user_agent": r.user_agent,
                ":created_at": r.link.created_at as i64,
            },
        )
        .map_err(|e| db_err("upsert grabbed", e))?;
        Ok(())
    }

    pub fn delete_grabbed(&self, id: &str) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM grabbed_links WHERE id = ?1", [id])
            .map_err(|e| db_err("delete grabbed", e))?;
        Ok(())
    }

    pub fn clear_grabbed(&self) -> Result<(), String> {
        let conn = self.lock();
        conn.execute("DELETE FROM grabbed_links", [])
            .map_err(|e| db_err("clear grabbed", e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{now_ms, CategoryRule, SegmentInfo};

    fn sample_download(id: &str, created: u64) -> DownloadRecord {
        DownloadRecord {
            id: id.into(),
            url: "https://example.com/file.zip".into(),
            final_url: Some("https://cdn.example.com/file.zip".into()),
            filename: "file.zip".into(),
            category: Category::Compressed,
            category_locked: false,
            save_path: "C:\\Downloads\\Compressed\\file.zip".into(),
            temp_path: "C:\\Downloads\\Compressed\\file.zip.goliath.part".into(),
            status: DownloadStatus::Paused,
            total_size: 1000,
            downloaded: 400,
            segments: vec![SegmentInfo {
                index: 0,
                start: 0,
                end: 1000,
                downloaded: 400,
                done: false,
                active: false,
            }],
            connections: 8,
            speed_limit_kbps: 350,
            supports_ranges: true,
            resumable: true,
            mime_type: Some("application/zip".into()),
            error: None,
            error_code: None,
            source: DownloadSource::Browser,
            referrer: Some("https://example.com".into()),
            created_at: created,
            started_at: Some(created),
            completed_at: None,
            peak_speed_bps: 123.5,
            total_time_ms: 2500,
            etag: Some("\"abc\"".into()),
            last_modified: None,
            cookies: Some("session=secret".into()),
            user_agent: Some("TestUA/1.0".into()),
            custom_filename: false,
            save_dir_override: Some("D:\\Media\\Downloads".into()),
            note: Some("watch later".into()),
        }
    }

    #[test]
    fn downloads_round_trip_and_order_newest_first() {
        let db = Database::open_in_memory().unwrap();
        let mut a = sample_download("a", 1000);
        let b = sample_download("b", 2000);
        a.error = Some("boom".into());
        a.error_code = Some("network".into());
        db.upsert_download(&a).unwrap();
        db.upsert_download(&b).unwrap();

        let rows = db.load_downloads().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "b");
        assert_eq!(rows[1].id, "a");
        let loaded = &rows[1];
        assert_eq!(loaded.category, Category::Compressed);
        assert_eq!(loaded.status, DownloadStatus::Paused);
        assert_eq!(loaded.source, DownloadSource::Browser);
        assert_eq!(loaded.downloaded, 400);
        assert_eq!(loaded.speed_limit_kbps, 350);
        assert_eq!(loaded.segments[0].downloaded, 400);
        assert_eq!(loaded.etag.as_deref(), Some("\"abc\""));
        assert_eq!(loaded.cookies.as_deref(), Some("session=secret"));
        assert_eq!(loaded.error.as_deref(), Some("boom"));
        assert_eq!(loaded.error_code.as_deref(), Some("network"));
        assert_eq!(loaded.peak_speed_bps, 123.5);
        assert_eq!(loaded.save_dir_override.as_deref(), Some("D:\\Media\\Downloads"));
        assert_eq!(loaded.note.as_deref(), Some("watch later"));
    }

    #[test]
    fn upsert_updates_existing_row() {
        let db = Database::open_in_memory().unwrap();
        let mut a = sample_download("a", 1000);
        db.upsert_download(&a).unwrap();
        a.status = DownloadStatus::Completed;
        a.downloaded = 1000;
        a.speed_limit_kbps = 512;
        a.error = Some("x".into());
        a.save_dir_override = Some("E:\\Other".into());
        a.note = Some("updated note".into());
        db.upsert_download(&a).unwrap();
        let rows = db.load_downloads().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, DownloadStatus::Completed);
        assert_eq!(rows[0].downloaded, 1000);
        assert_eq!(rows[0].speed_limit_kbps, 512);
        assert_eq!(rows[0].save_dir_override.as_deref(), Some("E:\\Other"));
        assert_eq!(rows[0].note.as_deref(), Some("updated note"));
        // Clearing the optional fields persists as NULL.
        a.save_dir_override = None;
        a.note = None;
        db.upsert_download(&a).unwrap();
        let rows = db.load_downloads().unwrap();
        assert_eq!(rows[0].save_dir_override, None);
        assert_eq!(rows[0].note, None);
        db.delete_download("a").unwrap();
        assert!(db.load_downloads().unwrap().is_empty());
    }

    #[test]
    fn migration_adds_speed_limit_kbps_to_old_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        {
            // Database created by the previous schema version (no speed_limit_kbps).
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE settings (key TEXT PRIMARY KEY, value_json TEXT NOT NULL);
                 CREATE TABLE downloads (
                     id TEXT PRIMARY KEY, url TEXT NOT NULL, final_url TEXT, filename TEXT NOT NULL,
                     category TEXT NOT NULL, category_locked INTEGER NOT NULL DEFAULT 0,
                     save_path TEXT NOT NULL, temp_path TEXT NOT NULL, status TEXT NOT NULL,
                     total_size INTEGER NOT NULL DEFAULT 0, downloaded INTEGER NOT NULL DEFAULT 0,
                     segments_json TEXT NOT NULL DEFAULT '[]', connections INTEGER NOT NULL DEFAULT 8,
                     supports_ranges INTEGER NOT NULL DEFAULT 0, resumable INTEGER NOT NULL DEFAULT 0,
                     mime_type TEXT, error TEXT, error_code TEXT,
                     source TEXT NOT NULL DEFAULT 'manual', referrer TEXT, created_at INTEGER NOT NULL,
                     started_at INTEGER, completed_at INTEGER, peak_speed_bps REAL NOT NULL DEFAULT 0,
                     total_time_ms INTEGER NOT NULL DEFAULT 0, etag TEXT, last_modified TEXT,
                     cookies TEXT, user_agent TEXT, custom_filename INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE grabbed_links (
                     id TEXT PRIMARY KEY, url TEXT NOT NULL, filename TEXT, mime_type TEXT, size INTEGER,
                     source TEXT NOT NULL, page_url TEXT, referrer TEXT, cookies TEXT, user_agent TEXT,
                     created_at INTEGER NOT NULL
                 );
                 PRAGMA user_version = 1;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO downloads (id, url, filename, category, save_path, temp_path, status,
                     total_size, downloaded, segments_json, connections, created_at)
                 VALUES ('old-1', 'https://example.com/old.zip', 'old.zip', 'compressed',
                     'C:\\DL\\old.zip', 'C:\\DL\\old.zip.goliath.part', 'paused', 1000, 250, '[]', 4, 12345)",
                [],
            )
            .unwrap();
        }

        // Opening with the current schema adds the missing column without losing data.
        let db = Database::open(&path).unwrap();
        let rows = db.load_downloads().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.id, "old-1");
        assert_eq!(row.url, "https://example.com/old.zip");
        assert_eq!(row.filename, "old.zip");
        assert_eq!(row.category, Category::Compressed);
        assert_eq!(row.status, DownloadStatus::Paused);
        assert_eq!(row.downloaded, 250);
        assert_eq!(row.total_size, 1000);
        assert_eq!(row.connections, 4);
        assert_eq!(row.speed_limit_kbps, 0, "existing rows default to unlimited");
        assert_eq!(row.save_dir_override, None, "existing rows have no folder override");
        assert_eq!(row.note, None, "existing rows have no note");
        drop(db);

        // Reopening is idempotent, and the new columns persist on the migrated row.
        let db = Database::open(&path).unwrap();
        let mut rec = db.load_downloads().unwrap().remove(0);
        assert_eq!(rec.speed_limit_kbps, 0);
        rec.speed_limit_kbps = 777;
        rec.save_dir_override = Some("D:\\Saved\\Folder".into());
        rec.note = Some("migrated note".into());
        db.upsert_download(&rec).unwrap();
        drop(db);

        let db = Database::open(&path).unwrap();
        let rows = db.load_downloads().unwrap();
        assert_eq!(rows[0].speed_limit_kbps, 777);
        assert_eq!(rows[0].downloaded, 250);
        assert_eq!(rows[0].save_dir_override.as_deref(), Some("D:\\Saved\\Folder"));
        assert_eq!(rows[0].note.as_deref(), Some("migrated note"));
        drop(db);

        let conn = Connection::open(&path).unwrap();
        let mut stmt = conn.prepare("PRAGMA table_info(downloads)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        for expected in ["speed_limit_kbps", "save_dir_override", "note"] {
            assert!(cols.contains(&expected.to_string()), "missing column {expected}");
        }
        let user_version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(user_version, 3);
    }

    #[test]
    fn settings_round_trip_and_defaults_on_missing() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.load_settings().is_none());
        let mut s = Settings::default();
        s.max_concurrent_downloads = 5;
        s.custom_rules.push(CategoryRule {
            id: "r1".into(),
            pattern: "domain:example.com".into(),
            category: Category::Programs,
            enabled: true,
        });
        s.category_folders.insert(Category::Other, "Misc".into());
        db.save_settings(&s).unwrap();
        let loaded = db.load_settings().unwrap();
        assert_eq!(loaded.max_concurrent_downloads, 5);
        assert_eq!(loaded.category_folders.get(&Category::Other).map(String::as_str), Some("Misc"));
        assert_eq!(loaded.custom_rules.len(), 1);
        assert_eq!(loaded.custom_rules[0].pattern, "domain:example.com");
    }

    #[test]
    fn grabbed_links_round_trip() {
        let db = Database::open_in_memory().unwrap();
        let rec = GrabbedRecord {
            link: GrabbedLink {
                id: "g1".into(),
                url: "https://example.com/a.bin".into(),
                filename: Some("a.bin".into()),
                mime_type: Some("application/octet-stream".into()),
                size: Some(42),
                source: GrabbedSource::ContextMenu,
                page_url: Some("https://example.com".into()),
                referrer: None,
                created_at: now_ms(),
            },
            cookies: Some("c=1".into()),
            user_agent: Some("UA".into()),
        };
        db.upsert_grabbed(&rec).unwrap();
        let rows = db.load_grabbed().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].link.source, GrabbedSource::ContextMenu);
        assert_eq!(rows[0].cookies.as_deref(), Some("c=1"));
        db.delete_grabbed("g1").unwrap();
        assert!(db.load_grabbed().unwrap().is_empty());
        db.upsert_grabbed(&rec).unwrap();
        db.clear_grabbed().unwrap();
        assert!(db.load_grabbed().unwrap().is_empty());
    }
}
