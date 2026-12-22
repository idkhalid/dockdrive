
## Changes

- Added the root Cargo workspace with only `crates/core`, `crates/providers`, and `src-tauri`.
- Added a minimal provider contract with explicit capabilities and validated remote paths.
- Added SQLite migration support using numbered, embedded SQL migrations.
- Added `accounts` metadata with a credential reference only; access tokens, refresh tokens, sessions, and secrets are excluded.
- Added an `audit_events` foundation table.
- Kept the Tauri shell free of privileged commands and core business logic.

## Verification

- `npm run typecheck` passed.
- `npm run lint` passed.
- `npm run build` passed.
- `cargo fmt --all -- --check` passed.
- `cargo check --workspace --all-targets` passed before removal of the unused shell dependency.
- `cargo test --workspace` passed: 2 unit tests.

## Scope

No provider adapters, credential vault, OAuth, filesystem access, WebDAV, encryption, transfer queue, sync mutations, or IPC commands were implemented.
