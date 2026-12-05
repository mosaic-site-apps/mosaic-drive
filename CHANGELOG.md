# Changelog

All notable changes to Mosaic Drive will be documented in this file.

## [0.4.0] - 2026-12-05

### Added
- Sync folders (experimental): watch local folders and upload changes to `MDrive Cloud/`
- Copy share link in the file context menu (presigned URL, 15-minute expiry)
- Sign out, with a warning when uploads are in progress; clears the keychain entry, the cached file listings for that bucket and the sync queue
- Bucket-wide search across the local metadata cache, ranked exact > prefix > contains

### Security
- Credentials are stored only in the macOS Keychain; existing localStorage credentials are migrated automatically on first launch
- Bucket names and object keys are validated on every download path (control characters, absolute paths, drive letters, traversal)
- Zip downloads sanitize entry names so they cannot write outside the chosen folder
- Strict Content Security Policy; debug logging limited to development builds
- Uploads restricted to the home directory
- Presigned URLs default to 15 minutes instead of 1 hour

## [0.3.0] - 2026-01-12

### Added
- File preview in column view (images, PDFs, video, audio, with type icons)
- Rename files and folders
- "Move to..." in the context menu

## [0.2.0] - 2025-01-11

### Added
- Multi-select files with Shift+Click (range) and Cmd+Click (toggle)
- Bulk delete for selected files
- Bulk download for selected files with folder picker
- Search/filter functionality to find files quickly
- Auto-updater via GitHub Releases

## [0.1.0] - 2025-01-10

### Added
- Initial release
- Persistent login (stays logged in between sessions)
- List view and Column view toggle
- Drag & drop uploads with visual feedback
- Concurrent uploads (up to 3 simultaneous)
- Upload queue with pause/resume/skip controls
- Auto-increment duplicate filenames
- Trash system (move to trash, empty trash)
- Hidden .keep files for empty folders
- Custom Mosaic icon
- Apple Silicon (aarch64) build
- Single file download with save dialog
- Folder download as ZIP
- Right-click context menu (Download, Trash, New Folder)
