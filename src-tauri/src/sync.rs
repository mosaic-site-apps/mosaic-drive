// Sync engine for one-way local → S3 file synchronization

use crate::cache::{self, SyncFolder};
use crate::s3_client::S3Client;
use notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::new_debouncer;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;
use walkdir::WalkDir;

/// S3 prefix for synced folders
const SYNC_PREFIX: &str = "MDrive Cloud/";

/// Debounce duration for file system events
const DEBOUNCE_DURATION_MS: u64 = 500;

/// Sync event types
#[derive(Clone, Debug)]
pub enum SyncEvent {
    Created {
        folder_id: i64,
        relative_path: String,
        full_path: PathBuf,
    },
    Modified {
        folder_id: i64,
        relative_path: String,
        full_path: PathBuf,
    },
    Deleted {
        folder_id: i64,
        relative_path: String,
    },
}

/// Sync status for a folder
#[derive(Clone, Serialize, Debug)]
pub struct SyncStatus {
    pub folder_id: i64,
    pub status: String, // "idle", "syncing", "error"
    pub message: Option<String>,
    pub files_synced: i64,
    pub files_total: i64,
    pub current_file: Option<String>,
}

/// The main sync engine
pub struct SyncEngine {
    /// File watcher handle
    watcher: Mutex<Option<RecommendedWatcher>>,
    /// Debouncer handle - kept alive to maintain debouncing
    #[allow(dead_code)]
    debouncer: Mutex<Option<notify_debouncer_mini::Debouncer<RecommendedWatcher>>>,
    /// Queue of pending sync events
    sync_queue: Arc<Mutex<VecDeque<SyncEvent>>>,
    /// Map of folder_id -> local_path for quick lookup
    folder_paths: Arc<Mutex<HashMap<i64, PathBuf>>>,
    /// Currently processing flag
    is_processing: Arc<Mutex<bool>>,
    /// The bucket name (username)
    bucket: Mutex<Option<String>>,
    /// Set of folder IDs currently being synced (to prevent concurrent syncs)
    syncing_folders: Arc<Mutex<HashSet<i64>>>,
}

