# Google Drive Provider Foundation

## Changes

- Added a Rust-only Google Drive read client.
- Validates `drive.file` access before a newly connected account is persisted.
- Refreshes access tokens from the OS vault refresh token in Rust.
- Supports paginated folder metadata listing at the provider boundary with validated folder IDs.
- Streams binary downloads in bounded 64 KiB chunks to the OS Downloads folder through a synced temporary file and rename.
- Creates folders and uploads local files with resumable uploads streamed from disk in bounded chunks.
- Opens the native file picker from Rust so the frontend never supplies arbitrary local paths.
- Reads Google Drive storage quota (`about.get`) for the Overview dashboard.
- Renames files/folders and moves them to Google Drive trash; trash requires explicit confirmation naming the item.
- Files rows expose a right-click context menu with Download (files only), Rename, and Delete.
- Previews images and videos up to 50 MB through raw IPC bytes and a temporary Blob URL; larger files are rejected with a download prompt. No raw Google URL or token reaches the frontend.

## Security

- Access tokens are transient and never persisted.
- Refresh tokens remain in the OS credential vault.
- Metadata listing parses metadata only. File contents are streamed only during an explicit download and never reach the frontend.
- Download file names are sanitized; existing files are not overwritten and failed writes leave no partial file.
- Folder names and Drive identifiers are validated before API requests. Selected upload files are read directly from the path returned by the native picker.
- No provider token or credential reaches the frontend.

## IPC and UI

- `list_google_folder`, `create_google_folder`, `rename_google_file`, `trash_google_file`, `upload_google_file`, `download_google_file`, `preview_google_file`, `get_google_storage_quota`, `list_transfers`, and `clear_finished_transfers` expose narrow commands to the desktop frontend.
- Desktop Transfers lists upload/download records persisted in SQLite with progress, speed, status, direction filters, clear completed, and retry for failed/interrupted transfers. Running/paused records become interrupted on next startup; retry reuses the same record ID and restarts the transfer from the beginning, so the old interrupted/error row is replaced instead of duplicated.
- Active transfers support in-session Pause, Resume, and Cancel. Upload pause/cancel gates reads from the local file; download pause/cancel gates the chunk loop. Progress offsets are persisted in SQLite.
- Downloads verify received byte count against Content-Length; uploads verify Google's returned size against the local file size. Mismatches fail with an integrity error.
- Desktop Overview shows live remaining and total storage for every connected Google account, refreshes on focus, every 60 seconds, or manually; without a connected account it shows "No account connected".
- Files in the Tauri app shows the connected Google Drive root, account selector, folder navigation with breadcrumb, search, pagination, metadata details, folder creation, upload, and binary file download.
- Folder and file identifiers from the frontend are validated before use in Drive requests.
- Browser preview retains mock data because privileged commands are unavailable there.
- Files created or uploaded through DockDrive become visible under the `drive.file` scope.

## Scope

Google Docs/Sheets/Slides export and range-based streaming preview are not implemented. Preview currently loads files up to 50 MB into bounded memory and uses a Blob URL. Cross-restart resume is implemented for downloads (HTTP Range from app-data partial checkpoints) and uploads (Google resumable session URI stored in the OS credential vault, status queried before sending remaining bytes). Checksum verification beyond size checks remains unimplemented.
