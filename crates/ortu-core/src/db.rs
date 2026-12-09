use regex::{Regex, RegexBuilder};
use rusqlite::{params, Connection, Result};
use std::collections::HashMap;
use std::sync::Mutex;

pub struct ClipboardDB {
    conn: Mutex<Connection>,
    /// Whether the FTS5 full-text index is available; when false, search falls
    /// back to LIKE scans.
    fts_enabled: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct ClipboardItem {
    pub id: i64,
    pub content_type: String,
    pub raw_content: String,
    pub category: Option<String>,
    pub groups: Vec<String>,
    pub is_permanent: bool,
    pub created_at: String,
    pub description: Option<String>,
    pub is_manual: bool,
    // Marked sensitive: content is encrypted at rest and masked in the UI.
    #[serde(default)]
    pub is_sensitive: bool,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Group {
    pub id: i64,
    pub name: String,
    pub is_system: bool,
    #[serde(default)]
    pub is_secure: bool,
}

#[derive(serde::Serialize, Clone, Debug)]
pub struct SidebarCounts {
    pub all: i64,
    pub url: i64,
    pub text: i64,
    pub images: i64,
    pub files: i64,
    pub groups: HashMap<String, i64>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct BackupData {
    pub history: Vec<ClipboardItem>,
    pub groups: Vec<Group>,
    pub exported_at: String,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Snippet {
    pub id: i64,
    pub name: String,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
}

fn fuzzy_score(query: &str, text: &str) -> i32 {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 0;
    }
    let t = text.to_lowercase();
    if t.contains(&q) {
        return 1000 - (t.find(&q).unwrap_or(0) as i32);
    }

    let mut score = 0;
    let mut last_idx = 0usize;
    for qc in q.chars() {
        if let Some(pos) = t[last_idx..].find(qc) {
            score += 8;
            last_idx += pos + 1;
        } else {
            return -1;
        }
    }
    score
}

/// Builds an FTS5 MATCH query from free user text. Each alphanumeric token
/// becomes a quoted prefix term so partial words match. Returns None when there
/// are no usable tokens (caller falls back to LIKE).
fn build_fts_query(input: &str) -> Option<String> {
    let tokens: Vec<String> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

/// How much of each text a regex search reads.
const REGEX_SCAN_BYTES: usize = 256 * 1024;

/// The pattern of a `/pattern/` search term. Anything else is plain text, so
/// paths such as `/home/me/file` keep matching as typed.
fn regex_pattern(term: &str) -> Option<&str> {
    term.strip_prefix('/')?
        .strip_suffix('/')
        .filter(|pattern| !pattern.is_empty())
}

fn compile_regex(pattern: &str) -> std::result::Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
}

/// Whether `term` is written as a regex but cannot be compiled, in which case
/// the history search finds nothing.
pub fn is_invalid_regex(term: &str) -> bool {
    regex_pattern(term.trim()).is_some_and(|pattern| compile_regex(pattern).is_err())
}

fn regex_finds(regex: &Regex, text: &str) -> bool {
    let mut end = text.len().min(REGEX_SCAN_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    regex.is_match(&text[..end])
}

/// Matches what the user can read of an entry: never sensitive or encrypted
/// content, nor the hash that stands for an image.
fn regex_matches_item(regex: &Regex, item: &ClipboardItem) -> bool {
    let finds = |text: &str| regex_finds(regex, text);
    if item.description.as_deref().is_some_and(finds) {
        return true;
    }
    let content = item.raw_content.as_str();
    if item.is_sensitive || item.content_type == "image" || crate::crypto::is_encrypted(content) {
        return false;
    }
    if item.content_type == "files" {
        if let Ok(paths) = serde_json::from_str::<Vec<String>>(content) {
            return paths.iter().any(|path| finds(path));
        }
    }
    finds(content)
}

impl ClipboardDB {
    /// Opens `ortu.db` in the app data directory, falling back to a temporary
    /// or in-memory database when that is not possible.
    pub fn open(data_dir: Option<&std::path::Path>) -> Result<Self> {
        let conn = {
            let preferred_path = data_dir.map(|dir| dir.join("ortu.db"));

            if let Some(path) = preferred_path {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match Connection::open(&path) {
                    Ok(conn) => conn,
                    Err(e) => {
                        eprintln!(
                            "DB: failed to open preferred DB path '{}': {}. Falling back.",
                            path.display(),
                            e
                        );
                        Self::open_fallback_connection()?
                    }
                }
            } else {
                Self::open_fallback_connection()?
            }
        };

        Self::from_connection(conn)
    }

    /// Prepares the schema on an open connection.
    fn from_connection(conn: Connection) -> Result<Self> {
        // Performance pragmas: WAL + relaxed sync, in-memory temp tables, an
        // 8 MB page cache, 256 MB memory-mapped I/O, and bounded WAL checkpoints.
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -8000;
             PRAGMA mmap_size = 268435456;
             PRAGMA wal_autocheckpoint = 256;
             PRAGMA secure_delete = ON;",
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS groups (
                id INTEGER PRIMARY KEY,
                name TEXT UNIQUE NOT NULL,
                is_system BOOLEAN DEFAULT 0
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS history (
                id INTEGER PRIMARY KEY,
                content_type TEXT NOT NULL,
                raw_content TEXT NOT NULL,
                category TEXT,
                is_permanent BOOLEAN DEFAULT 0,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            )",
            [],
        )?;

        // Migration: Fix incorrect item_groups foreign key reference if it exists
        let needs_fix = {
            let mut stmt = conn.prepare("PRAGMA foreign_key_list('item_groups')")?;
            let mut rows = stmt.query([])?;
            let mut found = false;
            while let Some(row) = rows.next()? {
                let referenced_table: String = row.get(2)?;
                if referenced_table == "clipboard_items" {
                    found = true;
                    break;
                }
            }
            found
        };

        if needs_fix {
            println!("DB: Fixing incorrect item_groups schema...");
            conn.execute("DROP TABLE item_groups", [])?;
        }

        conn.execute(
            "CREATE TABLE IF NOT EXISTS item_groups (
                item_id INTEGER NOT NULL,
                group_id INTEGER NOT NULL,
                PRIMARY KEY (item_id, group_id),
                FOREIGN KEY(item_id) REFERENCES history(id) ON DELETE CASCADE,
                FOREIGN KEY(group_id) REFERENCES groups(id) ON DELETE CASCADE
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS item_group_confidence (
                item_id INTEGER NOT NULL,
                group_id INTEGER NOT NULL,
                confidence REAL NOT NULL,
                PRIMARY KEY (item_id, group_id),
                FOREIGN KEY(item_id) REFERENCES history(id) ON DELETE CASCADE,
                FOREIGN KEY(group_id) REFERENCES groups(id) ON DELETE CASCADE
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS app_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS snippets (
                id INTEGER PRIMARY KEY,
                name TEXT UNIQUE NOT NULL,
                body TEXT NOT NULL,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
            )",
            [],
        )?;

        // Content-addressed binary store for clipboard images. A history row of
        // content_type 'image' references a blob by storing its hash in
        // raw_content; identical images are deduplicated by hash.
        conn.execute(
            "CREATE TABLE IF NOT EXISTS blobs (
                hash TEXT PRIMARY KEY,
                mime TEXT NOT NULL,
                data BLOB NOT NULL,
                thumb BLOB,
                created_at DATETIME DEFAULT CURRENT_TIMESTAMP
            )",
            [],
        )?;

        // Migrate: add description, is_manual and is_sensitive columns if not present
        let _ = conn.execute("ALTER TABLE history ADD COLUMN description TEXT", []);
        let _ = conn.execute("ALTER TABLE history ADD COLUMN is_manual BOOLEAN DEFAULT 0", []);
        let _ = conn.execute("ALTER TABLE history ADD COLUMN is_sensitive BOOLEAN DEFAULT 0", []);
        let _ = conn.execute("ALTER TABLE groups ADD COLUMN is_secure BOOLEAN DEFAULT 0", []);

        // Migrate existing categories into groups table
        conn.execute(
            "INSERT OR IGNORE INTO groups (name) 
             SELECT DISTINCT category FROM history WHERE category IS NOT NULL",
            [],
        )?;

        // Migrate existing category column to item_groups
        match conn.execute(
            "INSERT OR IGNORE INTO item_groups (item_id, group_id)
             SELECT h.id, g.id 
             FROM history h
             JOIN groups g ON h.category = g.name
             WHERE h.category IS NOT NULL",
            [],
        ) {
            Ok(_) => {}                                         // Migration successful
            Err(e) => println!("DB: Migration warning: {}", e), // Log warning but verify app continues
        }

        // Add index for performance
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_created_at ON history(created_at DESC)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_item_groups_item_id ON item_groups(item_id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_item_groups_group_id ON item_groups(group_id)",
            [],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_item_group_confidence_item_id ON item_group_confidence(item_id)",
            [],
        )?;

        // Full-text search index (FTS5), mirroring `history` via triggers. May be
        // absent on some SQLite builds; degrade gracefully to LIKE search.
        let fts_enabled = Self::setup_fts(&conn).unwrap_or_else(|e| {
            eprintln!("DB: FTS5 unavailable, falling back to LIKE search: {}", e);
            false
        });

        Ok(ClipboardDB {
            conn: Mutex::new(conn),
            fts_enabled,
        })
    }

    /// Creates the FTS5 virtual table, sync triggers, and backfills the index
    /// once. Returns Ok(true) when FTS5 is ready.
    fn setup_fts(conn: &Connection) -> Result<bool> {
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS history_fts USING fts5(
                raw_content,
                description,
                content='history',
                content_rowid='id'
            );

            CREATE TRIGGER IF NOT EXISTS history_fts_ai AFTER INSERT ON history BEGIN
                INSERT INTO history_fts(rowid, raw_content, description)
                VALUES (new.id, new.raw_content, COALESCE(new.description, ''));
            END;

            CREATE TRIGGER IF NOT EXISTS history_fts_ad AFTER DELETE ON history BEGIN
                INSERT INTO history_fts(history_fts, rowid, raw_content, description)
                VALUES ('delete', old.id, old.raw_content, COALESCE(old.description, ''));
            END;

            CREATE TRIGGER IF NOT EXISTS history_fts_au AFTER UPDATE ON history BEGIN
                INSERT INTO history_fts(history_fts, rowid, raw_content, description)
                VALUES ('delete', old.id, old.raw_content, COALESCE(old.description, ''));
                INSERT INTO history_fts(rowid, raw_content, description)
                VALUES (new.id, new.raw_content, COALESCE(new.description, ''));
            END;",
        )?;

        // One-time backfill of existing rows (idempotent rebuild).
        let built: Option<String> = conn
            .query_row(
                "SELECT value FROM app_meta WHERE key = 'fts_built'",
                [],
                |row| row.get(0),
            )
            .ok();
        if built.as_deref() != Some("1") {
            conn.execute_batch("INSERT INTO history_fts(history_fts) VALUES('rebuild');")?;
            conn.execute(
                "INSERT INTO app_meta (key, value) VALUES ('fts_built', '1')
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [],
            )?;
        }

        // Without this the index keeps the text of deleted and rewritten rows.
        conn.execute_batch("INSERT INTO history_fts(history_fts, rank) VALUES('secure-delete', 1);")?;

        // Once: drop what earlier versions left behind.
        let scrubbed: bool = conn
            .query_row("SELECT 1 FROM app_meta WHERE key = 'fts_scrubbed'", [], |_| Ok(true))
            .unwrap_or(false);
        if !scrubbed {
            // Retried on the next start if it fails, for example on a full disk.
            let clean = conn.execute_batch(
                "INSERT INTO history_fts(history_fts) VALUES('rebuild');
                 VACUUM;",
            );
            if clean.is_ok() && Self::empty_write_ahead_log(conn) {
                conn.execute(
                    "INSERT OR IGNORE INTO app_meta (key, value) VALUES ('fts_scrubbed', '1')",
                    [],
                )?;
            }
        }

        Ok(true)
    }

    /// The write-ahead log keeps earlier versions of a page, clear text included.
    /// False when another connection kept the log from being emptied.
    fn empty_write_ahead_log(conn: &Connection) -> bool {
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get::<_, i64>(0))
            .is_ok_and(|busy| busy == 0)
    }

    fn open_fallback_connection() -> Result<Connection> {
        let temp_db = std::env::temp_dir().join("ortu").join("ortu.db");
        if let Some(parent) = temp_db.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        match Connection::open(&temp_db) {
            Ok(conn) => Ok(conn),
            Err(e) => {
                eprintln!(
                    "DB: failed to open fallback DB path '{}': {}. Using in-memory DB.",
                    temp_db.display(),
                    e
                );
                Connection::open_in_memory()
            }
        }
    }

    // --- Group CRUD ---

    fn ensure_group_with_type(
        tx: &rusqlite::Transaction<'_>,
        group_name: &str,
        is_system: bool,
    ) -> Result<i64> {
        tx.execute(
            "INSERT OR IGNORE INTO groups (name, is_system) VALUES (?1, ?2)",
            params![group_name, is_system],
        )?;
        tx.query_row(
            "SELECT id FROM groups WHERE name = ?1",
            params![group_name],
            |row| row.get(0),
        )
    }

    fn get_meta_value(tx: &rusqlite::Transaction<'_>, key: &str) -> Result<Option<String>> {
        let value = tx
            .query_row(
                "SELECT value FROM app_meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .ok();
        Ok(value)
    }

    fn set_meta_value(tx: &rusqlite::Transaction<'_>, key: &str, value: &str) -> Result<()> {
        tx.execute(
            "INSERT INTO app_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn clear_ephemeral_on_boot_change(&self, boot_session_id: &str) -> Result<bool> {
        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let tx = conn.transaction()?;
        let previous = Self::get_meta_value(&tx, "boot_session_id")?;
        let changed = previous.as_deref() != Some(boot_session_id);

        // "Keep history" mode (retention_days). Only "reboot" clears ephemeral
        // history on an OS reboot. Unset (forever) and "0"/"7"/"30"/"90" keep it
        // across reboots.
        let wipe_on_reboot =
            Self::get_meta_value(&tx, "retention_days")?.as_deref() == Some("reboot");

        let mut wiped = false;
        if changed {
            if wipe_on_reboot {
                // Clear ALL ungrouped + unpinned items (every content type,
                // including images/files). Pinned items and items in a user
                // (non-system) group are always kept.
                tx.execute(
                    "DELETE FROM history
                     WHERE is_permanent = 0
                       AND NOT EXISTS (
                         SELECT 1
                         FROM item_groups ig
                         JOIN groups g ON g.id = ig.group_id
                         WHERE ig.item_id = history.id
                           AND g.is_system = 0
                       )",
                    [],
                )?;
                wiped = true;
            }
            // Always advance the boot marker so each reboot is detected once,
            // regardless of the current mode.
            Self::set_meta_value(&tx, "boot_session_id", boot_session_id)?;
        }

        tx.commit()?;

        // Reclaim image blobs orphaned by the wipe.
        if wiped {
            let _ = Self::prune_orphan_blobs(&conn);
            Self::empty_write_ahead_log(&conn);
        }
        Ok(wiped)
    }

    pub fn create_group(&self, name: String) -> Result<i64> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute(
            "INSERT INTO groups (name, is_system) VALUES (?1, 0)",
            params![name],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn delete_group(&self, name: String) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        // Set items in this group to NULL or we can delete them.
        // The user request said "merging categories and group feature",
        // usually delete group means either clearing the tag or deleting items.
        // Let's clear the tag for now to be safe.
        conn.execute(
            "UPDATE history SET category = NULL WHERE category = ?1",
            params![name],
        )?;
        conn.execute("DELETE FROM groups WHERE name = ?1", params![name])?;
        Ok(())
    }

    pub fn rename_group(&self, old_name: String, new_name: String) -> Result<()> {
        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        // A name already taken must leave the entries' category as it was.
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE history SET category = ?1 WHERE category = ?2",
            params![new_name, old_name],
        )?;
        tx.execute(
            "UPDATE groups SET name = ?1 WHERE name = ?2",
            params![new_name, old_name],
        )?;
        tx.commit()
    }

    pub fn export_group(&self, name: String, path: std::path::PathBuf) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;

        let mut stmt = conn.prepare(
            "SELECT h.raw_content, h.description
             FROM history h
             JOIN item_groups ig ON h.id = ig.item_id
             JOIN groups g ON ig.group_id = g.id
             WHERE g.name = ?1
             ORDER BY h.created_at DESC, h.id DESC",
        )?;

        let rows: Vec<(String, Option<String>)> = stmt
            .query_map(params![name], |row| Ok((row.get(0)?, row.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect();

        let total = rows.len();
        let exported_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let divider = "═".repeat(72);
        let thin = "─".repeat(72);

        let mut out = String::new();
        out.push('\u{FEFF}'); // UTF-8 BOM so text editors detect encoding correctly

        out.push_str(&format!("{divider}\n"));
        out.push_str(&format!("  ORTU GROUP EXPORT  —  {name}\n"));
        out.push_str(&format!("  Exported : {exported_at}\n"));
        out.push_str(&format!("  Items    : {total}\n"));
        out.push_str(&format!("{divider}\n"));

        for (i, (content, description)) in rows.iter().enumerate() {
            if i > 0 {
                out.push_str(&format!("{thin}\n"));
            }

            if let Some(desc) = description {
                if !desc.trim().is_empty() {
                    out.push_str(&format!("Description: {desc}\n"));
                }
            }

            out.push('\n');
            for line in content.lines() {
                out.push_str(&format!("  {line}\n"));
            }
            out.push('\n');
        }

        out.push_str(&format!("{divider}\n"));
        out.push_str(&format!("  End of export  —  {name}  ({total} items)\n"));
        out.push_str(&format!("{divider}\n"));

        std::fs::write(path, out)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        Ok(())
    }

    pub fn export_all_txt(&self, path: std::path::PathBuf) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;

        let mut stmt = conn.prepare(
            "SELECT h.raw_content, h.description
             FROM history h
             ORDER BY h.created_at DESC, h.id DESC",
        )?;

        let rows: Vec<(String, Option<String>)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect();

        let total = rows.len();
        let exported_at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let divider = "═".repeat(72);
        let thin = "─".repeat(72);

        let mut out = String::new();
        out.push('\u{FEFF}'); // UTF-8 BOM so text editors detect encoding correctly

        out.push_str(&format!("{divider}\n"));
        out.push_str("  ORTU CLIPBOARD EXPORT\n");
        out.push_str(&format!("  Exported : {exported_at}\n"));
        out.push_str(&format!("  Total    : {total} item(s)\n"));
        out.push_str(&format!("{divider}\n"));

        for (i, (content, description)) in rows.iter().enumerate() {
            if i > 0 {
                out.push_str(&format!("{thin}\n"));
            }

            if let Some(desc) = description {
                if !desc.trim().is_empty() {
                    out.push_str(&format!("Description: {desc}\n"));
                }
            }

            out.push('\n');
            for line in content.lines() {
                out.push_str(&format!("  {line}\n"));
            }
            out.push('\n');
        }

        out.push_str(&format!("{divider}\n"));
        out.push_str(&format!("  End of export — {total} item(s)\n"));
        out.push_str(&format!("{divider}\n"));

        std::fs::write(path, out)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        Ok(())
    }

    pub fn import_group(&self, name: String, path: std::path::PathBuf) -> Result<()> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        let items: Vec<&str> = content.split("\n---\n").collect();

        // Ensure group exists
        let _ = self.create_group(name.clone());

        for item in items {
            if !item.trim().is_empty() {
                let _ = self.insert_item(item.to_string(), Some(name.clone()));
            }
        }
        Ok(())
    }

    pub fn insert_item(&self, content: String, category: Option<String>) -> Result<i64> {
        let mut groups: Vec<(String, f32)> = Vec::new();
        if let Some(cat) = category.clone() {
            groups.push((cat, 1.0));
        }
        self.insert_item_with_groups("text", content, category, groups, false, false, None)
    }

    pub fn insert_auto_grouped_content(
        &self,
        content_type: &str,
        content: String,
        groups: Vec<(String, f32)>,
        is_sensitive: bool,
    ) -> Result<i64> {
        let primary = groups.first().map(|(name, _)| name.clone());
        self.insert_item_with_groups(content_type, content, primary, groups, true, is_sensitive, None)
    }

    /// Stores a PNG and the history row that references it by hash in one
    /// transaction, so a concurrent retention pass never sees the bytes as
    /// orphaned.
    pub fn insert_image(&self, hash: &str, png: &[u8], thumb: &[u8]) -> Result<i64> {
        self.insert_item_with_groups(
            "image",
            hash.to_string(),
            Some("Images".to_string()),
            vec![("Images".to_string(), 1.0)],
            true,
            false,
            Some((png, thumb)),
        )
    }

    fn insert_item_with_groups(
        &self,
        content_type: &str,
        content: String,
        primary_category: Option<String>,
        groups: Vec<(String, f32)>,
        system_groups: bool,
        is_sensitive: bool,
        image: Option<(&[u8], &[u8])>,
    ) -> Result<i64> {
        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let tx = conn.transaction()?;

        if let Some((png, thumb)) = image {
            tx.execute(
                "INSERT OR IGNORE INTO blobs (hash, mime, data, thumb) VALUES (?1, 'image/png', ?2, ?3)",
                params![content, png, thumb],
            )?;
        }

        let existing_item_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM history WHERE raw_content = ?1 ORDER BY created_at DESC LIMIT 1",
                params![content],
                |row| row.get(0),
            )
            .ok();

        let item_id = if let Some(id) = existing_item_id {
            tx.execute(
                "UPDATE history
                 SET created_at = CURRENT_TIMESTAMP,
                     category = COALESCE(?1, category),
                     content_type = ?2,
                     is_sensitive = ?3
                 WHERE id = ?4",
                params![primary_category, content_type, is_sensitive, id],
            )?;
            id
        } else {
            tx.execute(
                "INSERT INTO history (content_type, raw_content, category, is_manual, is_sensitive) VALUES (?1, ?2, ?3, 0, ?4)",
                params![content_type, content, primary_category, is_sensitive],
            )?;
            tx.last_insert_rowid()
        };

        for (group_name, confidence) in groups {
            let trimmed = group_name.trim();
            if trimmed.is_empty() {
                continue;
            }
            let group_id = Self::ensure_group_with_type(&tx, trimmed, system_groups)?;
            tx.execute(
                "INSERT OR IGNORE INTO item_groups (item_id, group_id) VALUES (?1, ?2)",
                params![item_id, group_id],
            )?;
            tx.execute(
                "INSERT INTO item_group_confidence (item_id, group_id, confidence)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(item_id, group_id) DO UPDATE SET confidence = excluded.confidence",
                params![item_id, group_id, confidence.max(0.0)],
            )?;
        }

        tx.commit()?;
        drop(conn);

        // Enforce the retention limits now rather than at the next hourly pass,
        // so the oldest entry rotates out as the new one arrives.
        let _ = self.prune_expired();
        Ok(item_id)
    }

    /// Splits "<group> <search>". Group names may contain spaces, so the longest
    /// existing name wins; otherwise the first word is the filter.
    fn split_group_filter<'a>(conn: &Connection, filter: &'a str) -> Result<(String, &'a str)> {
        let mut stmt = conn.prepare("SELECT name FROM groups ORDER BY length(name) DESC")?;
        for name in stmt.query_map([], |row| row.get::<_, String>(0))? {
            let name = name?;
            match filter.strip_prefix(&name) {
                Some("") => return Ok((name, "")),
                Some(rest) if rest.starts_with(' ') => return Ok((name, &rest[1..])),
                _ => {}
            }
        }
        let (name, term) = filter.split_once(' ').unwrap_or((filter, ""));
        Ok((name.to_string(), term))
    }

    /// History as the user sees it: with `hide_grouped_entries` on, anything in
    /// one of their groups is left out unless a group or type filter is used.
    /// Secure groups never show outside themselves.
    pub fn get_history(&self, search: Option<String>) -> Result<Vec<ClipboardItem>> {
        let hide = self.get_setting("hide_grouped_entries")?.as_deref() == Some("1");
        self.query_history(search, hide, true)
    }

    pub fn query_history(
        &self,
        search: Option<String>,
        hide_grouped: bool,
        hide_secure: bool,
    ) -> Result<Vec<ClipboardItem>> {
        let not_secure = |table: &str| {
            if !hide_secure {
                return "1".to_string();
            }
            format!(
                "NOT EXISTS (
                    SELECT 1 FROM item_groups sig
                    JOIN groups sg ON sig.group_id = sg.id
                    WHERE sig.item_id = {table}.id AND sg.is_secure = 1
                )"
            )
        };
        // Applied in SQL so that hidden rows don't count against the LIMIT.
        let ungrouped = if hide_grouped {
            "NOT EXISTS (
                SELECT 1 FROM item_groups ig
                JOIN groups g ON ig.group_id = g.id
                WHERE ig.item_id = history.id AND g.is_system = 0
            )"
        } else {
            "1"
        };
        let visible = format!("{ungrouped} AND {}", not_secure("history"));
        let typed = not_secure("h");
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut stmt;
        let mut rows;
        let mut fuzzy_query: Option<String> = None;
        // A regex is applied while reading the rows, so its queries select
        // everything in scope and the limit counts matches only.
        let mut regex: Option<Regex> = None;
        let mut max_matches = 100;
        // Set for a search outside any filter, which also matches these names.
        let mut group_names: Option<HashMap<i64, Vec<String>>> = None;