impl SyncEngine {
    /// Create a new sync engine
    pub fn new() -> Self {
        Self {
            watcher: Mutex::new(None),
            debouncer: Mutex::new(None),
            sync_queue: Arc::new(Mutex::new(VecDeque::new())),
            folder_paths: Arc::new(Mutex::new(HashMap::new())),
            is_processing: Arc::new(Mutex::new(false)),
            bucket: Mutex::new(None),
            syncing_folders: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Set the bucket name for sync operations
    pub async fn set_bucket(&self, bucket: String) {
        *self.bucket.lock().await = Some(bucket);
    }

    /// Get the S3 key for a synced file
    fn get_s3_key(folder_name: &str, relative_path: &str) -> String {
        if relative_path.is_empty() {
            format!("{}{}/", SYNC_PREFIX, folder_name)
        } else {
            format!("{}{}/{}", SYNC_PREFIX, folder_name, relative_path)
        }
    }

    /// Start watching all enabled sync folders
    pub async fn start_watching(&self, _app: AppHandle) -> Result<(), String> {
        let folders = cache::get_sync_folders()?;
        let enabled_folders: Vec<_> = folders.into_iter().filter(|f| f.enabled).collect();

        if enabled_folders.is_empty() {
            #[cfg(debug_assertions)]
            println!("DEBUG: No enabled sync folders to watch");
            return Ok(());
        }

        // Store folder paths for lookup
        {
            let mut paths = self.folder_paths.lock().await;
            for folder in &enabled_folders {
                paths.insert(folder.id, PathBuf::from(&folder.local_path));
            }
        }

        // Create the event handler
        let sync_queue = self.sync_queue.clone();
        let folder_paths = self.folder_paths.clone();

        // Create debouncer with event handler
        let mut debouncer = new_debouncer(
            Duration::from_millis(DEBOUNCE_DURATION_MS),
            move |result: Result<Vec<notify_debouncer_mini::DebouncedEvent>, notify::Error>| {
                match result {
                    Ok(events) => {
                        for event in events {
                            // Process the event
                            let path = &event.path;
                            #[cfg(debug_assertions)]
                            println!("DEBUG: File event: {:?} - {:?}", event.kind, path);

                            // Find which sync folder this belongs to
                            let folder_paths_clone = folder_paths.clone();
                            let sync_queue_clone = sync_queue.clone();
                            let path_clone = path.clone();

                            // We need to use a blocking task to access the async mutex
                            // from the sync callback
                            std::thread::spawn(move || {
                                let rt = tokio::runtime::Runtime::new().unwrap();
                                rt.block_on(async {
                                    let paths = folder_paths_clone.lock().await;
                                    for (folder_id, folder_path) in paths.iter() {
                                        if path_clone.starts_with(folder_path) {
                                            let relative = path_clone
                                                .strip_prefix(folder_path)
                                                .unwrap_or(&path_clone)
                                                .to_string_lossy()
                                                .to_string();

                                            // Skip hidden files and directories
                                            if relative.starts_with('.') || relative.contains("/.") {
                                                continue;
                                            }

                                            let sync_event = if path_clone.exists() {
                                                SyncEvent::Modified {
                                                    folder_id: *folder_id,
                                                    relative_path: relative,
                                                    full_path: path_clone.clone(),
                                                }
                                            } else {
                                                SyncEvent::Deleted {
                                                    folder_id: *folder_id,
                                                    relative_path: relative,
                                                }
                                            };

                                            let mut queue = sync_queue_clone.lock().await;
                                            queue.push_back(sync_event);
                                            break;
                                        }
                                    }
                                });
                            });
                        }
                    }
                    Err(e) => {
                        eprintln!("File watcher error: {:?}", e);
                    }
                }
            },
        )
        .map_err(|e| format!("Failed to create debouncer: {}", e))?;

        // Watch each enabled folder
        for folder in &enabled_folders {
            let path = Path::new(&folder.local_path);
            if path.exists() {
                debouncer
                    .watcher()
                    .watch(path, RecursiveMode::Recursive)
                    .map_err(|e| format!("Failed to watch {}: {}", folder.local_path, e))?;

                #[cfg(debug_assertions)]
                println!("DEBUG: Watching folder: {}", folder.local_path);
            } else {
                eprintln!("Sync folder does not exist: {}", folder.local_path);
            }
        }

        // Store the debouncer (keeps the watcher alive)
        *self.debouncer.lock().await = Some(debouncer);

        #[cfg(debug_assertions)]
        println!("DEBUG: Started watching {} sync folders", enabled_folders.len());

        Ok(())
    }

    /// Stop watching all folders
    pub async fn stop_watching(&self) {
        *self.debouncer.lock().await = None;
        *self.watcher.lock().await = None;
        self.folder_paths.lock().await.clear();

        #[cfg(debug_assertions)]
        println!("DEBUG: Stopped watching all sync folders");
    }

    /// Stop watching and drop all session state (pending queue, bucket) so
    /// nothing queued under one account can be uploaded after signing in to another
    pub async fn reset(&self) {
        self.stop_watching().await;
        self.sync_queue.lock().await.clear();
        self.syncing_folders.lock().await.clear();
        *self.bucket.lock().await = None;
    }

    /// Add a new folder to watch
    pub async fn add_folder(&self, folder: &SyncFolder) -> Result<(), String> {
        // Add to paths map
        {
            let mut paths = self.folder_paths.lock().await;
            paths.insert(folder.id, PathBuf::from(&folder.local_path));
        }

        // Add to watcher if active
        if let Some(ref mut debouncer) = *self.debouncer.lock().await {
            let path = Path::new(&folder.local_path);
            if path.exists() {
                debouncer
                    .watcher()
                    .watch(path, RecursiveMode::Recursive)
                    .map_err(|e| format!("Failed to watch {}: {}", folder.local_path, e))?;
            }
        }

        Ok(())
    }

    /// Remove a folder from watching
    pub async fn remove_folder(&self, folder_id: i64, local_path: &str) -> Result<(), String> {
        // Remove from paths map
        {
            let mut paths = self.folder_paths.lock().await;
            paths.remove(&folder_id);
        }

        // Remove from watcher if active
        if let Some(ref mut debouncer) = *self.debouncer.lock().await {
            let path = Path::new(local_path);
            let _ = debouncer.watcher().unwatch(path);
        }

        Ok(())
    }

    /// Process pending sync events
    pub async fn process_queue(&self, client: &S3Client, app: &AppHandle) -> Result<(), String> {
        // Check if already processing
        {
            let mut processing = self.is_processing.lock().await;
            if *processing {
                return Ok(());
            }
            *processing = true;
        }

        let bucket = {
            let b = self.bucket.lock().await;
            match b.as_ref() {
                Some(bucket) => bucket.clone(),
                None => {
                    *self.is_processing.lock().await = false;
                    return Err("No bucket configured".to_string());
                }
            }
        };

        // Process events one by one
        loop {
            let event = {
                let mut queue = self.sync_queue.lock().await;
                queue.pop_front()
            };

            match event {
                Some(sync_event) => {
                    if let Err(e) = self.process_event(&sync_event, client, &bucket, app).await {
                        eprintln!("Sync error: {}", e);
                        // Continue processing other events
                    }
                }
                None => break,
            }
        }

        *self.is_processing.lock().await = false;
        Ok(())
    }

    /// Process a single sync event
    async fn process_event(
        &self,
        event: &SyncEvent,
        client: &S3Client,
        bucket: &str,
        app: &AppHandle,
    ) -> Result<(), String> {
        match event {
            SyncEvent::Created {
                folder_id,
                relative_path,
                full_path,
            }
            | SyncEvent::Modified {
                folder_id,
                relative_path,
                full_path,
            } => {
                // Get folder info
                let folder = cache::get_sync_folder(*folder_id)?
                    .ok_or_else(|| "Sync folder not found".to_string())?;

                let s3_key = Self::get_s3_key(&folder.folder_name, relative_path);

                // Emit syncing status
                let _ = app.emit(
                    "sync-status",
                    SyncStatus {
                        folder_id: *folder_id,
                        status: "syncing".to_string(),
                        message: Some(format!("Uploading: {}", relative_path)),
                        files_synced: 0,
                        files_total: 1,
                        current_file: Some(relative_path.clone()),
                    },
                );

                // Check if it's a file or directory
                if full_path.is_dir() {
                    // Create folder marker in S3
                    let folder_key = format!("{}/", s3_key.trim_end_matches('/'));
                    client
                        .create_folder(bucket, &folder_key)
                        .await
                        .map_err(|e| format!("Failed to create folder: {}", e))?;
                } else if full_path.is_file() {
                    // Upload file
                    let file_path_str = full_path.to_string_lossy().to_string();
                    client
                        .upload_file(
                            bucket,
                            &s3_key,
                            &file_path_str,
                            None, // No progress callback for sync uploads
                        )
                        .await
                        .map_err(|e| format!("Failed to upload: {}", e))?;

                    // Update file state in database
                    let metadata = std::fs::metadata(full_path)
                        .map_err(|e| format!("Failed to get metadata: {}", e))?;

                    let file_size = metadata.len() as i64;
                    let last_modified = metadata
                        .modified()
                        .map(|t| {
                            t.duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0)
                        })
                        .unwrap_or(0);

                    cache::upsert_sync_file_state(*folder_id, relative_path, file_size, last_modified)?;
                }

                // Emit idle status
                let _ = app.emit(
                    "sync-status",
                    SyncStatus {
                        folder_id: *folder_id,
                        status: "idle".to_string(),
                        message: None,
                        files_synced: 1,
                        files_total: 1,
                        current_file: None,
                    },
                );

                cache::update_sync_folder_last_sync(*folder_id)?;
            }
            SyncEvent::Deleted {
                folder_id,
                relative_path,
            } => {
                // Get folder info
                let folder = cache::get_sync_folder(*folder_id)?
                    .ok_or_else(|| "Sync folder not found".to_string())?;

                let s3_key = Self::get_s3_key(&folder.folder_name, relative_path);

                // Delete from S3
                client
                    .delete_object(bucket, &s3_key)
                    .await
                    .map_err(|e| format!("Failed to delete: {}", e))?;

                // Remove from file state database
                cache::delete_sync_file_state(*folder_id, relative_path)?;

                cache::update_sync_folder_last_sync(*folder_id)?;

                #[cfg(debug_assertions)]
                println!("DEBUG: Deleted from S3: {}", s3_key);
            }
        }

        Ok(())
    }

    /// Perform initial sync for a folder (upload all existing files)
    pub async fn initial_sync(
        &self,
        folder: &SyncFolder,
        client: &S3Client,
        app: &AppHandle,
    ) -> Result<(), String> {
        // Check if this folder is already being synced
        {
            let mut syncing = self.syncing_folders.lock().await;
            if syncing.contains(&folder.id) {
                #[cfg(debug_assertions)]
                println!("DEBUG: Folder {} is already syncing, skipping", folder.folder_name);
                return Ok(()); // Already syncing, skip
            }
            syncing.insert(folder.id);
        }

        // Use a guard to ensure we remove from syncing_folders when done
        let result = self.do_initial_sync(folder, client, app).await;

        // Remove from syncing set
        {
            let mut syncing = self.syncing_folders.lock().await;
            syncing.remove(&folder.id);
        }

        result
    }

    /// Internal sync implementation
    async fn do_initial_sync(
        &self,
        folder: &SyncFolder,
        client: &S3Client,
        app: &AppHandle,
    ) -> Result<(), String> {
        let bucket = {
            let b = self.bucket.lock().await;
            match b.as_ref() {
                Some(bucket) => bucket.clone(),
                None => return Err("No bucket configured".to_string()),
            }
        };

        let local_path = Path::new(&folder.local_path);
        if !local_path.exists() {
            return Err(format!("Folder does not exist: {}", folder.local_path));
        }

        // Create the sync folder prefix in S3
        let folder_prefix = Self::get_s3_key(&folder.folder_name, "");
        client
            .create_folder(&bucket, &folder_prefix)
            .await
            .map_err(|e| format!("Failed to create sync folder prefix: {}", e))?;

        // Count total files for progress
        let total_files: i64 = WalkDir::new(local_path)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .filter(|e| {
                let name = e.file_name().to_string_lossy();
                !name.starts_with('.')
            })
            .count() as i64;

        // Emit initial status
        let _ = app.emit(
            "sync-status",
            SyncStatus {
                folder_id: folder.id,
                status: "syncing".to_string(),
                message: Some("Starting initial sync...".to_string()),
                files_synced: 0,
                files_total: total_files,
                current_file: None,
            },
        );

        let mut files_synced = 0i64;

        // Walk directory and upload files
        for entry in WalkDir::new(local_path)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy();

            // Skip hidden files and directories
            if name.starts_with('.') {
                continue;
            }

            let relative = path
                .strip_prefix(local_path)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();

            if relative.is_empty() {
                continue;
            }

            let s3_key = Self::get_s3_key(&folder.folder_name, &relative);

            if path.is_dir() {
                // Create folder marker
                let folder_key = format!("{}/", s3_key.trim_end_matches('/'));
                client
                    .create_folder(&bucket, &folder_key)
                    .await
                    .map_err(|e| format!("Failed to create folder: {}", e))?;
            } else if path.is_file() {
                // Emit progress
                let _ = app.emit(
                    "sync-status",
                    SyncStatus {
                        folder_id: folder.id,
                        status: "syncing".to_string(),
                        message: Some(format!("Uploading: {}", relative)),
                        files_synced,
                        files_total: total_files,
                        current_file: Some(relative.clone()),
                    },
                );

                // Upload file
                let file_path_str = path.to_string_lossy().to_string();
                client
                    .upload_file(&bucket, &s3_key, &file_path_str, None)
                    .await
                    .map_err(|e| format!("Failed to upload {}: {}", relative, e))?;

                // Update file state
                let metadata = std::fs::metadata(path)
                    .map_err(|e| format!("Failed to get metadata: {}", e))?;

                let file_size = metadata.len() as i64;
                let last_modified = metadata
                    .modified()
                    .map(|t| {
                        t.duration_since(UNIX_EPOCH)
                            .map(|d| d.as_secs() as i64)
                            .unwrap_or(0)
                    })
                    .unwrap_or(0);

                cache::upsert_sync_file_state(folder.id, &relative, file_size, last_modified)?;
                files_synced += 1;
            }
        }

        // Update last sync time
        cache::update_sync_folder_last_sync(folder.id)?;

        // Emit completion status
        let _ = app.emit(
            "sync-status",
            SyncStatus {
                folder_id: folder.id,
                status: "idle".to_string(),
                message: Some(format!("Synced {} files", files_synced)),
                files_synced,
                files_total: total_files,
                current_file: None,
            },
        );

        #[cfg(debug_assertions)]
        println!(
            "DEBUG: Initial sync complete for {}: {} files",
            folder.folder_name, files_synced
        );

        Ok(())
    }
}

impl Default for SyncEngine {
    fn default() -> Self {
        Self::new()
    }
}
