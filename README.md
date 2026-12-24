# Dock Drive

Dock Drive is a Tauri 2 desktop client for unified cloud storage. It combines a React desktop UI with a Rust application core, provider boundary, SQLite metadata database, and OS credential vault.

The current milestone implements the dashboard UI and a Google Drive account-connection foundation. File operations, transfers, sync, encryption, WebDAV, Telegram, and local filesystem providers are not implemented yet.

## Implemented Screens

- Overview
- Files
- Transfers
- Sync
- Accounts

## Technology

- Tauri 2
- React 19
- TypeScript
- Vite
- Tailwind CSS
- Lucide React
- Rust workspace: `crates/core` and `crates/providers`
- SQLite via `rusqlite`
- OS credential vault via `keyring`
- Google OAuth 2.0 Authorization Code + PKCE

## Requirements

- Node.js 22 or later
- npm 10 or later
- Rust stable toolchain
- Visual Studio Build Tools with the MSVC toolchain on Windows
- Microsoft Edge WebView2 Runtime on Windows

## Install

```bash
npm install
```

## Run

Run the browser preview:

```bash
npm run dev
```

Open the Vite URL displayed in the terminal, normally `http://localhost:5173`.

Run the desktop app:

```bash
npm run tauri dev
```

## Google Drive Connection

Google Drive connection is available only in the Tauri desktop app. Set the credentials for a Google OAuth **Desktop app** before starting it. For local development, copy `.env.example` to `.env` and fill the values; `npm run tauri dev` loads `.env` automatically.

```powershell
npm run tauri dev
```

PowerShell environment variables with the same names also work. `.env` is gitignored; never commit it or put real credentials in `.env.example`. The client secret is runtime configuration only; do not store it in SQLite or frontend code. Optional `DOCKDRIVE_GOOGLE_SCOPES` switches allowlisted scopes after verification without code changes; default remains `drive.file`. See [`docs/Google-Account-Connect.md`](docs/Google-Account-Connect.md).

## Verification

```bash
npm run typecheck
npm run lint
npm run build
```

Check the complete Rust workspace:

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Project Structure

```text
src/                         React user interface
src-tauri/                   Thin Tauri shell, IPC commands, capabilities
crates/core/                 Tauri-independent database and credential vault
crates/providers/            Provider contracts and Google OAuth implementation
docs/                        Implementation notes and UI reference mockup
```

## Current Scope

- In the Tauri app, Overview shows live remaining and total storage for every connected Google Drive account, or "No account connected"; Telegram and Local remain unconnected.
- In the Tauri app, Transfers shows upload/download history persisted in SQLite with progress, speed, status, filters, clear completed, and retry for failed or interrupted transfers. Local uploads/downloads/copies run through a generic persistent transfer scheduler with retry/backoff/jitter, bounded global/per-provider concurrency, cancellation, checksum validation, checkpoint resume for downloads, and startup recovery. Google Drive uploads/downloads retain resumable download checkpoints and vault-stored upload sessions (HTTP Range / resumable-session query), with expired/corrupt sessions falling back safely. Checksum capability is provider-detected with streaming SHA-256/MD5 fallback; SHA-256 is stored on job rows. Content cache is account/root-scoped with LRU quota eviction and TTL cleanup; startup removes expired/orphan transfer artifacts and stale cache entries. Sync still uses static UI data; browser preview retains mock overview/transfers data.
- In the Tauri app, Files lists Google Drive metadata for a connected account with folder navigation, breadcrumb, search, pagination, file details, folder creation, right-click Download/Rename/Delete menu, confirmed move-to-trash, image/video preview up to 50 MB, streamed uploads from the native file picker, and streamed binary downloads to the OS Downloads folder. Browser preview retains mock file data.
- Google Drive account connection uses explicit user action, system browser, PKCE S256, a loopback callback, token exchange, OS credential vault storage, SQLite metadata, and revocation on disconnect.
- Refresh tokens do not enter the frontend and are not written to SQLite.
- VFS path/identity foundation, `storage_roots` mount persistence, `VfsResolver`, the scoped LocalProvider, the GoogleDriveClient StorageProvider adapter, and the authenticated loopback WebDAV/media Range server are implemented. Settings can connect a local root, start/stop WebDAV on 127.0.0.1, show mounted roots, copy/rotate the session bearer token, and show warnings; Google accounts are mounted automatically as `gdrive-<id>` roots when credentials are available. Files has Google Drive and Local sources; Local supports browsing folders, modified timestamps, search, create folder, upload, download, duplicate, bounded image/video preview, context-menu rename/delete for files and folders, and confirmed permanent delete. Local uploads/downloads/copies run through the persistent transfer queue with retry, backoff, cancellation, and bounded concurrency. Telegram, sync execution, encryption, Google Docs export, and range-based streaming preview remain unimplemented.

Backend features must follow the architecture and security requirements in `AGENTS.md`.

## License

Private project. All rights reserved.