        if let Some(s) = search {
            if s.starts_with("group:") || s.starts_with("category:") {
                let filter = s
                    .trim_start_matches("group:")
                    .trim_start_matches("category:");
                let (group_name, search_term) = Self::split_group_filter(&conn, filter)?;
                let mut search_pattern = format!("%{}%", search_term);
                let (mut limit, mut group_limit) = (100, 1000);
                if let Some(pattern) = regex_pattern(search_term) {
                    let Ok(compiled) = compile_regex(pattern) else {
                        return Ok(Vec::new());
                    };
                    regex = Some(compiled);
                    search_pattern = "%".to_string();
                    (limit, group_limit) = (-1, -1);
                }

                if group_name.eq_ignore_ascii_case("text") {
                    stmt = conn.prepare(&format!(
                        "SELECT h.id, h.content_type, h.raw_content, h.category, h.is_permanent, h.created_at, h.description, COALESCE(h.is_manual, 0), COALESCE(h.is_sensitive, 0)
                         FROM history h
                         WHERE {typed} AND h.content_type = 'text' AND (h.raw_content LIKE ?1 OR h.description LIKE ?1)
                         ORDER BY h.is_permanent DESC, h.created_at DESC, h.id DESC
                         LIMIT {limit}"
                    ))?;
                    rows = stmt.query(params![search_pattern])?;
                } else if group_name.eq_ignore_ascii_case("images") {
                    stmt = conn.prepare(&format!(
                        "SELECT h.id, h.content_type, h.raw_content, h.category, h.is_permanent, h.created_at, h.description, COALESCE(h.is_manual, 0), COALESCE(h.is_sensitive, 0)
                         FROM history h
                         WHERE {typed} AND h.content_type = 'image' AND (h.raw_content LIKE ?1 OR h.description LIKE ?1)
                         ORDER BY h.is_permanent DESC, h.created_at DESC, h.id DESC
                         LIMIT {limit}"
                    ))?;
                    rows = stmt.query(params![search_pattern])?;
                } else if group_name.eq_ignore_ascii_case("files") {
                    stmt = conn.prepare(&format!(
                        "SELECT h.id, h.content_type, h.raw_content, h.category, h.is_permanent, h.created_at, h.description, COALESCE(h.is_manual, 0), COALESCE(h.is_sensitive, 0)
                         FROM history h
                         WHERE {typed} AND h.content_type = 'files' AND (h.raw_content LIKE ?1 OR h.description LIKE ?1)
                         ORDER BY h.is_permanent DESC, h.created_at DESC, h.id DESC
                         LIMIT {limit}"
                    ))?;
                    rows = stmt.query(params![search_pattern])?;
                } else if group_name.eq_ignore_ascii_case("url")
                    || group_name.eq_ignore_ascii_case("urls")
                {
                    stmt = conn.prepare(&format!(
                        "SELECT DISTINCT h.id, h.content_type, h.raw_content, h.category, h.is_permanent, h.created_at, h.description, COALESCE(h.is_manual, 0), COALESCE(h.is_sensitive, 0)
                         FROM history h
                         LEFT JOIN item_groups ig ON h.id = ig.item_id
                         LEFT JOIN groups g ON ig.group_id = g.id
                         WHERE {typed} AND (
                            g.name = 'URL'
                            OR h.raw_content LIKE 'http://%'
                            OR h.raw_content LIKE 'https://%'
                            OR h.raw_content LIKE 'ftp://%'
                         ) AND (h.raw_content LIKE ?1 OR h.description LIKE ?1)
                         ORDER BY h.is_permanent DESC, h.created_at DESC, h.id DESC
                         LIMIT {limit}"
                    ))?;
                    rows = stmt.query(params![search_pattern])?;
                } else {
                    if regex.is_some() {
                        max_matches = 1000;
                    }
                    stmt = conn.prepare(&format!(
                        "SELECT DISTINCT h.id, h.content_type, h.raw_content, h.category, h.is_permanent, h.created_at, h.description, COALESCE(h.is_manual, 0), COALESCE(h.is_sensitive, 0)
                         FROM history h
                         JOIN item_groups ig ON h.id = ig.item_id
                         JOIN groups g ON ig.group_id = g.id
                         WHERE g.name = ?1
                           AND ((COALESCE(h.is_sensitive, 0) = 0 AND h.raw_content LIKE ?2)
                                OR COALESCE(h.description, '') LIKE ?2)
                         ORDER BY h.is_permanent DESC, h.created_at DESC, h.id DESC
                         LIMIT {group_limit}"
                    ))?;
                    rows = stmt.query(params![group_name, search_pattern])?;
                }
            } else if let Some(pattern) = regex_pattern(&s) {
                let Ok(compiled) = compile_regex(pattern) else {
                    return Ok(Vec::new());
                };
                regex = Some(compiled);
                let mut names: HashMap<i64, Vec<String>> = HashMap::new();
                let mut named = conn.prepare(
                    "SELECT ig.item_id, g.name FROM item_groups ig
                     JOIN groups g ON ig.group_id = g.id",
                )?;
                for row in named.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
                    let (id, name) = row?;
                    names.entry(id).or_default().push(name);
                }
                group_names = Some(names);
                stmt = conn.prepare(&format!(
                    "SELECT id, content_type, raw_content, category, is_permanent, created_at, description, COALESCE(is_manual, 0), COALESCE(is_sensitive, 0)
                     FROM history
                     WHERE {visible}
                     ORDER BY is_permanent DESC, created_at DESC, id DESC"
                ))?;
                rows = stmt.query([])?;
            } else {
                fuzzy_query = Some(s.clone());
                let pattern = format!("%{}%", s);
                // Fast path: FTS5 retrieves content/description candidates; we
                // still match category/group names for parity, then the Rust
                // fuzzy reranker orders the candidate set.
                match (self.fts_enabled, build_fts_query(&s)) {
                    (true, Some(fts)) => {
                        stmt = conn.prepare(&format!(
                            "SELECT id, content_type, raw_content, category, is_permanent, created_at, description, COALESCE(is_manual, 0), COALESCE(is_sensitive, 0)
                             FROM history
                             WHERE {visible} AND (id IN (SELECT rowid FROM history_fts WHERE history_fts MATCH ?1)
                                OR category LIKE ?2
                                OR EXISTS (
                                    SELECT 1
                                    FROM item_groups ig
                                    JOIN groups g ON ig.group_id = g.id
                                    WHERE ig.item_id = history.id AND g.name LIKE ?2
                                ))
                             ORDER BY is_permanent DESC, created_at DESC, id DESC
                             LIMIT 500"
                        ))?;
                        rows = stmt.query(params![fts, pattern])?;
                    }
                    _ => {
                        // Fallback: LIKE scan (FTS unavailable or no usable tokens).
                        stmt = conn.prepare(&format!(
                            "SELECT id, content_type, raw_content, category, is_permanent, created_at, description, COALESCE(is_manual, 0), COALESCE(is_sensitive, 0)
                             FROM history
                             WHERE {visible} AND (raw_content LIKE ?1
                                OR description LIKE ?1
                                OR category LIKE ?1
                                OR EXISTS (
                                    SELECT 1
                                    FROM item_groups ig
                                    JOIN groups g ON ig.group_id = g.id
                                    WHERE ig.item_id = history.id AND g.name LIKE ?1
                                ))
                             ORDER BY is_permanent DESC, created_at DESC, id DESC
                             LIMIT 500"
                        ))?;
                        rows = stmt.query(params![pattern])?;
                    }
                }
            }
        } else {
            stmt = conn.prepare(&format!(
                "SELECT id, content_type, raw_content, category, is_permanent, created_at, description, COALESCE(is_manual, 0), COALESCE(is_sensitive, 0)
                 FROM history
                 WHERE {visible}
                 ORDER BY is_permanent DESC, created_at DESC, id DESC
                 LIMIT 100"
            ))?;
            rows = stmt.query([])?;
        }

        let mut items = Vec::new();
        let mut item_ids = Vec::new();

        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let is_sensitive: bool = row.get(8)?;
            // Sensitive items are never sent to the UI in clear; the content
            // stays encrypted at rest and is only revealed on explicit request.
            let raw_content: String = if is_sensitive {
                String::new()
            } else {
                row.get(2)?
            };
            let item = ClipboardItem {
                id,
                content_type: row.get(1)?,
                raw_content,
                category: row.get(3)?,
                groups: Vec::new(),
                is_permanent: row.get(4)?,
                created_at: row.get(5)?,
                description: row.get(6)?,
                is_manual: row.get(7)?,
                is_sensitive,
            };
            if let Some(regex) = &regex {
                let named = group_names.as_ref().is_some_and(|names| {
                    item.category
                        .iter()
                        .chain(names.get(&id).into_iter().flatten())
                        .any(|name| regex_finds(regex, name))
                });
                if !named && !regex_matches_item(regex, &item) {
                    continue;
                }
            }
            item_ids.push(id);
            items.push(item);
            if regex.is_some() && items.len() == max_matches {
                break;
            }
        }

        // Fetch groups for these items
        if !item_ids.is_empty() {
            // SQLite has a limit on the number of variables (usually 999).
            // For larger sets, we can use a temporary table or chunk the requests.
            // Since this is for a UI list (limited to 100), we are safe for now,
            // but for backup/restore we need to be careful.
            // Let's implement chunking as a safety measure.
            let mut groups_map: HashMap<i64, Vec<String>> = HashMap::new();

            for chunk in item_ids.chunks(900) {
                let placeholders: Vec<String> = chunk.iter().map(|_| "?".to_string()).collect();
                let sql = format!(
                    "SELECT ig.item_id, g.name 
                     FROM item_groups ig
                     JOIN groups g ON ig.group_id = g.id
                     WHERE ig.item_id IN ({})",
                    placeholders.join(",")
                );

                let mut stmt = conn.prepare(&sql)?;
                let params = rusqlite::params_from_iter(chunk.iter());
                let mut group_rows = stmt.query(params)?;

                while let Some(row) = group_rows.next()? {
                    let item_id: i64 = row.get(0)?;
                    let group_name: String = row.get(1)?;
                    groups_map.entry(item_id).or_default().push(group_name);
                }
            }

            for item in &mut items {
                if let Some(g_list) = groups_map.get(&item.id) {
                    item.groups = g_list.clone();
                }
            }
        }

        if let Some(query) = fuzzy_query {
            let mut ranked: Vec<(i32, ClipboardItem)> = items
                .into_iter()
                .filter_map(|item| {
                    let group_text = item.groups.join(" ");
                    let combined = format!(
                        "{} {} {} {}",
                        item.raw_content,
                        item.description.clone().unwrap_or_default(),
                        item.category.clone().unwrap_or_default(),
                        group_text
                    );
                    let score = fuzzy_score(&query, &combined);
                    if score >= 0 {
                        Some((score, item))
                    } else {
                        None
                    }
                })
                .collect();
            ranked.sort_by(|a, b| b.0.cmp(&a.0));
            items = ranked.into_iter().take(100).map(|(_, item)| item).collect();
        }

        Ok(items)
    }

    pub fn add_to_group(&self, item_id: i64, group_name: String) -> Result<()> {
        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let tx = conn.transaction()?;

        // Check if item exists to avoid generic FK error
        let item_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM history WHERE id = ?1)",
            params![item_id],
            |row| row.get(0),
        )?;

        if !item_exists {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }

        // Ensure group exists
        let group_id = Self::ensure_group_with_type(&tx, &group_name, false)?;

        tx.execute(
            "INSERT OR IGNORE INTO item_groups (item_id, group_id) VALUES (?1, ?2)",
            params![item_id, group_id],
        )?;

        tx.commit()?;
        Ok(())
    }

    /// Files an entry into a group, encrypting it at once if the group is secure.
    pub fn add_to_group_and_seal(
        &self,
        item_id: i64,
        group: &str,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<(), String> {
        self.check_fits_group(item_id, group)?;
        self.add_to_group(item_id, group.to_string())
            .map_err(|e| e.to_string())?;
        self.seal_secure_groups(key)
    }

    /// Images and files cannot be encrypted, so secure groups only take text.
    pub fn check_fits_group(&self, item_id: i64, group: &str) -> std::result::Result<(), String> {
        let secure = self.secure_groups().map_err(|e| e.to_string())?;
        if !secure.iter().any(|name| name == group) {
            return Ok(());
        }
        match self.get_item_payload(item_id).map_err(|e| e.to_string())?.0.as_str() {
            "text" => Ok(()),
            _ => Err("Only text can go into a secure group".to_string()),
        }
    }

    /// Encrypts whatever has just landed in a secure group. `key` is only asked
    /// for when there is a secure group.
    pub fn seal_secure_groups(
        &self,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<(), String> {
        if self.secure_groups().map_err(|e| e.to_string())?.is_empty() {
            return Ok(());
        }
        self.seal_secure_items(&key()?).map_err(|e| e.to_string())
    }

    pub fn remove_from_group(&self, item_id: i64, group_name: String) -> Result<()> {
        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let tx = conn.transaction()?;

        let group_id_res: Result<i64> = tx.query_row(
            "SELECT id FROM groups WHERE name = ?1",
            params![group_name],
            |row| row.get(0),
        );

        if let Ok(group_id) = group_id_res {
            tx.execute(
                "DELETE FROM item_groups WHERE item_id = ?1 AND group_id = ?2",
                params![item_id, group_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_category(&self, id: i64, category: String) -> Result<()> {
        // Updated to use new Group commands for compatibility
        // But for "set_category", usually implies "move to ONLY this group" or "add tag"?
        // Given the request said "Removing from a group does not delete the item",
        // likely we are moving towards tags.
        // For backwards compatibility with the UI calls "set_category", let's treat it as ADD to group for now,
        // OR distinct logic. The user request "Groups are user-defined collections... Items can belong to Zero, One, Multiple".
        // The UI currently has "Drag to group", which usually implies "Add".
        // Let's implement set_category as: Clear old groups? No, that's destructive.
        // Let's implement it as Add To Group for now.
        // BUT, the existing UI might expect it to assume it's the *only* category if we are filtering.
        // Actually, let's keep `category` column updated for now as a "primary" category or just for backward compat
        // until we fully migrate the UI.

        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;

        // Update legacy column
        conn.execute(
            "UPDATE history SET category = ?1 WHERE id = ?2",
            params![category, id],
        )?;

        // Update new relation
        drop(conn); // Unlock to call other method
        self.add_to_group(id, category)
    }

    pub fn find_similar_category(&self, content: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        if content.len() < 5 {
            return Ok(None);
        }

        let first_word = content.split_whitespace().next().unwrap_or("");
        if first_word.is_empty() {
            return Ok(None);
        }

        let pattern = format!("{}%", first_word);

        // Prefer user-defined groups associated with similar items (most common wins)
        let mut stmt = conn.prepare(
            "SELECT g.name, COUNT(*) AS cnt
             FROM history h
             JOIN item_groups ig ON h.id = ig.item_id
             JOIN groups g ON ig.group_id = g.id
             WHERE h.raw_content LIKE ?1 AND g.is_system = 0
             GROUP BY g.name
             ORDER BY cnt DESC
             LIMIT 1",
        )?;
        let mut rows = stmt.query(params![pattern])?;
        if let Some(row) = rows.next()? {
            return Ok(Some(row.get(0)?));
        }

        // Fallback: legacy category column
        let mut stmt2 = conn.prepare(
            "SELECT category FROM history
             WHERE category IS NOT NULL AND raw_content LIKE ?1
             LIMIT 1",
        )?;
        let mut rows2 = stmt2.query(params![pattern])?;
        if let Some(row) = rows2.next()? {
            return Ok(Some(row.get(0)?));
        }

        Ok(None)
    }

    pub fn update_item(
        &self,
        id: i64,
        content: String,
        description: Option<String>,
    ) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute(
            "UPDATE history SET raw_content = ?1, description = ?2 WHERE id = ?3",
            params![content, description, id],
        )?;
        Self::empty_write_ahead_log(&conn);
        Ok(())
    }

    pub fn delete_item(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute("DELETE FROM history WHERE id = ?1", params![id])?;
        let _ = Self::prune_orphan_blobs(&conn);
        Self::empty_write_ahead_log(&conn);
        Ok(())
    }

    pub fn get_item_payload(&self, id: i64) -> Result<(String, String)> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.query_row(
            "SELECT content_type, raw_content FROM history WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }

    /// Replaces an item's stored content and sets its sensitive flag. Used when
    /// marking (store ciphertext) or unmarking (store plaintext) an item.
    pub fn set_raw_and_sensitive(&self, id: i64, content: &str, is_sensitive: bool) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute(
            "UPDATE history SET raw_content = ?1, is_sensitive = ?2 WHERE id = ?3",
            params![content, is_sensitive, id],
        )?;
        if is_sensitive {
            Self::empty_write_ahead_log(&conn);
        }
        Ok(())
    }

    /// Marks an entry sensitive, encrypting its content, or clears the mark and
    /// restores the text.
    pub fn set_item_sensitive(
        &self,
        id: i64,
        sensitive: bool,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<(), String> {
        let (_content_type, raw_content) = self.get_item_payload(id).map_err(|e| e.to_string())?;
        let key = key()?;

        if sensitive {
            if crate::crypto::is_encrypted(&raw_content) {
                return Ok(()); // already encrypted
            }
            let enc = crate::crypto::encrypt(&key, &raw_content)?;
            self.set_raw_and_sensitive(id, &enc, true).map_err(|e| e.to_string())
        } else {
            if self.in_secure_group(id).map_err(|e| e.to_string())? {
                return Err("This entry is in a secure group; remove it from the group first".to_string());
            }
            let plain = if crate::crypto::is_encrypted(&raw_content) {
                crate::crypto::decrypt(&key, &raw_content)?
            } else {
                raw_content
            };
            self.set_raw_and_sensitive(id, &plain, false).map_err(|e| e.to_string())
        }
    }

    /// The plaintext of an entry, for an explicit reveal.
    pub fn reveal_item(
        &self,
        id: i64,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<String, String> {
        let (_content_type, raw_content) = self.get_item_payload(id).map_err(|e| e.to_string())?;
        crate::paste::plaintext(&raw_content, key)
    }

    /// Replaces an entry's content and label. A sensitive entry is refused, so
    /// clear text never lands on one; whatever is in a secure group is only
    /// written when it can be encrypted.
    pub fn edit_item(
        &self,
        id: i64,
        content: String,
        description: Option<String>,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<(), String> {
        if content.trim().is_empty() {
            return Err("Content cannot be empty".to_string());
        }
        let items = self.get_items_by_ids(&[id]).map_err(|e| e.to_string())?;
        let item = items.first().ok_or_else(|| "This entry no longer exists".to_string())?;
        if item.is_sensitive {
            return Err("Unmask this item before editing".to_string());
        }
        let update = || self.update_item(id, content, description).map_err(|e| e.to_string());
        if self.in_secure_group(id).map_err(|e| e.to_string())? {
            let key = key()?;
            update()?;
            self.seal_secure_items(&key).map_err(|e| e.to_string())
        } else {
            update()?;
            self.seal_secure_groups(key)
        }
    }

    /// Fetches items by id (for the paste stack), masking sensitive content and
    /// returning them in the same order as `ids`.
    pub fn get_items_by_ids(&self, ids: &[i64]) -> Result<Vec<ClipboardItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let placeholders: Vec<String> = ids.iter().map(|_| "?".to_string()).collect();
        let sql = format!(
            "SELECT id, content_type, raw_content, category, is_permanent, created_at, description, COALESCE(is_manual, 0), COALESCE(is_sensitive, 0)
             FROM history WHERE id IN ({})",
            placeholders.join(",")
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(ids.iter()), |row| {
            let is_sensitive: bool = row.get(8)?;
            let raw_content: String = if is_sensitive { String::new() } else { row.get(2)? };
            Ok(ClipboardItem {
                id: row.get(0)?,
                content_type: row.get(1)?,
                raw_content,
                category: row.get(3)?,
                groups: Vec::new(),
                is_permanent: row.get(4)?,
                created_at: row.get(5)?,
                description: row.get(6)?,
                is_manual: row.get(7)?,
                is_sensitive,
            })
        })?;
        let mut by_id: HashMap<i64, ClipboardItem> = HashMap::new();
        for r in rows {
            let item = r?;
            by_id.insert(item.id, item);
        }
        Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
    }

    // --- App settings (key/value in app_meta) ---

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        Ok(conn
            .query_row(
                "SELECT value FROM app_meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .ok())
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute(
            "INSERT INTO app_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // --- Image blob store ---

    /// Full binary payload for a blob hash.
    pub fn get_blob(&self, hash: &str) -> Result<Vec<u8>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.query_row("SELECT data FROM blobs WHERE hash = ?1", params![hash], |row| {
            row.get(0)
        })
    }

    /// Full PNG of an image entry.
    pub fn get_item_image(&self, id: i64) -> Result<Vec<u8>> {
        let (content_type, hash) = self.get_item_payload(id)?;
        if content_type != "image" {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        self.get_blob(&hash)
    }

    /// Thumbnail for a blob hash, falling back to the full data.
    pub fn get_blob_thumb(&self, hash: &str) -> Result<Vec<u8>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.query_row(
            "SELECT COALESCE(thumb, data) FROM blobs WHERE hash = ?1",
            params![hash],
            |row| row.get(0),
        )
    }

    /// Removes blobs no longer referenced by any image history row.
    fn prune_orphan_blobs(conn: &Connection) -> Result<()> {
        conn.execute(
            "DELETE FROM blobs WHERE hash NOT IN (
                 SELECT raw_content FROM history WHERE content_type = 'image'
             )",
            [],
        )?;
        Ok(())
    }

    pub fn toggle_permanent(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute(
            "UPDATE history SET is_permanent = NOT is_permanent WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    pub fn prune_expired(&self) -> Result<()> {
        // Configurable retention (settings in app_meta). Pinned items are always
        // kept and never count toward the max-items limit.
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let get_int = |key: &str| -> Option<i64> {
            conn.query_row(
                "SELECT value FROM app_meta WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
        };

        // Retention only ever removes "ephemeral" items: NOT pinned and NOT in
        // any user-defined (non-system) group. Pinned and grouped items are
        // kept forever.
        let not_curated = "is_permanent = 0
             AND NOT EXISTS (
                 SELECT 1 FROM item_groups ig
                 JOIN groups g ON g.id = ig.group_id
                 WHERE ig.item_id = history.id AND g.is_system = 0
             )";

        let mut removed = 0;

        // Age-based: delete ephemeral items older than N days (0 = keep forever).
        if let Some(days) = get_int("retention_days") {
            if days > 0 {
                removed += conn.execute(
                    &format!(
                        "DELETE FROM history
                         WHERE {not_curated}
                           AND created_at < datetime('now', '-{days} days')"
                    ),
                    [],
                )?;
            }
        }

        // Count-based: keep only the newest N ephemeral items (0 = unlimited).
        if let Some(max) = get_int("retention_max_items") {
            if max > 0 {
                removed += conn.execute(
                    &format!(
                        "DELETE FROM history
                         WHERE {not_curated}
                           AND id NOT IN (
                             SELECT id FROM history h2
                             WHERE h2.is_permanent = 0
                               AND NOT EXISTS (
                                 SELECT 1 FROM item_groups ig
                                 JOIN groups g ON g.id = ig.group_id
                                 WHERE ig.item_id = h2.id AND g.is_system = 0
                               )
                             ORDER BY h2.created_at DESC, h2.id DESC
                             LIMIT ?1
                           )"
                    ),
                    params![max],
                )?;
            }
        }

        let _ = Self::prune_orphan_blobs(&conn);
        if removed > 0 {
            Self::empty_write_ahead_log(&conn);
        }
        Ok(())
    }

    // --- Secure groups: encrypted entries that stay inside the group ---

    pub fn secure_groups(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut stmt = conn.prepare("SELECT name FROM groups WHERE is_secure = 1 ORDER BY name")?;
        let names = stmt.query_map([], |row| row.get(0))?;
        names.collect()
    }

    pub fn set_group_secure(&self, name: &str, secure: bool) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute(
            "UPDATE groups SET is_secure = ?1 WHERE name = ?2 AND is_system = 0",
            params![secure, name],
        )?;
        Ok(())
    }

    /// Marks a group as secure, encrypting its entries at once, or stops doing so, which
    /// decrypts nothing. The key is asked for before anything changes, so that a group is
    /// never left secure with clear text in it for want of one.
    pub fn set_group_secure_and_seal(
        &self,
        name: &str,
        secure: bool,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<(), String> {
        if !secure {
            self.set_group_secure(name, false).map_err(|e| e.to_string())?;
            return self.seal_secure_groups(key);
        }
        if self.group_has_non_text(name).map_err(|e| e.to_string())? {
            return Err("Remove images and files from this group first".to_string());
        }
        let key = key()?;
        self.set_group_secure(name, true).map_err(|e| e.to_string())?;
        self.seal_secure_items(&key).map_err(|e| e.to_string())
    }

    /// Whether a group holds entries that cannot be encrypted (images, files).
    pub fn group_has_non_text(&self, name: &str) -> Result<bool> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM history h
                 JOIN item_groups ig ON ig.item_id = h.id
                 JOIN groups g ON g.id = ig.group_id
                 WHERE g.name = ?1 AND h.content_type != 'text'
             )",
            params![name],
            |row| row.get(0),
        )
    }

    pub fn in_secure_group(&self, item_id: i64) -> Result<bool> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM item_groups ig
                 JOIN groups g ON g.id = ig.group_id
                 WHERE ig.item_id = ?1 AND g.is_secure = 1
             )",
            params![item_id],
            |row| row.get(0),
        )
    }

    /// Encrypts every clear text entry of a secure group, drops loose clear
    /// duplicates of them and purges the old text from the database files.
    pub fn seal_secure_items(&self, key: &[u8; 32]) -> Result<()> {
        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let tx = conn.transaction()?;
        let clear: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT h.id, h.raw_content FROM history h
                 WHERE h.content_type = 'text' AND h.raw_content NOT LIKE 'enc:v1:%'
                   AND EXISTS (
                       SELECT 1 FROM item_groups ig
                       JOIN groups g ON g.id = ig.group_id
                       WHERE ig.item_id = h.id AND g.is_secure = 1
                   )",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<Result<_>>()?
        };
        if clear.is_empty() {
            return Ok(());
        }
        for (id, text) in &clear {
            let sealed = crate::crypto::encrypt(key, text)
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
            tx.execute(
                "UPDATE history SET raw_content = ?1, is_sensitive = 1 WHERE id = ?2",
                params![sealed, id],
            )?;
        }
        // Compared here because SQL TRIM only strips spaces.
        let secrets: std::collections::HashSet<&str> =
            clear.iter().map(|(_, text)| text.trim()).collect();
        let loose: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, raw_content FROM history
                 WHERE content_type = 'text' AND is_permanent = 0
                   AND NOT EXISTS (
                       SELECT 1 FROM item_groups ig
                       JOIN groups g ON g.id = ig.group_id
                       WHERE ig.item_id = history.id AND g.is_system = 0
                   )",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<Result<_>>()?
        };
        for (id, text) in &loose {
            if secrets.contains(text.trim()) {
                tx.execute("DELETE FROM history WHERE id = ?1", params![id])?;
            }
        }
        tx.commit()?;
        // Rewrite the search index and empty the write-ahead log, which would
        // otherwise still hold the clear text.
        let _ = conn.execute("INSERT INTO history_fts(history_fts) VALUES('optimize')", []);
        Self::empty_write_ahead_log(&conn);
        Ok(())
    }

    /// Whether `text` is already kept in a secure group.
    pub fn is_secured_text(&self, text: &str, key: &[u8; 32]) -> Result<bool> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut stmt = conn.prepare(
            "SELECT h.raw_content FROM history h
             JOIN item_groups ig ON ig.item_id = h.id
             JOIN groups g ON g.id = ig.group_id
             WHERE g.is_secure = 1",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let stored: String = row.get(0)?;
            if crate::crypto::decrypt(key, &stored).is_ok_and(|clear| clear.trim() == text.trim()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Totals for the sidebar, over every entry (the lists are capped). Each one
    /// counts what its filter shows.
    pub fn sidebar_counts(&self) -> Result<SidebarCounts> {
        let hide_grouped = self.get_setting("hide_grouped_entries")?.as_deref() == Some("1");
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let linked = |condition: &str| {
            format!(
                "EXISTS (SELECT 1 FROM item_groups ig JOIN groups g ON g.id = ig.group_id
                         WHERE ig.item_id = history.id AND {condition})"
            )
        };
        let open = format!("NOT {}", linked("g.is_secure = 1"));
        let count = |condition: &str| -> Result<i64> {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM history WHERE {open} AND ({condition})"),
                [],
                |row| row.get(0),
            )
        };
        let ungrouped = format!("NOT {}", linked("g.is_system = 0"));
        let url = format!(
            "{} OR raw_content LIKE 'http://%' OR raw_content LIKE 'https://%'
             OR raw_content LIKE 'ftp://%'",
            linked("g.name = 'URL'")
        );
        let groups = {
            let mut stmt = conn.prepare(
                "SELECT g.name, COUNT(ig.item_id) FROM groups g
                 LEFT JOIN item_groups ig ON ig.group_id = g.id
                 WHERE g.is_system = 0 GROUP BY g.id",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.collect::<Result<_>>()?
        };
        Ok(SidebarCounts {
            all: count(if hide_grouped { &ungrouped } else { "1" })?,
            url: count(&url)?,
            text: count("content_type = 'text'")?,
            images: count("content_type = 'image'")?,
            files: count("content_type = 'files'")?,
            groups,
        })
    }

    pub fn get_categories(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut stmt =
            conn.prepare("SELECT name FROM groups WHERE is_system = 0 ORDER BY name ASC")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        let mut categories = Vec::new();
        for cat in rows {
            categories.push(cat?);
        }
        Ok(categories)
    }

    /// The groups the classifier owns; the user cannot create one of these.
    pub fn system_categories(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut stmt = conn.prepare("SELECT name FROM groups WHERE is_system = 1")?;
        let names = stmt.query_map([], |row| row.get(0))?.collect();
        names
    }

    pub fn list_snippets(&self) -> Result<Vec<Snippet>> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, body, created_at, updated_at
             FROM snippets
             ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Snippet {
                id: row.get(0)?,
                name: row.get(1)?,
                body: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn upsert_snippet(&self, name: String, body: String) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute(
            "INSERT INTO snippets (name, body, created_at, updated_at)
             VALUES (?1, ?2, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)
             ON CONFLICT(name) DO UPDATE SET
               body = excluded.body,
               updated_at = CURRENT_TIMESTAMP",
            params![name, body],
        )?;
        Ok(())
    }

    pub fn delete_snippet(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        conn.execute("DELETE FROM snippets WHERE id = ?1", params![id])?;
        Ok(())
    }

    // --- Backup & Restore ---

    pub fn get_all_data_json(&self, selected_groups: Option<Vec<String>>) -> Result<String> {
        let conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;

        // 1. Determine which items to fetch
        let sql = if let Some(ref groups) = selected_groups {
            if groups.is_empty() {
                "SELECT DISTINCT h.id, h.content_type, h.raw_content, h.category, h.is_permanent, h.created_at, h.description, COALESCE(h.is_manual, 0), COALESCE(h.is_sensitive, 0)
                  FROM history h"
            } else {
                "SELECT DISTINCT h.id, h.content_type, h.raw_content, h.category, h.is_permanent, h.created_at, h.description, COALESCE(h.is_manual, 0), COALESCE(h.is_sensitive, 0)
                  FROM history h
                  JOIN item_groups ig ON h.id = ig.item_id
                  JOIN groups g ON ig.group_id = g.id
                  WHERE g.name IN "
            }
        } else {
            "SELECT id, content_type, raw_content, category, is_permanent, created_at, description, COALESCE(is_manual, 0), COALESCE(is_sensitive, 0) FROM history"
        };

        let mut final_sql = sql.to_string();
        let mut params_vec: Vec<String> = Vec::new();

        if let Some(ref groups) = selected_groups {
            if !groups.is_empty() {
                let placeholders: Vec<String> = groups.iter().map(|_| "?".to_string()).collect();
                if final_sql.ends_with("IN ") {
                    final_sql = format!("{} ({})", final_sql, placeholders.join(","));
                    params_vec = groups.clone();
                }
            }
        }

        let mut stmt = conn.prepare(&final_sql)?;
        let params = rusqlite::params_from_iter(params_vec.iter());

        let history_iter = stmt.query_map(params, |row| {
            // Backup keeps sensitive content as-is (encrypted), so a restore on
            // the same machine (same key) round-trips it.
            Ok(ClipboardItem {
                id: row.get(0)?,
                content_type: row.get(1)?,
                raw_content: row.get(2)?,
                category: row.get(3)?,
                groups: Vec::new(),
                is_permanent: row.get(4)?,
                created_at: row.get(5)?,
                description: row.get(6)?,
                is_manual: row.get(7)?,
                is_sensitive: row.get(8)?,
            })
        })?;
        let mut history: Vec<ClipboardItem> = history_iter.collect::<Result<_, _>>()?;

        // 2. Populate groups for these items
        if !history.is_empty() {
            let item_ids: Vec<String> = history.iter().map(|i| i.id.to_string()).collect();
            let placeholders: Vec<String> = item_ids.iter().map(|_| "?".to_string()).collect();
            let sql_groups = format!(
                "SELECT ig.item_id, g.name 
                 FROM item_groups ig 
                 JOIN groups g ON ig.group_id = g.id
                 WHERE ig.item_id IN ({})",
                placeholders.join(",")
            );

            let mut stmt_g = conn.prepare(&sql_groups)?;
            let params_g = rusqlite::params_from_iter(item_ids.iter());
            let g_rows = stmt_g.query_map(params_g, |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;

            let mut groups_map: HashMap<i64, Vec<String>> = HashMap::new();
            for r in g_rows {
                let (item_id, group_name) = r?;
                groups_map.entry(item_id).or_default().push(group_name);
            }

            for item in &mut history {
                if let Some(gs) = groups_map.get(&item.id) {
                    item.groups = gs.clone();
                }
            }
        }

        // 3. Get relevant groups
        let group_sql = if let Some(ref groups) = selected_groups {
            if !groups.is_empty() {
                let placeholders: Vec<String> = groups.iter().map(|_| "?".to_string()).collect();
                format!(
                    "SELECT id, name, is_system, COALESCE(is_secure, 0) FROM groups WHERE name IN ({})",
                    placeholders.join(",")
                )
            } else {
                "SELECT id, name, is_system, COALESCE(is_secure, 0) FROM groups".to_string()
            }
        } else {
            "SELECT id, name, is_system, COALESCE(is_secure, 0) FROM groups".to_string()
        };

        let mut stmt_grp = conn.prepare(&group_sql)?;
        let grp_params_vec: Vec<String> = if let Some(ref groups) = selected_groups {
            groups.clone()
        } else {
            Vec::new()
        };
        let grp_params = rusqlite::params_from_iter(grp_params_vec.iter());

        let groups_iter = stmt_grp.query_map(grp_params, |row| {
            Ok(Group {
                id: row.get(0)?,
                name: row.get(1)?,
                is_system: row.get(2)?,
                is_secure: row.get(3)?,
            })
        })?;
        let groups: Vec<Group> = groups_iter.collect::<Result<_, _>>()?;

        let backup = BackupData {
            history,
            groups,
            exported_at: chrono::Local::now().to_rfc3339(),
        };

        serde_json::to_string_pretty(&backup)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
    }

    pub fn restore_from_json(&self, json_content: &str, mode: &str) -> Result<()> {
        let backup: BackupData = serde_json::from_str(json_content)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;

        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let tx = conn.transaction()?;

        if mode == "replace" {
            // Clear existing data
            tx.execute("DELETE FROM history", [])?;
            tx.execute("DELETE FROM groups", [])?;
        }

        // Restore groups
        {
            // use INSERT OR IGNORE to handle duplicates in merge mode
            let mut stmt =
                tx.prepare("INSERT OR IGNORE INTO groups (name, is_system) VALUES (?1, ?2)")?;

            let mut secure =
                tx.prepare("UPDATE groups SET is_secure = 1 WHERE name = ?1 AND is_system = 0")?;
            for group in backup.groups {
                stmt.execute(params![group.name, group.is_system])?;
                if group.is_secure {
                    secure.execute(params![group.name])?;
                }
            }
        }

        // Restore history
        {
            let mut insert_stmt = tx.prepare(
                "INSERT INTO history (content_type, raw_content, category, is_permanent, created_at, description, is_manual, is_sensitive)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
            )?;

            // For checking existence in Merge mode
            // Same text under another label is another entry (two accounts may
            // share a password); an unlabelled copy takes the incoming label.
            let mut check_stmt = tx.prepare(
                "SELECT id FROM history
                 WHERE raw_content = ?1 AND (?2 = '' OR IFNULL(description, '') IN (?2, ''))
                 ORDER BY IFNULL(description, '') = ?2 DESC
                 LIMIT 1",
            )?;
            let mut label_stmt = tx.prepare(
                "UPDATE history SET description = ?2
                 WHERE id = ?1 AND IFNULL(description, '') = '' AND ?2 != ''",
            )?;

            let mut group_stmt = tx.prepare(
                "INSERT OR IGNORE INTO item_groups (item_id, group_id) 
                 SELECT ?1, id FROM groups WHERE name = ?2",
            )?;

            for item in backup.history {
                let mut item_id = -1;

                if mode == "merge" {
                    // Check if exists
                    let label = item.description.as_deref().unwrap_or("");
                    let exists: Result<i64> = check_stmt
                        .query_row(params![item.raw_content, label], |row| row.get(0));
                    if let Ok(existing_id) = exists {
                        item_id = existing_id;
                        label_stmt.execute(params![existing_id, label])?;
                    }
                }

                if item_id == -1 {
                    insert_stmt.execute(params![
                        item.content_type,
                        item.raw_content,
                        item.category,
                        item.is_permanent,
                        item.created_at,
                        item.description,
                        item.is_manual,
                        item.is_sensitive
                    ])?;
                    item_id = tx.last_insert_rowid();
                }

                // Restore/Merge item groups
                for g_name in item.groups {
                    group_stmt.execute(params![item_id, g_name])?;
                }
            }
        }

        tx.commit()?;
        if mode == "replace" {
            Self::empty_write_ahead_log(&conn);
        }
        Ok(())
    }

    /// Writes the JSON backup of every entry, or of those in `groups`.
    pub fn backup_to_file(
        &self,
        path: &std::path::Path,
        groups: Option<Vec<String>>,
    ) -> std::result::Result<(), String> {
        let json = self.get_all_data_json(groups).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    /// Restores a backup file ("merge" or "replace") and encrypts what lands in a secure group.
    pub fn restore_from_file(
        &self,
        path: &std::path::Path,
        mode: &str,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<(), String> {
        let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let backup: BackupData = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        // The key comes first: without it a secure group's entries would be written in clear.
        let secure = backup.groups.iter().any(|g| g.is_secure)
            || (mode != "replace" && !self.secure_groups().map_err(|e| e.to_string())?.is_empty());
        let key = secure.then(key).transpose()?;
        self.restore_from_json(&json, mode).map_err(|e| e.to_string())?;
        match key {
            Some(key) => self.seal_secure_items(&key).map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// Adds an entry typed by hand, encrypting it at once if its group is secure;
    /// without the key nothing is written there.
    pub fn add_manual_item_and_seal(
        &self,
        content: String,
        description: Option<String>,
        group_name: Option<String>,
        key: impl FnOnce() -> std::result::Result<[u8; 32], String>,
    ) -> std::result::Result<i64, String> {
        let secure = self.secure_groups().map_err(|e| e.to_string())?;
        let into_secure = group_name.as_deref().is_some_and(|g| secure.iter().any(|s| s == g.trim()));
        let add = || self.add_manual_item(content, description, group_name).map_err(|e| e.to_string());
        if into_secure {
            let key = key()?;
            let id = add()?;
            self.seal_secure_items(&key).map_err(|e| e.to_string())?;
            Ok(id)
        } else {
            let id = add()?;
            self.seal_secure_groups(key)?;
            Ok(id)
        }
    }

    pub fn add_manual_item(
        &self,
        content: String,
        description: Option<String>,
        group_name: Option<String>,
    ) -> Result<i64> {
        let mut conn = self.conn.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let tx = conn.transaction()?;

        tx.execute(
            "INSERT INTO history (content_type, raw_content, description, is_manual, is_permanent)
             VALUES ('text', ?1, ?2, 1, 1)",
            params![content, description],
        )?;
        let item_id = tx.last_insert_rowid();

        if let Some(group) = group_name {
            let trimmed = group.trim();
            if !trimmed.is_empty() {
                let group_id = Self::ensure_group_with_type(&tx, trimmed, false)?;
                tx.execute(
                    "INSERT OR IGNORE INTO item_groups (item_id, group_id) VALUES (?1, ?2)",
                    params![item_id, group_id],
                )?;
            }
        }

        tx.commit()?;
        Ok(item_id)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn filing_into_a_secure_group_encrypts_the_entry_at_once() {
        let (dir, db) = on_disk("group-seal");
        let secret = db.insert_item("hunter2".into(), None).unwrap();
        let plain = db.insert_item("note".into(), None).unwrap();
        db.create_group("Work".into()).unwrap();
        // Without secure groups the key is never asked for.
        db.add_to_group_and_seal(plain, "Work", || panic!("no key needed")).unwrap();
        db.create_group("Vault".into()).unwrap();
        db.set_group_secure("Vault", true).unwrap();

        db.add_to_group_and_seal(secret, "Vault", || Ok([7; 32])).unwrap();

        assert!(db.in_secure_group(secret).unwrap());
        assert!(crate::crypto::is_encrypted(&db.get_item_payload(secret).unwrap().1));
        assert_eq!(db.get_item_payload(plain).unwrap().1, "note");
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn making_a_group_secure_seals_it_and_refuses_images_or_a_missing_key() {
        let (dir, db) = on_disk("group-secure");
        let secret = db.insert_item("hunter2".into(), None).unwrap();
        let image = db.insert_image("hash", b"png", b"thumb").unwrap();
        db.create_group("Vault".into()).unwrap();
        db.add_to_group(secret, "Vault".into()).unwrap();
        db.add_to_group(image, "Vault".into()).unwrap();

        let refused = db.set_group_secure_and_seal("Vault", true, || Ok([7; 32]));
        assert_eq!(refused, Err("Remove images and files from this group first".to_string()));
        db.remove_from_group(image, "Vault".into()).unwrap();
        let keyless = db.set_group_secure_and_seal("Vault", true, || Err("no key".to_string()));
        assert_eq!(keyless, Err("no key".to_string()));
        assert!(db.secure_groups().unwrap().is_empty());
        assert_eq!(db.get_item_payload(secret).unwrap().1, "hunter2");

        db.set_group_secure_and_seal("Vault", true, || Ok([7; 32])).unwrap();
        assert!(crate::crypto::is_encrypted(&db.get_item_payload(secret).unwrap().1));
        // Without secure groups the key is not asked for, and nothing is decrypted.
        db.set_group_secure_and_seal("Vault", false, || panic!("no key needed")).unwrap();
        assert!(db.secure_groups().unwrap().is_empty());
        assert!(crate::crypto::is_encrypted(&db.get_item_payload(secret).unwrap().1));
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_is_written_to_a_secure_group_without_its_key() {
        let db = memory_db();
        db.create_group("Vault".into()).unwrap();
        db.set_group_secure("Vault", true).unwrap();
        let no_key = || Err("no key".to_string());
        let added = db.add_manual_item_and_seal("secret".into(), None, Some(" Vault ".into()), no_key);
        assert_eq!(added, Err("no key".to_string()));
        assert!(db.get_history(None).unwrap().is_empty());

        let id = db.insert_item("old".into(), None).unwrap();
        db.add_to_group(id, "Vault".into()).unwrap();
        assert_eq!(db.edit_item(id, "new".into(), None, no_key), Err("no key".to_string()));
        assert_eq!(db.get_item_payload(id).unwrap().1, "old");
        db.edit_item(id, "new".into(), None, || Ok([7; 32])).unwrap();
        let stored = db.get_item_payload(id).unwrap().1;
        assert_eq!(crate::crypto::decrypt(&[7; 32], &stored), Ok("new".to_string()));
    }

    #[test]
    fn a_sensitive_or_missing_entry_is_not_edited() {
        let db = memory_db();
        let id = db.insert_item("secret".into(), None).unwrap();
        let key = || Ok([7; 32]);
        db.set_item_sensitive(id, true, key).unwrap();
        let sealed = db.get_item_payload(id).unwrap().1;
        assert_eq!(db.edit_item(id, "clear".into(), None, key), Err("Unmask this item before editing".to_string()));
        assert_eq!(db.get_item_payload(id).unwrap().1, sealed);
        assert_eq!(db.reveal_item(id, key), Ok("secret".to_string()));
        assert_eq!(db.edit_item(id, "  ".into(), None, key), Err("Content cannot be empty".to_string()));
        assert!(db.edit_item(id + 1, "x".into(), None, key).is_err());
    }

    #[test]
    fn a_refused_rename_changes_nothing() {
        let (dir, db) = on_disk("group-rename-taken");
        let id = db.insert_item("note".into(), None).unwrap();
        db.create_group("Work".into()).unwrap();
        db.create_group("Home".into()).unwrap();
        db.set_category(id, "Work".into()).unwrap();

        assert!(db.rename_group("Work".into(), "Home".into()).is_err());

        let item = db.get_items_by_ids(&[id]).unwrap().remove(0);
        assert_eq!(item.category.as_deref(), Some("Work"));
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_secure_group_refuses_images_and_files() {
        let (dir, db) = on_disk("group-refuse");
        db.insert_image("hash", b"png", b"thumb").unwrap();
        let image = db.get_history(None).unwrap()[0].id;
        db.create_group("Vault".into()).unwrap();
        db.set_group_secure("Vault", true).unwrap();

        let refused = db.add_to_group_and_seal(image, "Vault", || Ok([7; 32]));

        assert_eq!(refused, Err("Only text can go into a secure group".to_string()));
        assert!(!db.in_secure_group(image).unwrap());
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A database on disk, and whether any of its files still holds `needle`.
    fn on_disk(name: &str) -> (std::path::PathBuf, ClipboardDB) {
        let dir = std::env::temp_dir().join(format!("ortu-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = ClipboardDB::from_connection(Connection::open(dir.join("t.db")).unwrap()).unwrap();
        (dir, db)
    }

    fn holds(dir: &std::path::Path, needle: &str) -> bool {
        ["t.db", "t.db-wal"].iter().any(|name| {
            let bytes = std::fs::read(dir.join(name)).unwrap_or_default();
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        })
    }

    #[test]
    fn entries_of_the_same_second_are_listed_newest_first() {
        let (dir, db) = on_disk("order");
        let ids: Vec<i64> = (0..5).map(|n| db.insert_item(format!("order {n}"), None).unwrap()).collect();
        for id in &ids {
            db.add_to_group(*id, "Work".into()).unwrap();
        }
        db.conn.lock().unwrap().execute("UPDATE history SET created_at = '2026-01-01 00:00:00'", []).unwrap();
        let newest_first: Vec<i64> = ids.iter().rev().copied().collect();
        for search in [None, Some("order".to_owned()), Some("category:Work".to_owned())] {
            let listed: Vec<i64> = db.get_history(search.clone()).unwrap().iter().map(|i| i.id).collect();
            assert_eq!(listed, newest_first, "{search:?}");
        }
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn masking_an_entry_leaves_no_clear_text_on_disk() {
        let (dir, db) = on_disk("mask");
        let id = labelled(&db, "text", "zebrafish passphrase", "label");
        db.set_raw_and_sensitive(id, "enc:v1:sealed", true).unwrap();
        let leaked = holds(&dir, "zebrafish");
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!leaked, "clear text left on disk");
    }

    #[test]
    fn deleting_an_entry_leaves_no_clear_text_on_disk() {
        let (dir, db) = on_disk("delete");
        let id = labelled(&db, "text", "zebrafish passphrase", "label");
        labelled(&db, "text", "kept entry", "other");
        db.delete_item(id).unwrap();
        let leaked = holds(&dir, "zebrafish");
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!leaked, "clear text left on disk");
    }

    /// Runs `remove` over an entry already written to the database file.
    fn leaves_clear_text(name: &str, remove: impl FnOnce(&ClipboardDB, i64)) -> bool {
        let (dir, db) = on_disk(name);
        let id = labelled(&db, "text", "zebrafish passphrase", "label");
        ClipboardDB::empty_write_ahead_log(&db.conn.lock().unwrap());
        remove(&db, id);
        let leaked = holds(&dir, "zebrafish");
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
        leaked
    }

    #[test]
    fn editing_an_entry_leaves_no_old_text_on_disk() {
        assert!(!leaves_clear_text("edit", |db, id| {
            db.update_item(id, "replacement".to_string(), None).unwrap();
        }));
    }

    #[test]
    fn retention_leaves_no_clear_text_on_disk() {
        assert!(!leaves_clear_text("retention", |db, _| {
            labelled(db, "text", "newer entry", "other");
            db.set_setting("retention_max_items", "1").unwrap();
            db.prune_expired().unwrap();
        }));
    }

    #[test]
    fn the_reboot_wipe_leaves_no_clear_text_on_disk() {
        assert!(!leaves_clear_text("reboot", |db, _| {
            db.set_setting("retention_days", "reboot").unwrap();
            assert!(db.clear_ephemeral_on_boot_change("next-boot").unwrap());
        }));
    }

    #[test]
    fn restoring_over_the_history_leaves_no_clear_text_on_disk() {
        assert!(!leaves_clear_text("restore", |db, _| {
            db.restore_from_json(r#"{"version":1,"exported_at":"","history":[],"groups":[]}"#, "replace").unwrap();
        }));
    }

    #[test]
    fn opening_an_older_database_scrubs_what_was_left_behind() {
        let (dir, db) = on_disk("scrub");
        let id = labelled(&db, "text", "zebrafish passphrase", "label");
        {
            // What an earlier version did: no secure delete in the index.
            let conn = db.conn.lock().unwrap();
            conn.execute_batch(
                "INSERT INTO history_fts(history_fts, rank) VALUES('secure-delete', 0);
                 DELETE FROM app_meta WHERE key = 'fts_scrubbed';",
            )
            .unwrap();
            conn.execute("UPDATE history SET raw_content = 'enc:v1:sealed' WHERE id = ?1", params![id])
                .unwrap();
        }
        drop(db);
        assert!(holds(&dir, "zebrafish"), "the leftover was not reproduced");
        let db = ClipboardDB::from_connection(Connection::open(dir.join("t.db")).unwrap()).unwrap();
        let leaked = holds(&dir, "zebrafish");
        let found = db.get_history(Some("label".to_string())).unwrap().len();
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!leaked, "clear text left on disk");
        assert_eq!(found, 1, "the entry is still searchable");
    }

    use super::*;

    fn memory_db() -> ClipboardDB {
        ClipboardDB::from_connection(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn labelled(db: &ClipboardDB, content_type: &str, content: &str, label: &str) -> i64 {
        let id = db
            .insert_auto_grouped_content(content_type, content.to_string(), vec![], false)
            .unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute("UPDATE history SET description = ?1 WHERE id = ?2", params![label, id])
            .unwrap();
        id
    }

    fn listed(db: &ClipboardDB, search: Option<&str>) -> Vec<i64> {
        let items = db.get_history(search.map(str::to_string)).unwrap();
        let mut ids: Vec<i64> = items.into_iter().map(|item| item.id).collect();
        ids.sort();
        ids
    }

    /// A loose entry, one in a user group, and one only auto-classified.
    fn with_a_group(db: &ClipboardDB) -> (i64, i64, i64) {
        let add = |content: &str, groups: Vec<(String, f32)>| {
            db.insert_auto_grouped_content("text", content.to_string(), groups, false)
                .unwrap()
        };
        let loose = add("deploy loose", vec![]);
        let grouped = add("deploy grouped", vec![]);
        db.add_to_group(grouped, "Work".to_string()).unwrap();
        let classified = add("deploy classified", vec![("Docker".to_string(), 1.0)]);
        (loose, grouped, classified)
    }

    #[test]
    fn grouped_entries_stay_in_history_by_default() {
        let db = memory_db();
        let (loose, grouped, classified) = with_a_group(&db);
        assert_eq!(listed(&db, None), [loose, grouped, classified]);
        assert_eq!(listed(&db, Some("deploy")), [loose, grouped, classified]);
    }

    #[test]
    fn hiding_grouped_entries_leaves_groups_and_type_filters_alone() {
        let db = memory_db();
        let (loose, grouped, classified) = with_a_group(&db);
        db.set_setting("hide_grouped_entries", "1").unwrap();

        assert_eq!(listed(&db, None), [loose, classified]);
        assert_eq!(listed(&db, Some("deploy")), [loose, classified]);
        assert_eq!(listed(&db, Some("Work")), Vec::<i64>::new());
        assert_eq!(listed(&db, Some("category:Work")), [grouped]);
        assert_eq!(listed(&db, Some("category:Work deploy")), [grouped]);
        assert_eq!(listed(&db, Some("category:Text")), [loose, grouped, classified]);
        // The sidebar still needs everything to count each group.
        assert_eq!(db.query_history(None, false, false).unwrap().len(), 3);
    }

    #[test]
    fn a_type_filter_only_searches_that_type() {
        let db = memory_db();
        let text = labelled(&db, "text", "deploy notes", "");
        let files = labelled(&db, "files", "/tmp/deploy.log", "");
        assert_eq!(listed(&db, Some("category:Text deploy")), [text]);
        assert_eq!(listed(&db, Some("category:Files deploy")), [files]);
    }

    #[test]
    fn groups_with_spaces_in_their_name_can_be_opened_and_searched() {
        let db = memory_db();
        let (_, grouped, _) = with_a_group(&db);
        db.add_to_group(grouped, "Work Servers".to_string()).unwrap();
        assert_eq!(listed(&db, Some("category:Work Servers")), [grouped]);
        assert_eq!(listed(&db, Some("category:Work Servers deploy")), [grouped]);
        assert_eq!(listed(&db, Some("category:Work Servers nothing")), Vec::<i64>::new());
        // A shorter group name that is a prefix of it still works on its own.
        assert_eq!(listed(&db, Some("category:Work deploy")), [grouped]);
    }

    #[test]
    fn a_term_between_slashes_is_a_case_insensitive_regex() {
        let db = memory_db();
        let first = add_text(&db, "Deploy v12");
        let labelled_one = labelled(&db, "text", "other", "release v7");
        add_text(&db, "deploy vNext");
        assert_eq!(listed(&db, Some(r"/v\d+/")), [first, labelled_one]);
        assert_eq!(listed(&db, Some("/^deploy V1/")), [first]);
    }

    #[test]
    fn a_regex_search_matches_category_and_group_names_like_the_normal_search() {
        let db = memory_db();
        let (_, grouped, classified) = with_a_group(&db);
        assert_eq!(listed(&db, Some("/^wor.$/")), [grouped]);
        assert_eq!(listed(&db, Some("/^dock/")), [classified]);
    }

    #[test]
    fn a_regex_search_keeps_the_order_and_limits_only_the_matches() {
        let db = memory_db();
        let pinned = add_text(&db, "match pinned");
        db.toggle_permanent(pinned).unwrap();
        let old = add_text(&db, "match old");
        let newer: Vec<i64> = (0..99).map(|n| add_text(&db, &format!("match {n}"))).collect();
        for n in 0..20 {
            add_text(&db, &format!("unrelated {n}"));
        }
        let ids: Vec<i64> = db
            .get_history(Some("/^match/".into()))
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect();
        let expected: Vec<i64> = std::iter::once(pinned).chain(newer.into_iter().rev()).collect();
        assert_eq!(ids, expected);
        assert!(!ids.contains(&old));
    }

    #[test]
    fn a_regex_search_combines_with_group_and_type_filters() {
        let db = memory_db();
        let (loose, grouped, classified) = with_a_group(&db);
        let files = labelled(&db, "files", "/tmp/deploy.log", "");
        let url = add_text(&db, "https://example.com/deploy");
        assert_eq!(listed(&db, Some("category:Work /dep.oy/")), [grouped]);
        assert_eq!(listed(&db, Some("category:Work /loose/")), Vec::<i64>::new());
        assert_eq!(listed(&db, Some("category:Text /deploy (loose|classified)/")), [loose, classified]);
        // Each path of a file entry is matched on its own.
        assert_eq!(listed(&db, Some("category:Files /^/tmp/.*\\.log$/")), [files]);
        assert_eq!(listed(&db, Some("category:URL /deploy$/")), [url]);
        assert_eq!(listed(&db, Some("category:Images /deploy/")), Vec::<i64>::new());
    }

    #[test]
    fn a_regex_search_respects_hidden_grouped_entries() {
        let db = memory_db();
        let (loose, grouped, classified) = with_a_group(&db);
        db.set_setting("hide_grouped_entries", "1").unwrap();
        assert_eq!(listed(&db, Some("/deploy/")), [loose, classified]);
        assert_eq!(listed(&db, Some("category:Work /deploy/")), [grouped]);
    }

    #[test]
    fn a_regex_search_never_reads_secret_content_but_reads_its_label() {
        let db = memory_db();
        let secret = secured(&db, "hunter2-password", "server login");
        let masked = labelled(&db, "text", "enc:v1:abcdef", "masked token");
        db.set_raw_and_sensitive(masked, "enc:v1:abcdef", true).unwrap();
        let flagged = labelled(&db, "text", "plain-but-sensitive", "");
        db.set_raw_and_sensitive(flagged, "plain-but-sensitive", true).unwrap();

        for search in ["/hunter2/", "/enc:v1/", "/abcdef/", "/plain-but/"] {
            assert_eq!(listed(&db, Some(search)), Vec::<i64>::new(), "{search}");
            let in_group = format!("category:Safe {search}");
            assert_eq!(listed(&db, Some(&in_group)), Vec::<i64>::new(), "{in_group}");
            let in_type = format!("category:Text {search}");
            assert_eq!(listed(&db, Some(&in_type)), Vec::<i64>::new(), "{in_type}");
        }
        assert_eq!(listed(&db, Some("/token/")), [masked]);
        // A secure group's labels only show inside it.
        assert_eq!(listed(&db, Some("/login/")), Vec::<i64>::new());
        assert_eq!(listed(&db, Some("category:Safe /log.n/")), [secret]);
    }

    #[test]
    fn a_regex_search_does_not_read_image_hashes() {
        let db = memory_db();
        db.insert_image("abc123", b"full", b"thumb").unwrap();
        assert_eq!(listed(&db, Some("/abc/")), Vec::<i64>::new());
    }

    #[test]
    fn a_regex_search_only_reads_the_start_of_a_huge_entry() {
        let db = memory_db();
        let filler = "é".repeat(REGEX_SCAN_BYTES);
        let early = add_text(&db, &format!("needle {filler}"));
        add_text(&db, &format!("x{filler} needle"));
        assert_eq!(listed(&db, Some("/needle/")), [early]);
    }

    #[test]
    fn an_invalid_pattern_finds_nothing_without_failing() {
        let db = memory_db();
        with_a_group(&db);
        for search in ["/(/", "/[a-/", "category:Work /*/", "category:Text /(/", "/a{1000}{1000}/"] {
            assert_eq!(listed(&db, Some(search)), Vec::<i64>::new(), "{search}");
        }
        assert!(is_invalid_regex("/(/"));
        assert!(!is_invalid_regex("/(a)/"));
        assert!(!is_invalid_regex("/(unfinished"));
    }

    #[test]
    fn a_search_not_closed_by_a_slash_stays_plain_text() {
        let db = memory_db();
        let path = add_text(&db, "/home/rafa/file.txt");
        let comment = add_text(&db, "// note");
        assert_eq!(listed(&db, Some("/home/rafa/file")), [path]);
        assert_eq!(listed(&db, Some("category:Text /home/rafa/f")), [path]);
        // Not a regex that matches everything.
        assert_eq!(listed(&db, Some("category:Text //")), [comment]);
        assert!(listed(&db, Some("/")).contains(&path));
    }

    const KEY: [u8; 32] = [7; 32];

    fn add_text(db: &ClipboardDB, content: &str) -> i64 {
        db.insert_auto_grouped_content("text", content.to_string(), vec![], false)
            .unwrap()
    }

    fn stored(db: &ClipboardDB, id: i64) -> String {
        db.get_item_payload(id).unwrap().1
    }

    fn secured(db: &ClipboardDB, content: &str, label: &str) -> i64 {
        let id = labelled(db, "text", content, label);
        db.add_to_group(id, "Safe".to_string()).unwrap();
        db.set_group_secure("Safe", true).unwrap();
        db.seal_secure_items(&KEY).unwrap();
        id
    }

    #[test]
    fn entries_of_a_secure_group_are_encrypted_and_only_listed_inside_it() {
        let db = memory_db();
        let loose = add_text(&db, "deploy loose");
        let secret = secured(&db, "hunter2-password", "deploy server");

        assert!(crate::crypto::is_encrypted(&stored(&db, secret)));
        assert_eq!(crate::crypto::decrypt(&KEY, &stored(&db, secret)).unwrap(), "hunter2-password");
        assert_eq!(listed(&db, None), [loose]);
        assert_eq!(listed(&db, Some("deploy")), [loose]);
        assert_eq!(listed(&db, Some("--")), Vec::<i64>::new());
        assert_eq!(listed(&db, Some("category:Text")), [loose]);
        assert_eq!(listed(&db, Some("category:Safe")), [secret]);
        assert_eq!(listed(&db, Some("category:Safe server")), [secret]);
        // The ciphertext is not searchable.
        assert_eq!(listed(&db, Some("category:Safe enc")), Vec::<i64>::new());
        assert_eq!(db.secure_groups().unwrap(), ["Safe"]);
    }

    #[test]
    fn a_secured_entry_without_description_is_listed_in_its_group() {
        let db = memory_db();
        let secret = add_text(&db, "hunter2-password");
        db.add_to_group(secret, "Safe".to_string()).unwrap();
        db.set_group_secure("Safe", true).unwrap();
        db.seal_secure_items(&KEY).unwrap();

        assert_eq!(listed(&db, Some("category:Safe")), [secret]);
        assert_eq!(listed(&db, Some("category:Safe hunter2")), Vec::<i64>::new());
    }

    #[test]
    fn the_preview_gets_the_full_image_not_the_thumbnail() {
        let db = memory_db();
        let image = db.insert_image("hash", b"full", b"thumb").unwrap();
        let text = add_text(&db, "not an image");

        assert_eq!(db.get_item_image(image).unwrap(), b"full");
        assert!(db.get_item_image(text).is_err());
    }

    #[test]
    fn copying_a_secured_text_again_is_recognised() {
        let db = memory_db();
        secured(&db, "  hunter2-password\n", "");
        assert!(db.is_secured_text("hunter2-password", &KEY).unwrap());
        assert!(!db.is_secured_text("something else", &KEY).unwrap());
    }

    #[test]
    fn securing_removes_loose_clear_duplicates() {
        let db = memory_db();
        let duplicate = add_text(&db, "hunter2-password");
        // Same text saved a second time, as an import would do.
        db.conn.lock().unwrap().execute(
            "INSERT INTO history (content_type, raw_content) VALUES ('text', 'hunter2-password')", [],
        ).unwrap();
        let copy: i64 = db.conn.lock().unwrap().last_insert_rowid();
        db.add_to_group(copy, "Safe".to_string()).unwrap();
        db.set_group_secure("Safe", true).unwrap();
        db.seal_secure_items(&KEY).unwrap();
        assert!(db.get_item_payload(duplicate).is_err());
        assert!(crate::crypto::is_encrypted(&stored(&db, copy)));
    }

    #[test]
    fn securing_removes_loose_duplicates_that_differ_only_in_surrounding_whitespace() {
        let db = memory_db();
        let duplicate = add_text(&db, "hunter2-password");
        secured(&db, "hunter2-password\r\n", "");
        assert!(db.get_item_payload(duplicate).is_err());
    }

    #[test]
    fn merging_keeps_entries_that_share_a_text_but_not_a_label() {
        let db = memory_db();
        let unlabelled = add_text(&db, "shared-password");
        let item = |label: &str| format!(
            r#"{{"id": 0, "content_type": "text", "raw_content": "shared-password", "category": null, "groups": ["Pass"], "is_permanent": false, "created_at": "2026-12-06 21:43:53", "description": "{label}", "is_manual": false, "is_sensitive": false}}"#
        );
        db.restore_from_json(
            &format!(
                r#"{{"history": [{}, {}, {}], "groups": [{{"id": 0, "name": "Pass", "is_system": false}}], "exported_at": "2026-12-06 21:43:55"}}"#,
                item("mail"), item("bank"), item("bank")
            ),
            "merge",
        )
        .unwrap();
        let mut labels: Vec<_> = db
            .query_history(Some("category:Pass".into()), false, true)
            .unwrap()
            .into_iter()
            .map(|i| (i.description.unwrap_or_default(), i.id == unlabelled))
            .collect();
        labels.sort();
        // The unlabelled copy takes the first label instead of being doubled.
        assert_eq!(labels, [("bank".to_string(), false), ("mail".to_string(), true)]);
    }

    #[test]
    fn counts_cover_every_entry_and_match_what_the_filters_list() {
        let db = memory_db();
        secured(&db, "hunter2-password", "");
        // Imported rows have no category, and there are more than one list page.
        {
            let conn = db.conn.lock().unwrap();
            for i in 0..150 {
                let text = if i < 20 { format!("https://example.com/{i}") } else { format!("note {i}") };
                conn.execute("INSERT INTO history (content_type, raw_content) VALUES ('text', ?1)", [text]).unwrap();
            }
        }
        let grouped = add_text(&db, "kept");
        db.add_to_group(grouped, "Work".to_string()).unwrap();

        let counts = db.sidebar_counts().unwrap();
        assert_eq!((counts.all, counts.text, counts.url), (151, 151, 20));
        assert_eq!((counts.images, counts.files), (0, 0));
        assert_eq!(counts.groups["Work"], 1);
        assert_eq!(counts.groups["Safe"], 1);

        db.set_setting("hide_grouped_entries", "1").unwrap();
        let counts = db.sidebar_counts().unwrap();
        assert_eq!((counts.all, counts.text), (150, 151));
    }

    #[test]
    fn securing_leaves_no_clear_text_in_the_database_files() {
        let dir = std::env::temp_dir().join(format!("ortu-seal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("seal.db");
        let db = ClipboardDB::from_connection(Connection::open(&path).unwrap()).unwrap();
        secured(&db, "zebrafish-quartz-passphrase", "label");
        let leaked = ["seal.db", "seal.db-wal"].iter().any(|name| {
            let bytes = std::fs::read(dir.join(name)).unwrap_or_default();
            let found = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
            found(b"zebrafish") || found(b"quartz") || found(b"passphrase")
        });
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!leaked, "clear text left on disk");
    }

    #[test]
    fn a_restore_that_cannot_encrypt_changes_nothing() {
        let (dir, db) = on_disk("restore-keyless");
        db.insert_item("mine".into(), None).unwrap();
        let file = dir.join("backup.json");
        std::fs::write(&file, r#"{"history": [{"id": 0, "content_type": "text", "raw_content": "imported-secret", "category": null, "groups": ["Pass"], "is_permanent": false, "created_at": "2026-12-06 21:43:53", "description": null, "is_manual": false, "is_sensitive": false}], "groups": [{"id": 0, "name": "Pass", "is_system": false, "is_secure": true}], "exported_at": "x"}"#).unwrap();
        let no_key = || Err("no key".to_string());
        for mode in ["merge", "replace"] {
            assert_eq!(db.restore_from_file(&file, mode, no_key), Err("no key".to_string()));
            assert_eq!(contents(&db), ["mine"]);
            assert!(db.get_categories().unwrap().is_empty());
        }
        // A secure group already here needs the key too, but not once a replace drops it.
        db.create_group("Vault".into()).unwrap();
        db.set_group_secure("Vault", true).unwrap();
        let plain = dir.join("plain.json");
        std::fs::write(&plain, r#"{"history": [], "groups": [], "exported_at": "x"}"#).unwrap();
        assert_eq!(db.restore_from_file(&plain, "merge", no_key), Err("no key".to_string()));
        db.restore_from_file(&plain, "replace", || panic!("no key needed")).unwrap();
        assert!(contents(&db).is_empty());

        db.restore_from_file(&file, "merge", || Ok([7; 32])).unwrap();
        let inside = listed(&db, Some("category:Pass"));
        assert!(crate::crypto::is_encrypted(&stored(&db, inside[0])));
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_backup_file_holds_the_same_json_and_never_a_sealed_text_in_clear() {
        let (dir, db) = on_disk("backup-file");
        let id = db.insert_item("hunter2".into(), None).unwrap();
        db.set_item_sensitive(id, true, || Ok([7; 32])).unwrap();
        let file = dir.join("backup.json");
        db.backup_to_file(&file, Some(vec![])).unwrap();
        let written = std::fs::read_to_string(&file).unwrap();
        let expected = db.get_all_data_json(Some(vec![])).unwrap();
        let undated = |json: &str| json.split("\"exported_at\"").next().unwrap().to_owned();
        assert_eq!(undated(&written), undated(&expected));
        assert!(!written.contains("hunter2"));
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_secure_flag_on_a_system_group_of_a_backup_still_seals_the_local_group() {
        let (dir, db) = on_disk("restore-system-flag");
        let id = db.insert_item("mine".into(), None).unwrap();
        db.create_group("Pass".into()).unwrap();
        db.add_to_group(id, "Pass".into()).unwrap();
        let file = dir.join("backup.json");
        std::fs::write(&file, r#"{"history": [], "groups": [{"id": 0, "name": "Pass", "is_system": true, "is_secure": true}], "exported_at": "x"}"#).unwrap();

        db.restore_from_file(&file, "merge", || Ok([7; 32])).unwrap();

        assert!(crate::crypto::is_encrypted(&stored(&db, id)));
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_restored_backup_keeps_its_secure_groups() {
        let db = memory_db();
        db.restore_from_json(
            r#"{"history": [{"id": 0, "content_type": "text", "raw_content": "imported-secret", "category": null, "groups": ["Pass"], "is_permanent": false, "created_at": "2026-12-06 21:43:53", "description": "mail", "is_manual": false, "is_sensitive": false}], "groups": [{"id": 0, "name": "Pass", "is_system": false, "is_secure": true}], "exported_at": "2026-12-06 21:43:55"}"#,
            "merge",
        )
        .unwrap();
        db.seal_secure_items(&KEY).unwrap();
        assert_eq!(db.secure_groups().unwrap(), ["Pass"]);
        assert_eq!(listed(&db, None), Vec::<i64>::new());
        let inside = listed(&db, Some("category:Pass"));
        assert!(crate::crypto::is_encrypted(&stored(&db, inside[0])));
        assert!(db.get_all_data_json(None).unwrap().contains("\"is_secure\": true"));
    }

    #[test]
    fn hidden_entries_do_not_use_up_the_list_limit() {
        let db = memory_db();
        let add = |content: String| {
            db.insert_auto_grouped_content("text", content, vec![], false)
                .unwrap()
        };
        let loose = add("old loose entry".to_string());
        for n in 0..101 {
            let id = add(format!("grouped {n}"));
            db.add_to_group(id, "Work".to_string()).unwrap();
        }
        db.set_setting("hide_grouped_entries", "1").unwrap();
        assert_eq!(listed(&db, None), [loose]);
    }

    #[test]
    fn hiding_also_applies_when_the_search_has_no_words() {
        let db = memory_db();
        let add = |content: &str| {
            db.insert_auto_grouped_content("text", content.to_string(), vec![], false)
                .unwrap()
        };
        let loose = add("a -- b");
        let grouped = add("c -- d");
        db.add_to_group(grouped, "Work".to_string()).unwrap();
        db.set_setting("hide_grouped_entries", "1").unwrap();
        assert_eq!(listed(&db, Some("--")), [loose]);
    }

    fn found(db: &ClipboardDB, search: &str) -> Vec<i64> {
        let items = db.get_history(Some(search.to_string())).unwrap();
        items.into_iter().map(|item| item.id).collect()
    }

    fn contents(db: &ClipboardDB) -> Vec<String> {
        let mut all: Vec<String> = db
            .get_history(None)
            .unwrap()
            .into_iter()
            .map(|item| item.raw_content)
            .collect();
        all.sort();
        all
    }

    #[test]
    fn search_matches_the_description() {
        let db = memory_db();
        let id = labelled(&db, "text", "hunter2", "office router");
        assert_eq!(found(&db, "router"), vec![id]);
    }

    #[test]
    fn type_filters_search_the_description() {
        let db = memory_db();
        let text = labelled(&db, "text", "abc", "wanted note");
        let image = labelled(&db, "image", "0f0f", "wanted shot");
        let files = labelled(&db, "files", "[\"/tmp/a\"]", "wanted file");
        assert_eq!(found(&db, "group:images wanted"), vec![image]);
        assert_eq!(found(&db, "group:files wanted"), vec![files]);
        assert_eq!(found(&db, "group:text wanted"), vec![text]);

        let url = labelled(&db, "text", "https://example.com", "dashboard");
        assert_eq!(found(&db, "group:url dashboard"), vec![url]);
        assert_eq!(found(&db, "group:url example"), vec![url]);
        assert!(found(&db, "group:url wanted").is_empty());
    }

    #[test]
    fn history_survives_a_reboot_by_default() {
        let db = memory_db();
        db.insert_item("kept".to_string(), None).unwrap();
        db.clear_ephemeral_on_boot_change("boot-1").unwrap();
        db.clear_ephemeral_on_boot_change("boot-2").unwrap();
        assert_eq!(contents(&db), ["kept"]);
    }

    #[test]
    fn max_items_drops_the_oldest_as_soon_as_a_new_one_arrives() {
        let db = memory_db();
        db.set_setting("retention_max_items", "2").unwrap();
        db.add_manual_item("pinned".to_string(), None, None).unwrap();
        for content in ["first", "second", "third"] {
            db.insert_item(content.to_string(), None).unwrap();
        }
        assert_eq!(contents(&db), ["pinned", "second", "third"]);
    }

    #[test]
    fn an_image_and_its_bytes_are_stored_together_and_rotate_together() {
        let db = memory_db();
        db.set_setting("retention_max_items", "1").unwrap();

        db.insert_image("hash-1", b"png", b"thumb").unwrap();
        assert_eq!(db.get_blob("hash-1").unwrap(), b"png");
        assert_eq!(contents(&db), ["hash-1"]);

        db.insert_item("newer".to_string(), None).unwrap();
        assert!(db.get_blob("hash-1").is_err());
        assert_eq!(contents(&db), ["newer"]);
    }

    /// The shape written by scripts/copyq-to-ortu.js.
    #[test]
    fn imports_a_copyq_export_with_its_label_and_group() {
        let db = memory_db();
        db.restore_from_json(
            r#"{"history": [{"id": 0, "content_type": "text", "raw_content": "ssh deploy@example", "category": null, "groups": ["Work"], "is_permanent": false, "created_at": "2026-12-06 21:43:53", "description": "deploy server infra", "is_manual": false, "is_sensitive": false}], "groups": [{"id": 0, "name": "Work", "is_system": false}], "exported_at": "2026-12-06 21:43:55"}"#,
            "merge",
        )
        .unwrap();

        let items = db.get_history(Some("deploy server".to_string())).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].raw_content, "ssh deploy@example");
        assert_eq!(items[0].groups, ["Work"]);

        // Grouped entries are not rotated out by the max-items limit.
        db.set_setting("retention_max_items", "1").unwrap();
        db.insert_item("a".to_string(), None).unwrap();
        db.insert_item("b".to_string(), None).unwrap();
        assert_eq!(contents(&db), ["b", "ssh deploy@example"]);
    }
}
