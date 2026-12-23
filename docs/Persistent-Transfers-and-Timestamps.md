# Persistent Transfer Resume and Modified Timestamps

## Changes

### Persistent transfer resume

- Google Drive downloads now use app-data partial checkpoints (`partials/<transfer-id>.part`):
  - New downloads write into the partial file, sync, then finalize atomically into Downloads with unique destination naming.
  - Failed/cancelled/interrupted downloads keep the partial file.
  - Retry reuses the same transfer record, checks actual checkpoint length, and resumes with HTTP `Range` (`download_file_range`).
  - If the remote file size changed, retry removes the stale partial and restarts from zero with the new total.
  - Completed partials are finalized via rename, or copy+rename fallback across volumes, then removed.
- Google Drive uploads persist the resumable session URL only in the OS credential vault (`upload:<transfer-id>`):
  - New uploads create a session, store it in the vault, then upload.
  - Retry queries the session with `Content-Range: bytes */<size>`; `308` resumes from the server offset, `200/201` finalizes, `404/410` creates a fresh session.
  - Partial uploads send remaining bytes with `Content-Range: bytes <offset>-<end>/<size>` and absolute progress.
  - Upload session URLs are validated to be HTTPS on `www.googleapis.com` under `/upload/drive/` before use.
  - Successful completion removes the vault entry.
  - If the local file size changed since the original transfer, retry discards the stored session and restarts upload.
- `clear_finished_transfers` also removes finished transfer artifacts: vault upload sessions and app-data download partials.
- `TransferStart` and persisted rows now seed progress from actual checkpoints; UI text reflects checkpoint-aware retry.
- `core::transfer` additions: `partial_path`, `resume_offset`, `finalize_partial_download` with tests.

### Modified timestamps

- `StorageProvider::Entry` now exposes `modified_at: Option<u64>` (Unix seconds).
- `LocalProvider` populates timestamps from filesystem metadata for stat/list.
- `GoogleDriveClient` parses RFC3339 `modifiedTime` into epoch seconds (no new dependency).
- WebDAV metadata uses the entry timestamp instead of fixed epoch.
- Local Files UI shows modified timestamps in the table and details panel via `formatEpoch`.

## Affected Files

- `crates/providers/src/lib.rs`
- `crates/providers/src/local/mod.rs`
- `crates/providers/src/gdrive/api.rs`
- `crates/providers/src/gdrive/provider.rs`
- `crates/core/src/transfer.rs`
- `crates/core/src/webdav/mod.rs`
- `src-tauri/src/main.rs`
- `src/App.tsx`
- `README.md`
- `docs/Google-Drive-Provider.md`
- `docs/VFS-Root-WebDAV.md`
- `docs/Local-Files-Browser.md`

## Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 49 passed (4 app + 17 core + 28 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed
- `npm run build`: passed

## Security and Integrity

- Resumable upload session URLs are credentials: stored only in the OS keyring vault, never in SQLite, frontend state, URLs, or logs.
- Upload session URLs from the vault are revalidated against Google HTTPS host/path before network use to prevent SSRF if vault data is tampered.
- Download checkpoints are confined to app data under a validated transfer identifier; no user-supplied path.
- Download resume requires HTTP `206` and matching `Content-Range` start/total; size mismatches fail integrity and discard the stale partial.
- Final downloads keep atomic temp/partial finalize and never overwrite existing Downloads files.
- Upload resume uses server-authoritative offset; local size changes discard the old session.
- No checksum beyond byte-size/content-length validation yet.

## Known Limitations

- Resume requires pressing Retry after restart; interrupted transfers are not auto-resumed at launch.
- Local file operations still do not create transfer history rows or use the persistent queue.
- Google Drive upload resume depends on Google session expiry; expired sessions restart from zero.
- Same-size remote content changes are not detected (no checksum verification beyond size/content-length).
- Clear completed history is the explicit cleanup path for abandoned partials/vault sessions.
- Sync, encryption, Telegram, and Google Docs export remain unimplemented.
