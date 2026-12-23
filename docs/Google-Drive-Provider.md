# Google Drive Provider Foundation

## Changes

- Added a Rust-only Google Drive read client.
- Validates `drive.file` access before a newly connected account is persisted.
- Refreshes access tokens from the OS vault refresh token in Rust.
- Supports paginated folder metadata listing at the provider boundary with validated folder IDs.

## Security

- Access tokens are transient and never persisted.
- Refresh tokens remain in the OS credential vault.
- File contents are not loaded; only metadata fields are parsed.
- No provider token or credential reaches the frontend.

## IPC and UI

- `list_google_folder` exposes paginated folder metadata to the desktop frontend.
- Files in the Tauri app shows the connected Google Drive root, account selector, folder navigation with breadcrumb, search, pagination, and metadata details.
- Folder identifiers from the frontend are validated before being used in Drive queries.
- Browser preview retains mock data because privileged commands are unavailable there.
- New folder and Upload remain disabled until their Rust operations exist.

## Scope

Upload, delete, rename, streaming download, and range reads are not implemented.
