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
