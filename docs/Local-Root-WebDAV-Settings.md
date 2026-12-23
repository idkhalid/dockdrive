# Local Root and WebDAV Settings Integration

## Changes

- Added SQLite migration `005_app_settings.sql` (`app_settings (key, value, updated_at)`) and `Database::get_setting`, `set_setting`, `delete_setting`, and generic `delete_account`.
- Added local root lifecycle in the Tauri shell:
  - `get_local_root_status`, `pick_local_root_folder`, `set_local_root`, `remove_local_root`.
  - Local root validates/canonicalizes the selected folder through `LocalProvider::new`, then persists `local.root_path`, a `local` account row, and a `storage_roots` row (`name = "local"`, `provider = "local"`, `remote_root = ""`).
  - Removing the local root deletes the account/root mapping and setting; files in the folder are not deleted.
- Added WebDAV runtime lifecycle in the Tauri shell:
  - `get_webdav_status`, `start_webdav`, `stop_webdav`, `rotate_webdav_token`.
  - `start_webdav` builds a fresh `VfsResolver` from `storage_roots`, mounts the local provider at its configured folder, mounts Google accounts as `gdrive-<8-char-id>` roots when OAuth env and vault credentials are available, binds loopback (`127.0.0.1`) on the requested port (default 4918), and returns URL/token/mounts/warnings.
  - Changing or removing the local root stops the running server; the user starts it again to apply the new resolver.
  - The bearer token is session-only, shown only in Settings while running, and changes on restart or rotation.
  - Skipped mounts (missing local path, locked vault, missing Google OAuth env, missing Google account) are returned as user-visible warnings without failing the server.
- Google OAuth completion now creates a storage root for the connected account; existing Google accounts are backfilled at app startup.
- Added `SettingsPage` in the React UI:
  - Local Storage: path input, native folder picker, save/change root, disconnect root with confirmation and no file deletion.
  - WebDAV Server: port input, start/stop, endpoint, masked/unmasked bearer token, copy, rotate token, mounted root chips, and warnings.
- Updated Overview Local card to show the configured root path and connected state.

## Affected Files

- `crates/core/src/db/migrations/005_app_settings.sql`
- `crates/core/src/db/mod.rs`
- `crates/core/src/webdav/mod.rs` (exposes `mounts` and `warnings` on `RunningServer`)
- `src-tauri/src/main.rs`
- `src/App.tsx`
- `README.md`
- `docs/VFS-Root-WebDAV.md`

## Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 42 passed (3 app + 15 core + 24 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed
- `npm run build`: passed (Vite production build)

## Security Notes

- WebDAV always binds `127.0.0.1` only; port `0` is rejected by the command.
- Bearer token is 256-bit OS random, not persisted, not logged, and never placed in the URL.
- WebDAV remains protected by strict `Host` validation, bearer auth, rejected `Origin`, body limit, timeout, and concurrency limit from `core::webdav`.
- Local provider is scoped to the canonical configured folder; traversal and symlink escape checks remain in `LocalProvider`.
- Local root path and WebDAV port are non-secret settings; no provider tokens or keys are written to `app_settings`.
- Removing/disconnecting a local root never deletes user files.

## Known Limitations

- Files page still browses Google Drive only; local storage is exposed via WebDAV but not yet through the unified Files UI.
- WebDAV does not auto-start on app launch and stops when the desktop app exits.
- Google mount aliases use generated `gdrive-<id>` names and are not user-customizable.
- If Google OAuth env or the OS vault is unavailable, Google mounts are skipped and reported as warnings.
- Local root changes require restarting WebDAV manually.
- `LOCK`/`UNLOCK` and `PROPPATCH` remain unadvertised.
- Telegram, sync execution, encryption, persistent transfer resume, and Google Docs export remain unimplemented.
