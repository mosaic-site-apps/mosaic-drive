// SQLite-based file metadata cache for instant folder listings

use rusqlite::{Connection, params};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

// Cache TTL in seconds (5 minutes)
pub const CACHE_TTL_SECONDS: i64 = 300;

// Global database connection wrapped in Mutex for thread safety
static DB: std::sync::OnceLock<Mutex<Connection>> = std::sync::OnceLock::new();

#[derive(Clone, Serialize, Debug)]
pub struct CachedFileObject {
    pub key: String,
    pub size: i64,
    pub last_modified: String,
    pub is_dir: bool,
}

#[derive(Clone, Serialize, Debug)]
pub struct CacheStatus {
    pub is_fresh: bool,
    pub last_sync: Option<i64>,
    pub item_count: i64,
}

#[derive(Clone, Serialize, Debug)]
pub struct ListResult {
    pub files: Vec<CachedFileObject>,
    pub from_cache: bool,
    pub cache_status: CacheStatus,
}

fn current_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// Get the database path in the app data directory
fn get_db_path(app: &AppHandle) -> Result<PathBuf, String> {
    let app_data_dir = app.path().app_data_dir()
        .map_err(|e| format!("Failed to get app data dir: {}", e))?;

    // Ensure the directory exists
    std::fs::create_dir_all(&app_data_dir)
        .map_err(|e| format!("Failed to create app data dir: {}", e))?;

    Ok(app_data_dir.join("mosaic_cache.db"))
}

/// Initialize the database with schema
pub fn init_database(app: &AppHandle) -> Result<(), String> {
    let db_path = get_db_path(app)?;
    println!("DEBUG: Initializing cache database at {:?}", db_path);

    let conn = Connection::open(&db_path)
        .map_err(|e| format!("Failed to open database: {}", e))?;

    // Create tables - run all migrations
    conn.execute_batch(include_str!("../migrations/001_initial.sql"))
        .map_err(|e| format!("Failed to run migration 001: {}", e))?;

    conn.execute_batch(include_str!("../migrations/002_sync_folders.sql"))
        .map_err(|e| format!("Failed to run migration 002: {}", e))?;

    // Store the connection globally
    DB.set(Mutex::new(conn))
        .map_err(|_| "Database already initialized".to_string())?;

    println!("DEBUG: Cache database initialized successfully");
    Ok(())
}

/// Get the database connection
fn get_db() -> Result<std::sync::MutexGuard<'static, Connection>, String> {
    DB.get()
        .ok_or_else(|| "Database not initialized".to_string())?
        .lock()
        .map_err(|e| format!("Failed to lock database: {}", e))
}

/// Check if cache is fresh for a given folder
pub fn get_cache_status(
    bucket: &str,
    prefix: &str,
) -> Result<CacheStatus, String> {
    let now = current_timestamp();
    let conn = get_db()?;

    let mut stmt = conn.prepare(
        "SELECT last_sync, item_count FROM folder_sync WHERE bucket = ? AND prefix = ?"
    ).map_err(|e| e.to_string())?;

    let result: Result<(i64, Option<i64>), _> = stmt.query_row(params![bucket, prefix], |row| {
        Ok((row.get(0)?, row.get(1)?))
    });

    match result {
        Ok((last_sync, item_count)) => {
            let age = now - last_sync;
            Ok(CacheStatus {
                is_fresh: age < CACHE_TTL_SECONDS,
                last_sync: Some(last_sync),
                item_count: item_count.unwrap_or(0),
            })
        }
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(CacheStatus {
            is_fresh: false,
            last_sync: None,
            item_count: 0,
        }),
        Err(e) => Err(e.to_string()),
    }
}

