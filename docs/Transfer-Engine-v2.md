# Transfer Engine v2

## Implementation Sequence

1. Transfer domain, job model, state machine
2. Persistent queue and startup recovery
3. Retry, exponential backoff, jitter, bounded concurrency
4. Local upload/download/copy integration
5. Checksum capability and validation
6. Cache manager with quota/LRU
7. TTL cleanup and orphan session recovery
8. Integration and regression tests

## Commit 1: Transfer Domain, Job Model, State Machine

### Changes

- Added `core::transfer::job` module and re-exported its public types from `core::transfer`.
- Added `TransferOperation` (`upload`, `download`, `copy`) with stable string parsing.
- Added `TransferStatus` (`queued`, `running`, `paused`, `completed`, `failed`, `cancelled`, `interrupted`) with DB/UI-compatible strings; `failed` serializes as `error`.
- Added an explicit transition table and `TransferStatus::transition` returning a typed `TransferStateError` for invalid transitions.
- Added `TransferLocation` for local files, Downloads destinations, and provider endpoints (`provider + account_id + RemotePath`).
- Added `TransferJob` with validated endpoints per operation, progress/error/attempt fields, and `TransferCheckpoint` holding only non-secret references (partial path and vault session key).
- Added `TransferJob::new`, `transition`, `apply_progress`, and `retry_ready`.
- Added unit tests for the complete transition matrix, string round-trips, endpoint validation per operation, identifier/name rejection, progress completion, and terminal-state enforcement.

### Compatibility

- Existing transfer helpers (`save_download`, `save_download_async`, `partial_path`, `resume_offset`, `finalize_partial_download`, `sanitize_file_name`) remain unchanged.
- No `StorageProvider` API change in this commit.
- No Tauri behavior change yet; existing in-memory transfer code remains operational until queue migration lands.

### Verification

- `cargo fmt --all -- --check`
- `cargo test -p dockdrive-core transfer`
- Workspace checks recorded after each commit.

### Known Limitations After Commit 1

- Job model is not yet persisted in SQLite.
- Existing Tauri upload/download paths do not use `TransferJob` yet.
- Retry/backoff/concurrency limits, local queue integration, checksum validation, cache, and cleanup are pending commits 2-8.

## Commit 2: Persistent Queue and Startup Recovery

### Changes

