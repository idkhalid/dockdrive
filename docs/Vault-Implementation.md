# Vault Implementation

## Changes

- Added a narrow `Vault` trait in `crates/core/src/vault.rs`.
- Added `KeyringVault`, backed by the OS credential vault through `keyring`.
- Added explicit errors for missing credentials, locked vault access, and unavailable vault services.
- Validated credential identifiers before using them as OS keyring account names.

## Security

- The SQLite database continues to store only credential references.
- Secrets are neither logged nor sent to the frontend.
- There is no plaintext-file fallback when the OS vault is locked or unavailable.

## Verification

- `cargo fmt --all -- --check` passed.
- `cargo check --workspace --all-targets` passed.
- `cargo test --workspace` passed: 3 unit tests.
- `cargo clippy --workspace --all-targets -- -D warnings` passed.

## Limitation

Google OAuth requires a registered desktop OAuth client ID and approved redirect configuration. It was not implemented without those required project credentials.