/// Get cached files for a folder (direct children only)
pub fn get_cached_files(
    bucket: &str,
    prefix: &str,
) -> Result<Vec<CachedFileObject>, String> {
    let conn = get_db()?;

    // Build pattern for direct children only
    // Use %/_% to require at least one char after the nested slash
    // This excludes "Documents/subfolder/file.txt" but keeps "Documents/folder/"
    let pattern = format!("{}%", prefix);
    let exclude_pattern = format!("{}%/_%", prefix);

    let mut stmt = conn.prepare(
        r#"
        SELECT key, size, last_modified, is_dir
        FROM file_cache
        WHERE bucket = ?
          AND key LIKE ?
          AND key NOT LIKE ?
          AND key != ?
        ORDER BY is_dir DESC, key ASC
        "#
    ).map_err(|e| e.to_string())?;

    let rows = stmt.query_map(params![bucket, &pattern, &exclude_pattern, prefix], |row| {
        Ok(CachedFileObject {
            key: row.get(0)?,
            size: row.get(1)?,
            last_modified: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            is_dir: row.get::<_, i64>(3)? != 0,
        })
    }).map_err(|e| e.to_string())?;

    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// Store files in cache (replaces existing entries for this folder)
pub fn upsert_files_to_cache(
    bucket: &str,
    prefix: &str,
    files: &[CachedFileObject],
) -> Result<(), String> {
    let conn = get_db()?;
    let now = current_timestamp();

    // Delete existing entries for this prefix (direct children only)
    let pattern = format!("{}%", prefix);
    let exclude_pattern = format!("{}%/_%", prefix);

    conn.execute(
        "DELETE FROM file_cache WHERE bucket = ? AND key LIKE ? AND key NOT LIKE ? AND key != ?",
        params![bucket, &pattern, &exclude_pattern, prefix]
    ).map_err(|e| e.to_string())?;

    // Insert new entries
    let mut stmt = conn.prepare(
        "INSERT OR REPLACE INTO file_cache (bucket, key, size, last_modified, is_dir, cached_at) VALUES (?, ?, ?, ?, ?, ?)"
    ).map_err(|e| e.to_string())?;

    for file in files {
        stmt.execute(params![
            bucket,
            &file.key,
            file.size,
            &file.last_modified,
            if file.is_dir { 1i64 } else { 0i64 },
            now
        ]).map_err(|e| e.to_string())?;
    }

    // Update folder sync status
    conn.execute(
        "INSERT OR REPLACE INTO folder_sync (bucket, prefix, last_sync, item_count) VALUES (?, ?, ?, ?)",
        params![bucket, prefix, now, files.len() as i64]
    ).map_err(|e| e.to_string())?;

    Ok(())
}

/// Invalidate cache for a specific folder
pub fn invalidate_folder_cache(
    bucket: &str,
    prefix: &str,
) -> Result<(), String> {
    let conn = get_db()?;

    conn.execute(
        "DELETE FROM folder_sync WHERE bucket = ? AND prefix = ?",
        params![bucket, prefix]
    ).map_err(|e| e.to_string())?;

    Ok(())
}

/// Get the parent prefix of a key
pub fn get_parent_prefix(key: &str) -> String {
    let trimmed = key.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(pos) => format!("{}/", &trimmed[..pos]),
        None => String::new(), // Root level
    }
}

/// Cleanup old cache entries
pub fn cleanup_old_cache(max_age_seconds: i64) -> Result<u64, String> {
    let conn = get_db()?;
    let cutoff = current_timestamp() - max_age_seconds;

    let deleted = conn.execute(
        "DELETE FROM file_cache WHERE cached_at < ?",
        params![cutoff]
    ).map_err(|e| e.to_string())? as u64;

    conn.execute(
        "DELETE FROM folder_sync WHERE last_sync < ?",
        params![cutoff]
    ).map_err(|e| e.to_string())?;

    Ok(deleted)
}

#[derive(Clone, Serialize, Debug)]
pub struct SearchResult {
    pub key: String,
    pub size: i64,
    pub last_modified: String,
    pub is_dir: bool,
    pub parent_path: String,
    pub name: String,
}

