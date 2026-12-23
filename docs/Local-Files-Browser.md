# Local Files Browser

## Changes

- Added local file commands in the Tauri shell backed by `LocalProvider` scoped to the configured local root:
  - `list_local_folder` for root/relative folder listing.
  - `create_local_folder`.
  - `rename_local_file` (same parent).
  - `delete_local_file` (explicit permanent delete; files are removed from local disk).
  - `upload_local_file` using the native file picker, streamed into `LocalProvider::write`, rejecting name collisions instead of overwriting.
  - `download_local_file` streamed from `LocalProvider::read` to the OS Downloads folder via `save_download_async`, with atomic temp-file rename and unique destination naming.
  - `preview_local_file` bounded to 50 MB for image/video previews through the same IPC preview path as Google Drive.
- Added `save_download_async` to `core::transfer` for bounded streaming async downloads with temp-file cleanup and overwrite avoidance.
- Added `DesktopFiles` source switcher (`Google Drive` / `Local`) in Files.
- Added `LocalFiles` UI:
  - Folder navigation and breadcrumb, search, refresh.
  - New folder, upload, download, image/video preview, rename, and permanent delete with explicit confirmation warning.
  - Right-click context menu for files and folders: Preview (files), Download (files), Rename, Delete.
  - Rename dialog works for both files and folders; delete confirmation explicitly warns that folders are removed with all contents.
  - File/folder details panel and unconfigured-root state linking to Settings.
  - Inline success/error notices.
- Added local path validation helpers rejecting empty names, `.`/`..`, separators, control characters, and traversal paths; local paths remain relative to the configured root.

## Affected Files

- `crates/core/src/transfer.rs`
- `src-tauri/src/main.rs`
- `src-tauri/Cargo.toml`
- `src/App.tsx`
- `README.md`
- `docs/Local-Root-WebDAV-Settings.md`

## Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 49 passed (4 app + 17 core + 28 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed
- `npm run build`: passed

## Security Notes

- All local commands resolve through `LocalProvider`, which canonicalizes paths and rejects escapes outside the configured root.
- Local paths from IPC are validated with `RemotePath`; traversal and separators are rejected before provider calls.
- The local root itself cannot be renamed or deleted via the file commands.
- Upload does not silently overwrite existing entries.
- Download writes through a temporary `.part` file then renames atomically and never overwrites an existing download.
- Permanent delete is explicit, confirmed in the UI, and scoped to the configured root.

## Known Limitations

- Local transfer history entries are not implemented yet.
- Local operations are not routed through the persistent transfer queue.
- Preview is limited to image/video extensions and 50 MB; other formats require download or WebDAV.
- Sync, encryption, Telegram, Google Docs export, and persistent transfer resume remain unimplemented.
