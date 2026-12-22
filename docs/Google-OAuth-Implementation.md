# Google OAuth Implementation

## Changes

- Added a Google OAuth authorization-code flow with PKCE S256.
- Uses the desktop OAuth client ID supplied during implementation.
- Uses `drive.file`, the least-privilege Google Drive scope.
- Binds one ephemeral callback listener to `127.0.0.1`.
- Permits one active transaction and validates callback host, port, path, unique parameters, and state.

## Security

- No client secret is embedded.
- Authorization codes, state values, and PKCE verifiers are not logged.
- The listener binds only to IPv4 loopback.
- Callback state is single-use because validation consumes the active transaction.

## Verification

- `cargo fmt --all -- --check` passed.
- `cargo check --workspace --all-targets` passed.
- `cargo test --workspace` passed: 8 unit tests.
- `cargo clippy --workspace --all-targets -- -D warnings` passed.

## Remaining Work

The flow is not exposed through Tauri IPC. Token exchange, vault storage, account registration, and UI account connection remain unimplemented.