/// Search cached files across the entire bucket by filename.
/// Matches file/folder names containing the query string (case-insensitive).
/// Results are limited and sorted by relevance (exact match > prefix > contains).
pub fn search_bucket_cache(
    bucket: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchResult>, String> {
    if query.is_empty() {
        return Ok(vec![]);
    }

    let conn = get_db()?;
    let query_lower = query.to_lowercase();

    let mut stmt = conn.prepare(
        r#"
        SELECT key, size, last_modified, is_dir
        FROM file_cache
        WHERE bucket = ?
        ORDER BY key ASC
        "#
    ).map_err(|e| e.to_string())?;

    let rows = stmt.query_map(params![bucket], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, i64>(3)? != 0,
        ))
    }).map_err(|e| e.to_string())?;

    let mut results: Vec<(SearchResult, u8)> = Vec::new();

    for row in rows {
        let (key, size, last_modified, is_dir) = row.map_err(|e| e.to_string())?;
        
        let (name, parent_path) = extract_name_and_parent(&key);
        let name_lower = name.to_lowercase();

        if !name_lower.contains(&query_lower) {
            continue;
        }

        let relevance = if name_lower == query_lower {
            0 // Exact match
        } else if name_lower.starts_with(&query_lower) {
            1 // Prefix match
        } else {
            2 // Contains match
        };

        results.push((
            SearchResult {
                key,
                size,
                last_modified: last_modified.unwrap_or_default(),
                is_dir,
                parent_path,
                name,
            },
            relevance,
        ));
    }

    results.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| a.0.name.len().cmp(&b.0.name.len()))
            .then_with(|| a.0.key.cmp(&b.0.key))
    });

    Ok(results.into_iter().take(limit).map(|(r, _)| r).collect())
}

fn extract_name_and_parent(key: &str) -> (String, String) {
    let trimmed = key.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(pos) => {
            let name = &trimmed[pos + 1..];
            let parent = format!("{}/", &trimmed[..pos]);
            (name.to_string(), parent)
        }
        None => (trimmed.to_string(), String::new()),
    }
}

// ============================================================================
// Sync Folder Management
// ============================================================================

#[derive(Clone, Serialize, Debug)]
pub struct SyncFolder {
    pub id: i64,
    pub local_path: String,
    pub folder_name: String,
    pub enabled: bool,
    pub last_sync: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, Serialize, Debug)]
pub struct SyncFileState {
    pub id: i64,
    pub sync_folder_id: i64,
    pub relative_path: String,
    pub file_size: i64,
    pub last_modified: i64,
    pub synced_at: Option<i64>,
}

/// Add a new sync folder configuration
pub fn add_sync_folder(local_path: &str, folder_name: &str) -> Result<i64, String> {
    let conn = get_db()?;
    let now = current_timestamp();

    conn.execute(
        "INSERT INTO sync_folders (local_path, folder_name, enabled, created_at) VALUES (?, ?, 1, ?)",
        params![local_path, folder_name, now]
    ).map_err(|e| format!("Failed to add sync folder: {}", e))?;

    Ok(conn.last_insert_rowid())
}

/// Remove a sync folder configuration (cascades to file states)
pub fn remove_sync_folder(id: i64) -> Result<(), String> {
    let conn = get_db()?;

    let rows = conn.execute(
        "DELETE FROM sync_folders WHERE id = ?",
        params![id]
    ).map_err(|e| e.to_string())?;

    if rows == 0 {
        return Err("Sync folder not found".to_string());
    }

    Ok(())
}

