# VFS Root Mapping and Loopback WebDAV

## Changes

- Added SQLite migration `004_storage_roots.sql` with `storage_roots (id, name, provider, account_id, remote_root, created_at)` and cascading account deletion.
- Added `Database::save_account` for provider-agnostic account rows; `save_google_account` delegates to it.
- Added `Database::save_storage_root`, `storage_roots`, and `delete_storage_root`.
- Extended `core::vfs`:
  - `VirtualPath::segments`.
  - Validated `StorageRoot` mount aliases and remote-root prefixes.
  - `VfsResolver` mount/unmount/list/resolve from `VirtualPath` to `StorageProvider + RemotePath`.
  - Typed mount errors (`InvalidMount`, `MountExists`, `MountNotFound`, `NotMounted`).
- Added `core::webdav`:
  - `VfsDavFs` adapter over the shared VFS resolver and `StorageProvider` contract.
  - Virtual root `/` lists mounted storage roots; each mount resolves to its provider.
  - `OPTIONS`, `PROPFIND`, `GET`, `HEAD`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY` via `dav-server`; `COPY`/`COPY` collections stream or walk through the provider boundary rather than faking server-side copy.
  - Loopback-only binding to `127.0.0.1`.
  - 256-bit random bearer token (32 OS random bytes, hex encoded), constant-time comparison, rotation and revocation.
  - Strict `Host` validation against loopback host and bound port; requests with `Origin` rejected; no CORS headers.
  - Request body limit 2 GiB, request timeout 300 seconds, concurrency limit 32.
  - `GET`/`HEAD` with HTTP `Range` via `dav-server`; seeks beyond zero require provider `range_reads` support.
  - Writes use a bounded duplex stream into `StorageProvider::write`; no full-file buffering in WebDAV.
- Added `getrandom`, `axum`, `dav-server`, `bytes`, `futures-util`, and `tower-http` dependencies.

## Affected Files

- `crates/core/src/db/migrations/004_storage_roots.sql`
- `crates/core/src/db/mod.rs`
- `crates/core/src/vfs/mod.rs`
- `crates/core/src/webdav/mod.rs`
- `crates/core/src/lib.rs`
- `crates/core/Cargo.toml`
- `Cargo.toml`
- `README.md`
- `docs/VFS-Local-Provider.md`

## Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 40 passed (2 app + 14 core + 24 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed

## Security Notes

- WebDAV never binds `0.0.0.0` or LAN interfaces.
- No credentials in URLs; bearer token is sent in the `Authorization` header.
- Unauthenticated, wrong-`Host`, and browser-origin requests fail closed.
- Mount aliases and virtual paths reject traversal, encoded/double-encoded traversal, separators, control characters, and provider escape.
- Tokens are not persisted or logged.

## Known Limitations

- WebDAV server startup and local root management are wired into Tauri/UI; see `docs/Local-Root-WebDAV-Settings.md` for the current integration state.
- `storage_roots.name` conflicts surface as SQLite errors until a dedicated typed mapping is added.
- LOCK/UNLOCK and PROPPATCH are not advertised as supported.
- Provider `rename`/`write` limitations still apply (Google rename only within the same parent; Google write creates a new file rather than overwriting).
- Timeout applies to the request handler future; a long-running streaming response body is not independently timed out.
- Sync, encryption, Telegram, and cross-restart transfer resume remain unimplemented.
