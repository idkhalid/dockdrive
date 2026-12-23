# ADR-007: Native Keyring Backends

## Context

`keyring` 3.x has no default platform features. Without explicit backend features it falls back to an in-memory mock store, which loses credentials on restart.

## Decision

Enable `windows-native` for Windows Credential Manager and `sync-secret-service` with `crypto-rust` for Linux Secret Service. No plaintext or mock fallback is added.

## Consequences

- Refresh tokens persist only in the OS credential vault.
- Credentials stored by the earlier mock backend are unavailable after upgrade; affected accounts must be reconnected.
- Disconnect can remove orphaned account metadata when the vault entry is already missing.