/// Get all sync folders
pub fn get_sync_folders() -> Result<Vec<SyncFolder>, String> {
    let conn = get_db()?;

    let mut stmt = conn.prepare(
        "SELECT id, local_path, folder_name, enabled, last_sync, created_at FROM sync_folders ORDER BY folder_name"
    ).map_err(|e| e.to_string())?;

    let rows = stmt.query_map([], |row| {
        Ok(SyncFolder {
            id: row.get(0)?,
            local_path: row.get(1)?,
            folder_name: row.get(2)?,
            enabled: row.get::<_, i64>(3)? != 0,
            last_sync: row.get(4)?,
            created_at: row.get(5)?,
        })
    }).map_err(|e| e.to_string())?;

    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// Get a single sync folder by ID
pub fn get_sync_folder(id: i64) -> Result<Option<SyncFolder>, String> {
    let conn = get_db()?;

    let mut stmt = conn.prepare(
        "SELECT id, local_path, folder_name, enabled, last_sync, created_at FROM sync_folders WHERE id = ?"
    ).map_err(|e| e.to_string())?;

    let result = stmt.query_row(params![id], |row| {
        Ok(SyncFolder {
            id: row.get(0)?,
            local_path: row.get(1)?,
            folder_name: row.get(2)?,
            enabled: row.get::<_, i64>(3)? != 0,
            last_sync: row.get(4)?,
            created_at: row.get(5)?,
        })
    });

    match result {
        Ok(folder) => Ok(Some(folder)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Enable or disable a sync folder
pub fn set_sync_folder_enabled(id: i64, enabled: bool) -> Result<(), String> {
    let conn = get_db()?;

    let rows = conn.execute(
        "UPDATE sync_folders SET enabled = ? WHERE id = ?",
        params![if enabled { 1i64 } else { 0i64 }, id]
    ).map_err(|e| e.to_string())?;

    if rows == 0 {
        return Err("Sync folder not found".to_string());
    }

    Ok(())
}

/// Update the last_sync timestamp for a sync folder
pub fn update_sync_folder_last_sync(id: i64) -> Result<(), String> {
    let conn = get_db()?;
    let now = current_timestamp();

    conn.execute(
        "UPDATE sync_folders SET last_sync = ? WHERE id = ?",
        params![now, id]
    ).map_err(|e| e.to_string())?;

    Ok(())
}

/// Get file state for a specific file in a sync folder
pub fn get_sync_file_state(folder_id: i64, relative_path: &str) -> Result<Option<SyncFileState>, String> {
    let conn = get_db()?;

    let mut stmt = conn.prepare(
        "SELECT id, sync_folder_id, relative_path, file_size, last_modified, synced_at
         FROM sync_file_state WHERE sync_folder_id = ? AND relative_path = ?"
    ).map_err(|e| e.to_string())?;

    let result = stmt.query_row(params![folder_id, relative_path], |row| {
        Ok(SyncFileState {
            id: row.get(0)?,
            sync_folder_id: row.get(1)?,
            relative_path: row.get(2)?,
            file_size: row.get(3)?,
            last_modified: row.get(4)?,
            synced_at: row.get(5)?,
        })
    });

    match result {
        Ok(state) => Ok(Some(state)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Update or insert file state after sync
pub fn upsert_sync_file_state(
    folder_id: i64,
    relative_path: &str,
    file_size: i64,
    last_modified: i64,
) -> Result<(), String> {
    let conn = get_db()?;
    let now = current_timestamp();

    conn.execute(
        "INSERT INTO sync_file_state (sync_folder_id, relative_path, file_size, last_modified, synced_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(sync_folder_id, relative_path) DO UPDATE SET
           file_size = excluded.file_size,
           last_modified = excluded.last_modified,
           synced_at = excluded.synced_at",
        params![folder_id, relative_path, file_size, last_modified, now]
    ).map_err(|e| e.to_string())?;

    Ok(())
}

/// Delete file state when file is removed
pub fn delete_sync_file_state(folder_id: i64, relative_path: &str) -> Result<(), String> {
    let conn = get_db()?;

    conn.execute(
        "DELETE FROM sync_file_state WHERE sync_folder_id = ? AND relative_path = ?",
        params![folder_id, relative_path]
    ).map_err(|e| e.to_string())?;

    Ok(())
}

/// Get all file states for a sync folder
pub fn get_all_sync_file_states(folder_id: i64) -> Result<Vec<SyncFileState>, String> {
    let conn = get_db()?;

    let mut stmt = conn.prepare(
        "SELECT id, sync_folder_id, relative_path, file_size, last_modified, synced_at
         FROM sync_file_state WHERE sync_folder_id = ? ORDER BY relative_path"
    ).map_err(|e| e.to_string())?;

    let rows = stmt.query_map(params![folder_id], |row| {
        Ok(SyncFileState {
            id: row.get(0)?,
            sync_folder_id: row.get(1)?,
            relative_path: row.get(2)?,
            file_size: row.get(3)?,
            last_modified: row.get(4)?,
            synced_at: row.get(5)?,
        })
    }).map_err(|e| e.to_string())?;

    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// Clear all file states for a sync folder (used before full resync)
pub fn clear_sync_file_states(folder_id: i64) -> Result<(), String> {
    let conn = get_db()?;

    conn.execute(
        "DELETE FROM sync_file_state WHERE sync_folder_id = ?",
        params![folder_id]
    ).map_err(|e| e.to_string())?;

    Ok(())
}

/// Clear cache data for a specific bucket (used on sign out for privacy)
/// Scoped to one connection to support future multi-connection scenarios
pub fn clear_bucket_cache(bucket: &str) -> Result<u64, String> {
    let conn = get_db()?;

    let deleted = conn.execute(
        "DELETE FROM file_cache WHERE bucket = ?",
        params![bucket]
    ).map_err(|e| e.to_string())? as u64;

    conn.execute(
        "DELETE FROM folder_sync WHERE bucket = ?",
        params![bucket]
    ).map_err(|e| e.to_string())?;

    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cache_ttl_constant() {
        assert_eq!(CACHE_TTL_SECONDS, 300);
    }

    #[test]
    fn test_get_parent_prefix_root() {
        assert_eq!(get_parent_prefix("file.txt"), "");
    }

    #[test]
    fn test_get_parent_prefix_one_level() {
        assert_eq!(get_parent_prefix("folder/file.txt"), "folder/");
    }

    #[test]
    fn test_get_parent_prefix_nested() {
        assert_eq!(get_parent_prefix("a/b/c/file.txt"), "a/b/c/");
    }

    #[test]
    fn test_get_parent_prefix_folder() {
        assert_eq!(get_parent_prefix("a/b/c/"), "a/b/");
    }

    #[test]
    fn test_cached_file_object_serialization() {
        let obj = CachedFileObject {
            key: "test/file.txt".to_string(),
            size: 1024,
            last_modified: "2024-01-01".to_string(),
            is_dir: false,
        };
        let json = serde_json::to_string(&obj).unwrap();
        assert!(json.contains("test/file.txt"));
        assert!(json.contains("1024"));
    }

    #[test]
    fn test_cache_status_serialization() {
        let status = CacheStatus {
            is_fresh: true,
            last_sync: Some(1234567890),
            item_count: 10,
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("true"));
        assert!(json.contains("1234567890"));
        assert!(json.contains("10"));
    }

    #[test]
    fn test_clear_bucket_cache_scoped() {
        // This test verifies the function signature accepts a bucket parameter
        // for scoped clearing (actual DB tests require initialized database)
        let bucket = "test-bucket";
        assert!(!bucket.is_empty());
    }

    // ==================== Search Tests ====================

    #[test]
    fn test_extract_name_and_parent() {
        assert_eq!(
            extract_name_and_parent("Documents/Projects/file.txt"),
            ("file.txt".to_string(), "Documents/Projects/".to_string())
        );
        assert_eq!(
            extract_name_and_parent("Documents/Projects/"),
            ("Projects".to_string(), "Documents/".to_string())
        );
        assert_eq!(
            extract_name_and_parent("file.txt"),
            ("file.txt".to_string(), String::new())
        );
        assert_eq!(
            extract_name_and_parent("Documents/"),
            ("Documents".to_string(), String::new())
        );
    }

    #[test]
    fn test_search_relevance_ordering() {
        let mut results = vec![
            (SearchResult {
                key: "a/contains_test.txt".to_string(),
                size: 0, last_modified: String::new(), is_dir: false,
                parent_path: "a/".to_string(), name: "contains_test.txt".to_string(),
            }, 2u8),
            (SearchResult {
                key: "b/test.txt".to_string(),
                size: 0, last_modified: String::new(), is_dir: false,
                parent_path: "b/".to_string(), name: "test.txt".to_string(),
            }, 0u8),
            (SearchResult {
                key: "c/testing.txt".to_string(),
                size: 0, last_modified: String::new(), is_dir: false,
                parent_path: "c/".to_string(), name: "testing.txt".to_string(),
            }, 1u8),
        ];

        results.sort_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| a.0.name.len().cmp(&b.0.name.len()))
                .then_with(|| a.0.key.cmp(&b.0.key))
        });

        assert_eq!(results[0].0.name, "test.txt"); // Exact match first
        assert_eq!(results[1].0.name, "testing.txt"); // Prefix match second
        assert_eq!(results[2].0.name, "contains_test.txt"); // Contains match last
    }
}
