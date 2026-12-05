-- Sync folder configurations
CREATE TABLE IF NOT EXISTS sync_folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    local_path TEXT NOT NULL UNIQUE,
    folder_name TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_sync INTEGER,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sync_folders_enabled
    ON sync_folders(enabled);

-- Track individual file sync state for change detection
CREATE TABLE IF NOT EXISTS sync_file_state (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    sync_folder_id INTEGER NOT NULL,
    relative_path TEXT NOT NULL,
    file_size INTEGER NOT NULL DEFAULT 0,
    last_modified INTEGER NOT NULL,
    synced_at INTEGER,
    FOREIGN KEY(sync_folder_id) REFERENCES sync_folders(id) ON DELETE CASCADE,
    UNIQUE(sync_folder_id, relative_path)
);

CREATE INDEX IF NOT EXISTS idx_sync_file_state_folder
    ON sync_file_state(sync_folder_id);
