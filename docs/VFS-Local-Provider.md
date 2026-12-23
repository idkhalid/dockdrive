# VFS and Local Provider Foundation

## Changes

- Expanded `StorageProvider` with `list`, `stat`, `read`, `read_range`, `write`, `create_dir`, `delete`, and `rename`, plus explicit capabilities and typed range/error types.
- Added `RemotePath` normalization rules rejecting traversal, control characters, backslashes, duplicate/absolute/trailing separators, and root creation of invalid paths.
- Added `LocalProvider`, scoped to a canonical root directory, with:
  - canonical path checks to reject symlink/path escape outside the root,
  - bounded 64 KiB streaming writes,
  - temporary-file-plus-rename writes with cleanup on failure,
  - byte-range reads,
  - recursive directory deletion only inside the scoped root.
- Added `core::vfs` with `VirtualPath` (raw and encoded/double-encoded traversal rejection, normalized absolute paths) and `VfsIdentity` (`provider + account_id + remote_id`).

## Verification

- `cargo fmt --all -- --check`
- `cargo check --workspace --all-targets`
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`

## Google Drive Adapter

`GoogleDriveClient` implements the full `StorageProvider` trait:
- Path-to-ID resolution by walking Drive child queries with escaped names.
- Paginated `list`, synthetic root `stat`, and streaming `read`/`read_range` (requires HTTP 206 for ranges).
- `write` spools the input stream to a bounded-memory temporary file then uses resumable upload, removing the temp file afterward.
- `create_dir` creates a Drive folder; `delete` moves to Drive trash.
- `rename` only supports the same parent folder; cross-folder move returns `Unsupported`.

## Scope

VFS root mapping and the loopback WebDAV server are now covered in `docs/VFS-Root-WebDAV.md`. Tauri/UI startup for WebDAV and Sync are not implemented yet. Google Drive `write` creates a new file (duplicate names are not overwritten), and checksum verification is not exposed through the trait yet.
