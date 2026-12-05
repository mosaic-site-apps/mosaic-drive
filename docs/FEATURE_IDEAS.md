# Mosaic Drive — Prioritized Feature Ideas

**Date:** 3 December 2026 (America/Toronto)  
**Repo reviewed:** [mosaic-site-apps/mosaic-drive](https://github.com/mosaic-site-apps/mosaic-drive) (`main` at `57cdf37`, plus open PR #1 on `cursor/security-fixes-23ca`)  
**Method:** Read the earlier review at `/workspace/mosaic-drive-review/mosaic-drive-code-review.md`, `ROADMAP.md`, and the current source (Rust commands, cache, frontend, CI). Suggestions only — no code, issues, or PRs were changed.

Effort key: **S** = a day or less, **M** = a few days, **L** = a week or more, or a new subsystem.

---

## What already exists (do not rebuild)

These are already in the product. Several look like gaps if you only read the older roadmap.

| Area | What is already there |
|------|------------------------|
| Browse | List and column views, sort by name/date/size, multi-select, rename, “Move to…”, in-app drag-to-move onto folders (`FileBrowser.tsx` internal drag state + `move_files`) |
| Search | Current-folder name filter (`searchQuery` in `FileBrowser.tsx`) |
| Preview | Images, PDF, video, and audio in column view, via `get_presigned_url` (`FilePreview.tsx`, `PREVIEWABLE_TYPES`) |
| Uploads | Drag-and-drop from the OS, auto-increment duplicate names, concurrent uploads (max 3), a persisted queue with pause/resume/skip/retry (`UPLOAD_QUEUE_STORAGE_KEY`) |
| Large uploads | Multipart for files over 50MB in 10MB parts, 3 retries, abort on cancel (`upload_file` in `commands.rs`) — but the S3 upload ID is not persisted, so a paused item restarts from byte 0 |
| Downloads | Single file, folder-as-zip, bulk to a folder, progress events — but **no** queue, cancel, or resume |
| Trash | Soft delete to `.Trash/{timestamp}_{filename}`, empty trash, permanent delete in the trash view. **No restore.** |
| Auth | Auto-reconnect; PR #1 moves the secret out of `localStorage` into the OS keychain and adds `connect_with_keychain` / `clear_stored_credentials` |
| Sharing (backend only) | `get_presigned_url` (default 15 minutes). Used by the preview pane (1-hour expiry), **not** exposed as a “Copy link” action |
| Cache | SQLite metadata cache with a 5-minute TTL (`cache.rs`, `001_initial.sql`). Metadata only — no local file bodies. `cleanup_old_cache` is defined and never called |
| Stats | `get_storage_stats` walks the whole bucket; the UI shows used bytes. `total_bytes` is always `0` |
| Updater | Tauri updater + GitHub Releases, startup check and install banner in `App.tsx` |
| Signing | Updater minisign key in `tauri.conf.json`; CI uses `TAURI_SIGNING_*` secrets. Apple notarization is **not** in `release.yml` |
| Builds | Release workflow builds Apple Silicon and Intel macOS on tag `v*`. Windows and Linux matrix entries are present but commented out |
| Tests / CI | `main` has no tests and no PR checks. PR #1 adds 31 Rust unit tests for validation helpers; they still will not run in CI unless a new workflow is added |

`ROADMAP.md` is slightly stale: “Drag-drop to move files” is listed as a WebView limitation, but in-app file-to-folder moves are implemented. Drag-*out* to Finder is still missing.

Already planned there, so they are not re-proposed as new ideas except as longer-term P2 where the code makes the gap concrete:

- v0.4.0 File Provider Extension / Finder sidebar / on-demand download
- v0.4.0 Sync other local directories
- v0.5.0 AI assistant
- Future: drag-out to Finder, tagging, favorites, recent files

---

## P0 — High value, low-to-moderate effort

### 1. “Copy share link” in the context menu
- **Rationale:** `get_presigned_url` in `commands.rs` already builds a time-limited GET URL (default 900 seconds) and validates bucket/key. `FilePreview.tsx` already calls it to stream previews (with a 1-hour expiry). The right-click menu (`FileBrowser.tsx`) has Download, Rename, Move to, and Trash — but no Share or Copy link. This is the smallest way to turn a finished backend into a user-facing feature.
- **Effort:** S
- **Dependencies:** None. After PR #1, keep using the same command (it already validates keys).

### 2. Sign out / forget this account
- **Rationale:** There is no sign-out, disconnect, or “forget credentials” control in `App.tsx` or `FileBrowser.tsx`. After PR #1, the secret lives in the keychain and `clear_stored_credentials` is registered in `lib.rs`, but the frontend never invokes it. Auto-reconnect will keep signing the last access key back in with no way to leave. A sidebar or menu action should clear the keychain entry, drop `mosaic-drive-access-key` from `localStorage`, and return to `AuthScreen`.
- **Effort:** S
- **Dependencies:** Needs PR #1 merged (or the new commands cherry-picked). On `main` today the secret is still in `localStorage` under `mosaic-drive-credentials`.

### 3. Run tests and a build on every pull request
- **Rationale:** The only workflow is `.github/workflows/release.yml`, and it runs only on tags `v*`. PR #1 adds 31 Rust tests (`validate_bucket_name`, `validate_s3_key`, `sanitize_zip_entry_name`, `safe_join_path`) that will not run on GitHub unless a `pull_request` / `push` workflow is added. A small CI job (`cargo test` in `src-tauri`, `npm ci && npm run build`, maybe `cargo clippy`) would have caught regressions in the security helpers and given this repo its first PR checks.
- **Effort:** S
- **Dependencies:** Most useful after PR #1 lands, so the new tests are on `main`. The workflow itself can be written now.

### 4. Restore from Trash
- **Rationale:** `move_to_trash` copies the object to `.Trash/{timestamp}_{filename}` and deletes the original. The trash view can permanently delete or empty the prefix (`empty_trash`). There is no restore. The copy-then-delete path in `move_files` / `rename_object` can put the object back, with a prompt if the original name is taken. This is the missing half of a trash system users already see in the sidebar.
- **Effort:** S
- **Dependencies:** None.

### 5. “Show in Finder” (or Explorer) after a download
- **Rationale:** `tauri-plugin-opener` is already initialized in `lib.rs` and listed in `capabilities/default.json`, but nothing in the UI calls it. Downloads already return the saved path (`download_file`, `download_folder`, `download_files_to_folder`). Revealing that path — and optionally offering “Open” — is a small, high-frequency polish item after a successful transfer.
- **Effort:** S
- **Dependencies:** None. On Windows this becomes “Show in Explorer”; worth pairing with idea 12 if/when that build ships.

### 6. Custom S3 endpoint and region in app Settings (not on the login screen)
- **Product decision (Jody, 4 Dec 2026):** Keep onboarding simple. New users sign in to a Mosaic-hosted bucket by default, and the login/sign-up screen stays as it is. Only power users who want their own MinIO or other S3-compatible endpoint should find this option, in the app's Settings.
- **Rationale:** `AuthScreen.tsx` hardcodes `https://s3.mosaic.site` in a hidden field, even though `connect` already takes `endpoint` and `S3Client::new` already takes an optional region (always `None` today, falling back to `us-east-1`). PR #1 already stores the endpoint in the keychain next to the secret. An "Advanced / Custom endpoint" section in Settings (endpoint URL plus a region override, with a reset to the Mosaic default) lets the same app talk to MinIO, AWS or another endpoint without a rebuild, and is the base for multi-account profiles (idea 11).
- **Effort:** S–M (includes adding a Settings surface if one does not exist yet)
- **Dependencies:** Works on `main`. Auto-reconnect with a *stored* custom endpoint is cleaner after PR #1.
- **Product decision (Jody, 4 Dec 2026):** Adding a custom endpoint must **not** require signing out of Mosaic or replacing the current connection. It adds a second connection alongside the Mosaic-hosted one (e.g. Mosaic + MinIO at the same time). Build it as "Add connection" in Settings on top of idea 11's multi-profile model, not as a single-connection swap that forces re-authentication.

### 7. In-app preview for text, Markdown, and code
- **Rationale:** `FilePreview.tsx` already classifies `text`, `code`, `data`, and `config` extensions and has a 50MB preview cap, but `PREVIEWABLE_TYPES` is only `image`, `video`, `audio`, and `pdf`. Those types currently get an icon only. Fetching the object through the existing presigned-URL path and rendering a read-only viewer (and Markdown as formatted text) fills a gap the type system already anticipates, without new Rust commands.
- **Effort:** S (plain text / Markdown) to M if syntax highlighting is included
- **Dependencies:** None. Prefer bundling any highlighter assets so the CSP does not need a new CDN (see idea 14).

### 8. Recursive search over the SQLite metadata cache — ✅ APPROVED, queued next after sign-out
- **Status (Jody, 4 Dec 2026):** Approved. Queued as the next build after the sign-out feature (idea 2). Scope: search the whole bucket using the local file-list cache (which already stores full paths), and jump to a result's folder on click. Effort: M.
- **Rationale:** The search box only filters the current folder’s file names (`searchQuery` in `FileBrowser.tsx`) and is cleared on navigation. `file_cache` already stores `bucket`, `key`, `size`, `last_modified`, and `is_dir` with a prefix index (`001_initial.sql`, `cache.rs`). A “search this bucket” query against cached keys — jumping to the parent folder on click, and showing a “not yet indexed” hint for unsynced prefixes — is much closer to what users expect, without waiting on the v0.5.0 AI search in the roadmap.
- **Effort:** M
- **Dependencies:** None. Results are only as complete as folders already visited (or prefetched). A later “index all prefixes in the background” pass would make it complete.

---

## P1 — Important, more work or a bigger surface

### 9. A real download queue, with cancel and pause
- **Rationale:** Uploads have a persisted queue, concurrency cap, pause/resume/skip, and `cancel_current_upload` (`AppState.cancel_upload`). Downloads emit `download-progress` and show a single green progress row, with no cancel control, no queue, and no way to start a second download while one is running. Folder and bulk downloads also hold the S3 client lock for the whole job and load each object with `body.collect()` into memory. A download queue modelled on the upload one — plus a `cancel_current_download` flag — is the obvious parity feature. Pause/resume of a *partial file* needs ranged GETs (idea 15).
- **Effort:** M for queue + cancel; L if mid-file resume is in the first cut
- **Dependencies:** None. Path safety from PR #1 should be merged first so new download code sits on `validate_s3_key` / `safe_join_path`.

### 10. Truly resumable multipart uploads
- **Rationale:** `upload_file` creates a multipart upload, retries individual parts, and on complete-failure intentionally does **not** abort so “the user might want to retry completion” — but the `upload_id` and completed part list are only in memory. The frontend queue persists path and status in `localStorage`; a paused or retried item starts a brand-new upload. Persisting `upload_id`, part ETAs/ETags, and the local file path (and checking the file has not changed) would make pause/resume and app-restart recovery actually resume, which is the main remaining gap versus Transmit/Cyberduck for large files.
- **Effort:** L
- **Dependencies:** None. SQLite is a better store than `localStorage` for this state (`folder_sync` already shows the pattern).

### 11. Multiple simultaneous connections (accounts and profiles)
- **Product decision (Jody, 4 Dec 2026):** Several connections must be able to stay active at the same time, e.g. stay signed in to the Mosaic-hosted bucket **and** add a MinIO or other S3-compatible endpoint alongside it. Switching between them must not force sign-out or re-authentication. Each connection has its own Sign out (idea 2) that affects only that connection.
- **Rationale:** Today one connection is held in `AppState.client`, the login screen treats the access key as the bucket name, `list_buckets` is implemented but never called from the UI, and `App.tsx` keeps a single access-key pointer. PR #1 already keys the keychain by access key and stores a per-key endpoint, which is the right primitive. The backend should hold a map of connection id to S3 client (and its own cache namespace), with every command taking a connection id. The UI should show the connections side by side (e.g. a sidebar list with Mosaic first by default) and keep transfers tied to their connection. The Mosaic-hosted account stays the default onboarding path; extra connections are added from Settings (idea 6).
- **Effort:** M–L (the backend move from one client to several touches most commands)
- **Dependencies:** Needs PR #1 merged. Pairs with idea 6 (add-connection UI in Settings) and idea 2 (per-connection sign out). Sign-out work should already be written per connection so it does not need reworking.

### 12. Official Windows and Linux builds
- **Rationale:** `release.yml` already scaffolds `windows-latest` and `ubuntu-22.04` entries, commented out. `main.rs` already has the Windows subsystem attribute. The earlier review flagged Unix-centric path handling; PR #1 adds drive-letter and backslash rejection in `validate_s3_key`, `sanitize_zip_entry_name`, and `safe_join_path`, which is the right foundation. Uncommenting the matrix, verifying dialogs/keychain/paths, and producing installer artifacts would make the “Windows support matters” constraint real. Linux is the same job once the Ubuntu deps step is on.
- **Effort:** M
- **Dependencies:** Strongly prefers PR #1 merged before the first Windows release, so download/zip path checks are in the build.

### 13. Keyboard navigation and a basic accessibility pass
- **Rationale:** Multi-select uses Shift/Cmd-click, and dialogs handle Enter/Escape. There are no arrow-key file navigation, type-ahead, Cmd/Ctrl+A, Delete-to-trash, Cmd+C for a share link, or Cmd+F to focus search, and essentially no `aria-*` or `role` attributes in `FileBrowser.tsx`. `FileBrowser.tsx` is already ~2,700 lines, so this is also a chance to split the queue, list, and dialogs into smaller components. High daily-use value once the file list is the main surface.
- **Effort:** M
- **Dependencies:** None. Share-link and restore shortcuts should land after ideas 1 and 4.

### 14. Hardening beyond PR #1, plus Apple notarization
- **Rationale:** PR #1 closes the three review findings (keychain, download validation, zip-slip). Remaining issues still visible in the tree: `img-src https:` in `tauri.conf.json` allows any image URL; `FilePreview.tsx` loads the PDF.js worker from `//unpkg.com/pdfjs-dist@…`, which is both a supply-chain dependency and likely at odds with `script-src 'self'` / `connect-src`. `cleanup_old_cache` is never scheduled. `println!` debug traces remain in release commands (`list_objects`, `get_storage_stats`, and some PR #1 keychain warnings). Separately, `release.yml` signs *updater* artifacts but does not notarize or staple the macOS app, so Gatekeeper will still warn on first launch. Bundle the worker, tighten CSP, wire cache cleanup, switch to a logging crate, and add notarization secrets/steps to the existing release job.
- **Effort:** S for CSP/worker/cache cleanup/logging; M once notarization is included
- **Dependencies:** None for CSP and cleanup. Notarization needs Apple Developer credentials in GitHub secrets. Do not regress PR #1’s keychain or path checks.

---

## P2 — Larger or later

### 15. Streaming and ranged downloads; cap folder-zip memory
- **Rationale:** Every download path (`download_file`, `download_folder`, `download_files_as_zip`, `download_files_to_folder`) does `get_object` + `body.collect()` and holds the whole object in RAM. Folder-as-zip also lists every child with no size or count cap (the earlier review’s pagination note). For large videos or big folders this can stall or OOM. Stream to disk, use HTTP Range for resume, and refuse or split oversized zips. This completes idea 9’s mid-file pause.
- **Effort:** L
- **Dependencies:** Best after the download queue (idea 9) and PR #1 path helpers.

### 16. S3 object versioning (and, later, lifecycle / storage class)
- **Rationale:** There is no `list_object_versions`, no version id on get/delete, and no storage-class or lifecycle calls in `s3_client.rs` / `commands.rs`. Mosaic/MinIO can still have versioning enabled on a bucket; today a rename or trash delete is a copy+delete of the latest object only. A versions panel — list, preview, restore, and permanent-delete a version — is the standard next step for a serious S3 client. Lifecycle rules and storage-class edits are a natural follow-on, not a first cut.
- **Effort:** M for a versions list/restore; L if lifecycle UI is in scope
- **Dependencies:** None. Preview can reuse `get_presigned_url` once it accepts a version id.

### 17. Selective folder sync and a local content cache
- **Rationale:** The SQLite layer is a listing cache (`file_cache` / `folder_sync`), not a file cache. `cleanup_old_cache` exists but is unused; there is no offline open, no watch of a local folder, and no background up/down sync. This is already the second half of roadmap v0.4.0 (“Sync other local directories to Mosaic Drive”). Doing it in-process (watched folders, a content cache with a size cap, conflict UI) delivers sync on all platforms *before* or alongside the macOS File Provider work, and finally gives `cleanup_old_cache` a reason to run.
- **Effort:** L
- **Dependencies:** Resumable uploads (idea 10) and a download queue (idea 9) should come first so sync can reuse them.

### 18. Finder / File Provider integration
- **Rationale:** Still the headline v0.4.0 item: appear in the Finder sidebar, on-demand download, cloud status badges, settings toggle. That is a native Swift File Provider extension bundled next to the Tauri app — not a rewrite. Drag-out to Finder (listed under “Future” in `ROADMAP.md`) is a smaller, related slice if the full extension is too large for the next cycle. This remains the right long-term macOS differentiator; it does not replace Windows (idea 12) or in-app sync (idea 17).
- **Effort:** L
- **Dependencies:** A working content cache / sync layer (idea 17) will do a lot of the heavy lifting. macOS-only.

---

## Suggested sequence

1. Merge PR #1 after a manual pass (keychain reconnect, a folder download, a zip with odd keys).
2. Land the P0 UI wins that are mostly wiring: share link, sign out, restore, reveal in Finder, custom endpoint in Settings, PR CI.
3. Add cache-backed search and text/code preview.
4. Build download-queue parity, then true multipart resume.
5. Multiple simultaneous connections (Mosaic + custom endpoints), Windows/Linux builds, keyboard/a11y, CSP + notarization.
6. Treat versioning, sync, and File Provider as the v0.4+ track already sketched in `ROADMAP.md`.

---

## Counts

| Tier | Count | Ideas |
|------|------:|-------|
| **P0** | 8 | Share link; sign out; PR CI; restore from trash; reveal in Finder; custom endpoint in Settings; text/code preview; cache-backed search |
| **P1** | 6 | Download queue + cancel; resumable multipart uploads; multiple simultaneous connections; Windows/Linux builds; keyboard/a11y; hardening + notarization |
| **P2** | 4 | Streaming/ranged downloads; versioning; selective sync + content cache; File Provider |
| **Total** | **18** | |