- Added migration `006_transfer_jobs.sql` extending `transfers` with generic operation/endpoint/checkpoint/attempt columns while preserving legacy Google UI columns.
- Added `Database::save_transfer_job`, `transfer_job`, `transfer_jobs`, and `recover_transfer_jobs`.
- Endpoint locations are persisted as versioned JSON with typed validation on load; provider paths are re-parsed through `RemotePath`.
- Session references store only the non-secret vault key (`session_key`), never the session URI.
- Startup recovery transitions persisted `running`/`paused` jobs to `interrupted` through the state machine, preserves checkpoints, sets an explicit interruption error when missing, and leaves `queued` jobs queued.
- `clear_finished_transfers` preserves `queued` jobs in SQLite and Tauri cleanup; finished generic jobs are still cleanable.
- Tauri startup calls `recover_transfer_jobs` before legacy interrupt handling; transfer events map `queued` explicitly; Transfers UI recognizes queued state.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 54 passed (4 app + 22 core + 28 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed
- `npm run build`: passed

### Known Limitations After Commit 2

- Generic jobs are persisted and recovered, but Tauri Google/local transfer execution still uses the existing legacy paths until commits 3-5.
- No scheduler/auto-start queue processing yet; queued/interrupted jobs remain pending until commit 3.
- Copy direction is stored as `copy`; legacy Transfers UI direction rendering for copy will be updated with local queue integration.

## Commit 3: Retry, Backoff, Jitter, Bounded Concurrency

### Changes

- Added `core::transfer::scheduler` and re-exported scheduler types from `core::transfer`.
- Added `CancelToken` with race-safe cancellation and async waiters.
- Added `RetryPolicy` with exponential backoff, capped max delay, and full jitter (`Jitter` trait, `RandomJitter`, deterministic `FixedJitter` for tests).
- Added `ConcurrencyLimits` and `ConcurrencyGate` with global and per-provider semaphores; acquisition is cancellable and permits release on drop.
- Added `TransferJobStore` persistence trait and `NoopJobStore`.
- Added `TransferScheduler::run`:
  - Normalizes retryable terminal states through the state machine.
  - Enforces global/per-provider limits per attempt.
  - Persists state transitions and attempt counts through the store.
  - Handles retryable failures with bounded attempts and backoff, permanent failures without retry, and cancellation during waiting/backoff/execution.
  - Provides `JobControl` cancellation, progress reporting, persisted progress throttling, and persistence-error propagation.
- Added unit tests for backoff/jitter/cap, retry exhaustion, permanent failure, cancellation, progress persistence, active-job rejection, and global/per-provider concurrency bounds.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 62 passed (4 app + 30 core + 28 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed

### Known Limitations After Commit 3

- Scheduler is not yet wired into Tauri transfer commands; local upload/download/copy integration is Commit 4.
- Backoff delay is not persisted as a next-attempt timestamp; a crash during backoff leaves the job Failed and manually retryable.
- Google Drive legacy upload/download flows still use their existing orchestration until they are migrated to the generic engine.
- Checksum, cache, TTL cleanup, and end-to-end local integration remain pending.

## Commit 4: Local Upload, Download, Copy Integration

### Changes

- Extended scheduler `JobControl` with immediate-persisted `set_checkpoint` and `set_destination`, plus `TransferJobObserver` notifications for persisted and progress state.
- Added `core::transfer::executor::execute_job`:
  - Upload: local file source -> provider destination via bounded `ProgressReader`, cancellation checks, progress reporting, provider error classification.
  - Download: provider source -> Downloads destination with validated partial checkpoint resume (`resume_offset`), range reads when supported, cancellation checks, atomic finalize, actual destination name persisted, checkpoint cleared on completion.
  - Copy: provider source -> provider destination streaming through `ProgressReader`, cancellation/progress, typed failures.
- Added `copy_local_file` Tauri command that duplicates a local file in place with a unique `(copy)` name through the transfer engine.
- Refactored `upload_local_file`, `download_local_file`, and `copy_local_file` to create persisted `TransferJob`s and execute through `TransferScheduler` + `DatabaseJobStore` + Tauri observer.
- Added job cancellation registry; `cancel_transfer` cancels generic jobs first, then falls back to legacy Google gates.
- `retry_transfer` supports generic local jobs through the scheduler; startup auto-resumes queued/interrupted local jobs with bounded concurrency.
- Startup scheduler configured with retry policy (3 attempts, 1s base, 30s cap, random jitter) and limits (global 4, per-provider 2).
- Transfers UI now recognizes `copy` direction and `Copies` tab, displays Local provider events, and hides pause/resume for Local jobs while keeping Cancel; Local Files adds Duplicate action in details and context menu.
- Existing Google Drive upload/download orchestration remains intact and untouched in this commit.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 64 passed (4 app + 32 core + 28 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed
- `npm run build`: passed

### Known Limitations After Commit 4

- Google Drive legacy upload/download orchestration still runs through its existing paths; migrating Google Drive to the generic engine remains.
- Local downloads resume from validated partial checkpoints; local uploads/copies restart from zero on retry.
- Local jobs support cancellation but not pause/resume yet.
- Checksum validation (Commit 5), cache manager (Commit 6), TTL/orphan cleanup (Commit 7), and full integration/regression tests (Commit 8) remain.

## Commit 5: Checksum Capability and Validation

### Changes

- Added `dockdrive_providers::Checksum` and default `StorageProvider::checksum` method (API-compatible; default returns `None`).
- `LocalProvider`: `capabilities.checksums = true`; implements streaming SHA-256 checksums; test verifies known hash.
- `GoogleDriveClient`: `md5Checksum` now requested in Drive fields and exposed through `checksum()` for binary files; capability flagged true; Google Docs/folders return `None`.
- Added `core::transfer::checksum` with `ContentHasher` computing streaming SHA-256 + MD5, `ContentChecksums::verify`, and typed `ChecksumError`.
- Extended `TransferJob` with `checksum: Option<Checksum>`; migration `007_transfer_checksums.sql` adds `checksum_algorithm`/`checksum_value`; DB round-trip persists checksum.
- Scheduler `JobControl::set_checksum` persists and notifies observers.
- Executor:
  - Upload/copy hash streamed bytes via `ProgressReader`; download hashes chunks and re-hashes existing partial bytes on resume.
  - Provider capability detection: when `capabilities.checksums` is true and `checksum()` returns a value, expected checksum is verified against streamed hashes (SHA-256 or MD5); unsupported algorithms/mismatches fail permanently; providers without checksum support fall back to computed streaming SHA-256 stored on the job.
  - Download checksum mismatch removes stale partial before failing.
- Tests cover checksum normalization, known SHA-256/MD5 vectors, mismatch/unsupported errors, DB checksum round-trip, executor checksum assertions including resumed download.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 67 passed (4 app + 34 core + 29 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed

### Known Limitations After Commit 5

- Google Drive checksum verification is validated only through unit/API shape tests here; live network behavior depends on Drive returning `md5Checksum` (Google Docs and some files have no checksum and fall back to streamed SHA-256).
- Cache manager (Commit 6), TTL/orphan cleanup (Commit 7), and integration/regression tests (Commit 8) remain.

## Commit 6: Cache Manager with Quota and LRU

### Changes

- Added migration `008_cache_entries.sql` with account/root-scoped unique cache rows, size, last-accessed and LRU index.
- Added `Database` cache methods: `upsert_cache_entry`, `cache_entry`, `touch_cache_entry`, `delete_cache_entry`, `cache_entries_by_lru`, `cache_total_bytes`, plus `CacheEntry` type.
- Added `core::cache` with:
  - `CacheScope` (`provider + account_id + root_id`) validation.
  - `CacheKind` (`metadata` / `content`).
  - `CacheManager` with configurable quota (default 256 MiB), root creation, SHA-256 hashed scope/key paths, atomic temp-file writes, restrictive Unix permissions (0700 dirs/0600 files), DB upsert, LRU touch, and quota eviction.
  - Oversized entries are not cached; missing/corrupt entries remove their DB row; temp files are removed on failure.
- Wired cache into Tauri `AppState` using `app_data/cache` and 256 MiB quota; `preview_local_file` now checks/stores content cache keyed by provider/account/root and path+size+modified time. Cache failures do not block preview.
- Unit tests cover account/root isolation, LRU eviction with forced access ordering, oversized rejection, temp-file cleanup, metadata/content separation, and missing-file cleanup.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 70 passed (4 app + 37 core + 29 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed
- `npm run build`: passed

### Known Limitations After Commit 6

- Metadata cache API exists and is tested but local folder listing is not yet cached (avoids stale listing invalidation complexity).
- Quota is a compile-time default (256 MiB), not user-configurable in Settings yet.
- Windows restrictive permissions are best-effort (Unix modes applied; no Windows ACL hardening yet).
- Cache content is plaintext until encryption work lands; encrypted payloads must never be cached decrypted later.
- TTL cleanup/orphan recovery (Commit 7) and final integration/regression tests (Commit 8) remain.

## Commit 7: TTL Cleanup and Orphan Session Recovery

### Changes

- Added migration `009_transfer_artifacts.sql` (`transfer_artifacts` keyed by transfer_id + kind with reference/updated_at) and `Database` methods `upsert_transfer_artifact`, `delete_transfer_artifact`, `transfer_artifacts`, plus `TransferArtifact`.
- Added `core::transfer::cleanup`:
  - `CleanupPolicy` (default 7-day TTL), `CleanupReport`, `CleanupError`.
  - `cleanup_transfer_artifacts` removes vault-backed session artifacts that are orphaned (no transfer row), completed, or terminal and older than TTL; keeps active jobs and fresh retryable artifacts; clears artifact rows only after successful vault removal; reports skipped sessions when vault is unavailable.
  - Scans partial directory for `<transfer-id>.part`: keeps active/fresh retryable checkpoints, removes orphan, completed, and expired terminal partials.
- Added `CacheManager::cleanup_stale` (TTL for cache entries/files based on last_accessed) with test.
- Google upload flow now registers `upload_session` artifacts in SQLite immediately after vault storage, removes artifact on completion, and rolls back the vault entry if artifact registration fails.
- Clear-finished cleanup deletes artifact rows along with vault/partial artifacts.
- Startup runs transfer artifact cleanup and 30-day cache TTL cleanup (best effort) after recovering jobs.
- Unit tests cover orphan/expired/completed/active artifact cleanup, partial cleanup, vault skipped/failure behavior (via fake vault), and stale cache cleanup.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 72 passed (4 app + 39 core + 29 providers), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed

### Known Limitations After Commit 7

- Cleanup is startup-time only; no periodic background timer yet.
- Vault sessions created before the artifact table existed are not enumerated by keyring and rely on transfer-row/legacy cleanup paths.
- Cleanup failures during startup are best-effort and not surfaced in UI.
- Final integration/regression tests (Commit 8) remain.

## Commit 8: Integration Tests and Regression Tests

### Changes

- Added `crates/core/tests/transfer_engine_integration.rs` using only public crate APIs and a real SQLite file:
  - Interrupted download persisted as `running`, recovered after DB reopen with checkpoint preserved, resumed via HTTP Range against `LocalProvider`, checksum verified, destination finalized, final state persisted.
  - Local upload and copy through scheduler + persistent `Database` store, verifying completed states, streamed SHA-256 checksums, and persisted job rows.
  - Cache entries persist across DB reopen and stale cache TTL cleanup removes old entries/files.
- Added `crates/providers/tests/provider_contract.rs` regression test proving a provider implementing only the existing required methods still compiles and gets the default `checksum() -> Ok(None)` and default capabilities.
- Added a Tauri regression test for transfer event mapping of local `copy` + `queued` rows and legacy Google rows.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 77 passed (5 app + 39 core unit + 3 core integration + 29 providers unit + 1 provider integration), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed
- `npm run build`: passed

### Remaining Limitations After Step 1 (Commits 1-8)

- Google Drive upload/download still uses legacy Tauri orchestration rather than the generic `TransferJob` engine; local transfers are fully migrated.
- Local uploads/copies restart from zero on retry; local download resume is checkpointed.
- Local jobs support cancellation but not pause/resume; Google jobs keep in-session pause/resume.
- Metadata cache API exists but folder listings/preview metadata are not cached yet; only local preview content is cached.
- Cache quota is fixed (256 MiB) and content is plaintext until encryption lands; TLS/OS permissions are the only at-rest protections.
- Windows cache permissions are best-effort; Unix modes 0700/0600 are applied.
- Cleanup runs only at startup and is best-effort; vault sessions created before artifact tracking rely on legacy cleanup.
- Live Google Drive checksum behavior depends on Drive returning `md5Checksum`; no live integration test was run.
- Backoff next-attempt time is not persisted; crash during backoff leaves a retryable Failed job.

## Step 1.1 (1): Persisted Retry Schedule

### Changes

- Added migration `010_transfer_next_attempt.sql` (`transfers.next_attempt_at` epoch milliseconds).
- Added `TransferJob.next_attempt_at`; DB job save/load round-trips the retry timestamp.
- Scheduler computes retry delay before persisting Failed state, stores `next_attempt_at`, and clears it on Queued/Running/Completed/Failed-terminal/Cancelled transitions.
- Scheduler startup waits until persisted `next_attempt_at` before retrying (cancellable), so exponential backoff survives restart.
- Tauri startup auto-resume now includes local Failed jobs that still have attempts remaining and a persisted retry timestamp.
- Tests: persisted retry timestamp is respected after restart; existing retry/backoff/cancellation tests updated.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 78 passed (5 app + 40 core unit + 3 core integration + 29 providers unit + 1 provider integration), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed

### Known Limitations

- Retry timestamp is stored as wall-clock milliseconds; clock changes can affect wait duration.
- Only local jobs are auto-resumed at startup until Google Drive jobs are migrated to the generic engine.

## Step 1.1 (3): Resumable Local Upload and Copy

### Changes

- Upload and copy now stage bytes into a checkpoint partial file under the transfer checkpoint directory instead of streaming straight to the provider.
- Existing partial checkpoints are validated against source size and range capability, hashed, and resumed by appending remaining bytes.
- Completed staging is streamed to the provider, provider checksums are verified, and the partial is removed only after success.
- Source changes during staging discard the checkpoint and return a retryable error; copy re-verifies the source checksum after staging.
- Tests: local upload and copy resume from pre-populated staging checkpoints and clean up partials.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 79 passed (5 app + 41 core unit + 3 core integration + 29 providers unit + 1 provider integration), 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed

### Known Limitations

- Local upload/copy now performs an extra staging write and read; acceptable for resumability but slower for very large local copies.
- Staging partials are still cleaned by the existing TTL cleanup when abandoned.

## Step 1.1 (2): Google Drive on Generic Transfer Engine

### Changes

- `upload_google_file` and `download_google_file` now create persistent `TransferJob` rows and run through `TransferScheduler` (state machine, attempts, retry/backoff, cancellation, startup recovery).
- Google uploads keep resumable session URLs in the OS vault under `upload:<transfer_id>`, register transfer artifacts, query existing sessions on retry, resume at the server offset, and restore the MD5 checksum reported by Drive.
- Google downloads keep partial checkpoints under the app data `partials` directory, resume with HTTP Range, finalize through the existing atomic download helper, and keep the pause/resume gate behavior.
- `retry_transfer` routes generic Google jobs back through the Google engine; startup auto-resume includes Google jobs; cancellation cancels both the gate and job token.
- Legacy Google transfer rows still fall back to the existing legacy retry path.
- Provider path fields hold the Drive folder/file identifier for these jobs (opaque provider reference), not a display path.

### Verification

- `cargo fmt --all -- --check`: passed
- `cargo check --workspace --all-targets`: passed
- `cargo test --workspace`: 79 passed, 0 failed
- `cargo clippy --workspace --all-targets -- -D warnings`: passed
- `npm run typecheck`: passed
- `npm run lint`: passed

### Follow-up Fixes

- Local jobs now support pause/resume through `PauseToken` and `TransferScheduler::run_with_pause`; executor loops wait on the pause token while cancellation and pause resume cleanly. UI now exposes Pause/Resume for local jobs too.
- Generic scheduler events compute `speed_bps` in `TauriJobObserver` from progress deltas.
- Google copy is supported by `GoogleDriveClient::copy_file` and the Google scheduler executor; a `copy_google_file` command and Google file context-menu action were added.
- All workspace tests pass: 81 passed (5 app + 42 core unit + 3 core integration + 30 providers unit + 1 provider integration), 0 failed.

### Known Limitations

- Google live network tests were not run here because no live OAuth credentials are available; validation covers compile, unit, integration, and static checks.
- Google jobs use a Google-specific scheduler executor (still sharing scheduler, DB, retries, checkpoints, cancellation, and pause tokens) rather than the generic staging executor, to preserve resumable upload sessions and Drive IDs.
