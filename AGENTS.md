# Dock Drive — Implementation & Agent Instructions

> **Project Name:** Dock Drive
> **Description:** Unified desktop client for Google Drive, Telegram, and local storage with encrypted transfers.
> **Document type:** Project-level `AGENTS.md`
> **Primary platforms:** Windows and Linux
> **Architecture:** Tauri 2 + Rust (`core` & `providers`) + React/TypeScript UI
> **Status:** Lean v1 architecture baseline; security rules below are hard constraints.

This file is the authoritative guide for developers and coding agents working in this repository. Read it before planning, modifying, or testing code. Security requirements are non-negotiable.

---

## 1. Mission and Product Scope

Build **Dock Drive**, an independent desktop client for unified cloud storage, file management, and encrypted transfers across Google Drive, Telegram, and local storage.

Core v1 feature areas:

- Google Drive account integration and file operations (OAuth 2.0 + PKCE).
- Telegram account integration and file operations (MTProto).
- Unified virtual filesystem (VFS) across connected providers.
- Local loopback WebDAV server exposing the VFS (also serves authenticated media streaming via HTTP `Range`).
- Background transfer queue with pause, resume, retry, checkpoints, and progress.
- Optional client-side file encryption.
- Sync engine (Copy, Mirror, Two-way) with dry-run preview and conflict detection.
- Metadata and content cache management.
- Multi-account management.
- Signed application updates (`tauri-plugin-updater`).
- Diagnostics, audit events, and automated security testing.

Deferred to post-v1 (do not build until v1 ships):

- Native OS filesystem mounting via WinFsp (Windows) and FUSE3 (Linux). In v1, loopback WebDAV serves as the primary mounting/integration endpoint.

Do not copy insecure patterns from other tools. Do not claim feature parity until each feature has working code and passing tests.

---

## 2. AI & Engineering Rules (Keep It Human, Lean, and Clean)

These rules apply strictly to all AI coding agents and contributors:

1. **No over-engineering.** Do not split code into dozens of crates, micro-modules, or unnecessary layers. Start with the simplest structure that keeps boundaries clear, and extract a new file/module only when the existing one becomes genuinely hard to read or maintain.
2. **Write like a pragmatic senior developer.** Prefer straightforward, readable code over clever abstractions. No speculative interfaces, no wrapper-over-wrapper structs, no "just in case" factories, and no unused config knobs.
3. **Flat, predictable folder structure.** Follow standard Tauri 2 conventions. Keep only the folders the project actually uses right now. Do not create empty placeholder directories for future features.
4. **Reuse mature libraries.** Never hand-roll cryptography, WebDAV XML parsing, OS keyring bindings, OAuth PKCE, or update verification when audited crates or official plugins exist.
5. **No emojis anywhere.** Do not use emojis in UI components, buttons, menus, docs, code comments, logs, error messages, test names, or commit messages. For UI visual cues, always use a proper icon library (`lucide-react`).
6. **Direct changes only.** Make the smallest coherent change needed for the task. Do not refactor unrelated code, rename unrelated symbols, or reformat the entire repository.
7. **Honest verification.** Never mark a task complete without running the relevant checks, and never claim a test passed if it was not executed.

---

## 3. Non-Negotiable Security Principles

1. **Rust owns privileged operations.** Filesystem access, provider credentials, encryption, networking, WebDAV auth, and sync mutations live in Rust.
2. **Frontend is untrusted input.** Validate all IPC arguments and re-check authorization in Rust. Hiding a UI control is not access control.
3. **Core is independent of Tauri.** Business logic and provider adapters must be testable without launching the desktop shell.
4. **One virtual filesystem.** UI, WebDAV, and media streaming must share the exact same VFS abstraction and authorization rules.
5. **Provider isolation.** Google Drive, Telegram, and local adapters must not depend on one another.
6. **No plaintext secrets at rest.** Never store access tokens, refresh tokens, Telegram sessions, passphrases, or encryption keys in plaintext files, SQLite, logs, crash reports, or frontend state.
7. **No security by obscurity.** XOR, Base64, string splitting, hardcoded keys, and obfuscation are not encryption.
8. **Safe destructive operations.** Sync and deletion require preview/dry-run and explicit confirmation. Never delete based on incomplete or stale metadata.
9. **Large-file safety.** Stream and process files in bounded chunks. Never load entire large files into memory.
10. **Explicit failure.** Never silently downgrade security, fall back to plaintext credential storage, ignore integrity failures, or suppress provider errors.
11. **No arbitrary execution.** Never expose generic shell execution or arbitrary local filesystem paths through IPC or local HTTP endpoints.
12. **Test security properties.** Every critical security rule must have automated tests wherever practical.

---

## 4. Technology Baseline (Simplified Stack)

Use these technologies unless an ADR justifies a change:

| Area                 | Baseline                                            | Notes                                                               |
| :------------------- | :-------------------------------------------------- | :------------------------------------------------------------------ |
| Desktop shell        | Tauri 2                                             | Strict capabilities, allowlist IPC, strict CSP                      |
| Application core     | Rust                                                | Async via Tokio                                                     |
| Frontend             | React + TypeScript                                  | Standard Tauri root `src/`                                          |
| Styling & Icons      | Tailwind CSS + `lucide-react`                       | No emojis in UI; use icons                                          |
| Database             | `rusqlite` (bundled)                                | Numbered SQL migrations via `include_str!`                          |
| Google Drive         | Google Drive API v3 via `reqwest`                   | OAuth 2.0 + PKCE via `oauth2` crate                                 |
| Telegram             | Maintained MTProto crate                            | Select after maintenance & API review                               |
| Local WebDAV & Media | `axum` + `dav-server`                               | Loopback-only; serves `Range` media streams                         |
| File encryption      | `age` or RustCrypto (`chacha20poly1305` + `argon2`) | Authenticated streaming chunks, no custom crypto                    |
| Credential vault     | `keyring` crate                                     | Backed by Windows Credential Manager / DPAPI & Linux Secret Service |
| Signed updates       | `tauri-plugin-updater`                              | Built-in Ed25519 (`minisign`) verification with pinned public key   |
| Security auditing    | `cargo audit`, `cargo deny`                         | Lockfile committed and pinned                                       |
| Post-v1 mount        | WinFsp (Windows), FUSE3 (Linux)                     | Deferred until WebDAV v1 is stable                                  |

### Dependency selection rules

- Prefer actively maintained crates with clear licensing and minimal transitive bloat.
- Check crate versions, advisories, and real API docs before coding; do not invent APIs.
- Commit `Cargo.lock` and pin dependencies.
- Keep platform-specific code behind narrow interfaces and `cfg` boundaries.
- Do not make `rclone` a mandatory core dependency.

---

## 5. Repository Structure

Standard Tauri 2 layout with just **two Rust crates** (`core` and `providers`). Use Rust modules (`mod` / `pub(crate)`) to enforce isolation instead of splitting into 15+ crates.

```text
dockdrive/
├── AGENTS.md
├── Cargo.toml
├── Cargo.lock
├── package.json
├── src/                      # React + TypeScript + Tailwind + lucide-react
│   ├── components/
│   ├── pages/
│   ├── lib/
│   └── main.tsx
├── src-tauri/                # Tauri 2 shell, IPC commands, capabilities, updater
│   ├── Cargo.toml
│   ├── tauri.conf.json
│   ├── capabilities/
│   └── src/
├── crates/
│   ├── core/                 # Application logic (Tauri-independent)
│   │   └── src/
│   │       ├── app.rs        # Service orchestration
│   │       ├── vfs/          # Virtual filesystem & path normalization
│   │       ├── transfer/     # Queue, chunks, checkpoints, retries
│   │       ├── sync/         # Copy, mirror, two-way, dry-run, conflicts
│   │       ├── cache/        # Metadata/content cache & eviction
│   │       ├── crypto/       # Envelope encryption & key handling
│   │       ├── vault/        # OS keyring wrapper (narrow trait)
│   │       ├── webdav/       # Loopback axum + dav-server + media Range streaming
│   │       ├── db/           # SQLite connection, migrations, queries
│   │       └── audit.rs      # Structured audit logging (no secrets)
│   └── providers/            # StorageProvider trait + isolated provider modules
│       └── src/
│           ├── lib.rs        # StorageProvider trait, capabilities, domain types
│           ├── gdrive/       # Google Drive API v3 + OAuth PKCE
│           ├── telegram/     # MTProto client & session lifecycle
│           └── local/        # Local filesystem adapter (scoped to configured root)
└── docs/
    └── decisions/            # ADRs only when an architecture decision changes
```

Only split a module into its own crate later if there is a concrete compilation, reuse, or ownership reason.

---

## 6. Architecture & Dependency Direction

```mermaid
flowchart TB
    UI["React UI (lucide-react icons)"] --> IPC["Tauri IPC Allowlist"]
    IPC --> CORE["crates/core"]

    CORE --> VAULT["vault (keyring)"]
    CORE --> DB[("SQLite (rusqlite)")]
    CORE --> CRYPTO["crypto (AEAD + Argon2id / age)"]
    CORE --> VFS["vfs (unified namespace)"]
    CORE --> TRANSFER["transfer engine"]
    CORE --> SYNC["sync engine"]
    CORE --> CACHE["cache manager"]
    CORE --> HTTP["webdav + media stream (loopback axum)"]

    HTTP --> VFS
    VFS --> TRAIT["StorageProvider trait"]
    TRANSFER --> TRAIT
    SYNC --> TRAIT

    TRAIT --> GDRIVE["providers::gdrive"]
    TRAIT --> TG["providers::telegram"]
    TRAIT --> LOCAL["providers::local"]
```

Rules:

- `src-tauri` is a thin shell: IPC validation, window/tray lifecycle, and `tauri-plugin-updater`. No business logic.
- `crates/core` depends on `crates/providers`; `providers` never depends on `core` or `src-tauri`.
- Inside `crates/providers`, `gdrive`, `telegram`, and `local` must not import one another.
- `webdav` and media streaming reuse the exact same loopback HTTP server and VFS authorization layer.

### Storage Provider Contract

Model provider capabilities explicitly. Do not emulate atomic rename, server-side copy, checksums, or range reads when a provider cannot guarantee them—return typed unsupported/capability errors instead.

```rust
#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn capabilities(&self) -> ProviderCapabilities;
    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>, ProviderError>;
    async fn stat(&self, path: &RemotePath) -> Result<Entry, ProviderError>;
    async fn read(&self, path: &RemotePath) -> Result<ReadStream, ProviderError>;
    async fn read_range(&self, path: &RemotePath, range: ByteRange) -> Result<ReadStream, ProviderError>;
    async fn write(&self, path: &RemotePath, input: WriteStream) -> Result<Entry, ProviderError>;
    async fn create_dir(&self, path: &RemotePath) -> Result<(), ProviderError>;
    async fn delete(&self, path: &RemotePath) -> Result<(), ProviderError>;
    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), ProviderError>;
}
```

---

## 7. Functional Requirements

### 7.1 Google Drive (`providers::gdrive`)

- OAuth 2.0 Authorization Code Flow with PKCE using system browser and ephemeral loopback port (`127.0.0.1:0`).
- Validate `state` and `code_verifier`; accept only one active login transaction and expected callback path.
- Do not embed a client secret in the desktop binary.
- Use least-privilege OAuth scopes (`drive.file` unless broader scope is explicitly justified and documented).
- List, stat, read, upload, download, create folder, rename/move, delete/trash, pagination, rate-limit backoff, range reads, and checksum verification where provided.
- Never log authorization codes or tokens.

### 7.2 Telegram (`providers::telegram`)

- Account auth flow, isolated per-account session lifecycle, logout, and revocation.
- Store session credentials exclusively in OS credential vault; never expose to frontend or logs.
- Upload/download with bounded chunks, file-to-message mapping, rate-limit/flood-wait handling, and clear reporting of Telegram limits.
- Default storage model: user-controlled private Telegram destination (channel/chat), with metadata mapped locally. Do not hardcode channel IDs.

### 7.3 Virtual Filesystem (`core::vfs`)

- Unified namespace across connected providers using `provider + account_id + remote_id` as identity (never filename alone).
- Consistent path normalization, permission checks, and strict rejection of path traversal (`..`, encoded/double-encoded traversal, null bytes, invalid separators, root escape).

### 7.4 Local WebDAV & Media Streaming (`core::webdav`)

- Built with `axum` + `dav-server` (no hand-rolled WebDAV XML parsing).
- Supported methods: `OPTIONS`, `PROPFIND`, `GET`, `HEAD`, `PUT`, `MKCOL`, `DELETE`, `MOVE`, `COPY`. Only advertise implemented methods.
- Bind strictly to `127.0.0.1` and/or `::1`. Never bind to `0.0.0.0` or LAN interfaces.
- Require random bearer token with at least 256 bits of entropy on every protected route. Support rotation and revocation.
- Strict `Host` header validation and DNS-rebinding defense. CORS default deny.
- Request size limits, connection limits, and timeouts.
- No credentials in URLs or logs.
- Media streaming uses this same authenticated loopback endpoint with HTTP `Range` support for seeking—no separate media server or exposed raw provider URLs.

### 7.5 Transfer Engine (`core::transfer`)

- Persistent queue with pause, resume, cancel, retry, and progress reporting.
- Bounded global and per-provider concurrency.
- Chunked streaming with checkpoint persistence, exponential backoff + jitter, and rate-limit handling.
- Validate checkpoints before resuming; never trust stale checkpoints.
- Atomic local writes (temp file then rename) and cleanup of incomplete artifacts.

### 7.6 Sync Engine (`core::sync`)

- Modes: **Copy** (no destination deletes), **Mirror** (deletes only after preview and confirmation), **Two-way** (explicit conflict policy).
- Mandatory dry-run/preview before destructive actions.
- Snapshot/version tracking and audit events for deletions.
- A failed, partial, or rate-limited listing must never be treated as an empty directory or trigger deletion.

### 7.7 Cache Manager (`core::cache`)

- Separate metadata cache and content cache with configurable quota and LRU eviction.
- No credentials in cache. Persistent cache for encrypted files stays encrypted.
- Restrictive OS permissions on cache directory and temporary files. Clean up temp files after use (acknowledge secure deletion is not guaranteed on SSDs/journaling filesystems).

### 7.8 Encryption (`core::crypto`)

- Optional per storage/root (not forced globally).
- Envelope encryption: random per-file DEK, XChaCha20-Poly1305 authenticated chunks, Argon2id passphrase KDF (calibrated and versioned). Prefer `age` or RustCrypto directly; do not invent custom cryptographic primitives.
- Store only wrapped DEK and non-secret versioned metadata with the file.
- Verify authentication tags before releasing plaintext.
- Clearly warn users before enabling encryption that lost passphrase/recovery material means unrecoverable data.

### 7.9 Account Management

- Multiple accounts per provider with isolated sessions, credentials, and transfer ownership.
- Disconnecting an account must never silently delete remote files.

### 7.10 Updates (`tauri-plugin-updater`)

- Use Tauri 2's built-in updater plugin with Ed25519 signature verification and pinned public key.
- Reject unsigned, tampered, mismatched, or downgraded releases.
- Do not execute downloaded artifacts before verification.

---

## 8. Data Model & Persistence (`core::db`)

Use SQLite (`rusqlite`, bundled) with numbered SQL migration files (`include_str!`), foreign keys enabled, parameterized queries, and transactions for multi-row updates.

Core tables:

- `accounts` — provider account identities and status (credential references only, never secrets)
- `storage_roots` — provider root and virtual-root mappings
- `entries` — file/folder metadata and provider identity (`id`, `account_id`, `provider`, `parent_id`, `remote_id`, `name`, `mime_type`, `size`, `checksum`, `modified_at`, `encryption_key_id`, `version`)
- `chunks` — chunk metadata and storage locations
- `transfers` — persistent transfer jobs and checkpoints
- `sync_jobs` / `sync_state` — sync config, snapshots, and change tracking
- `cache_entries` — cache metadata and eviction state
- `encryption_keys` — key IDs and non-secret key metadata
- `app_settings` — non-secret settings
- `audit_events` — security-relevant and destructive-operation events

---

## 9. Security Specification

### 9.1 Threat Model

Protect against: theft of DB/config/cache files, local processes probing loopback endpoints, DNS rebinding / hostile browser origins, path traversal / virtual-root escape, Telegram session theft, OAuth CSRF / callback interception, ciphertext or transfer tampering, DB/cache corruption, compromised dependencies, malicious updates/downgrades, and secret leakage via logs/temp files.

_Boundary:_ No desktop app can guarantee secrecy against malware running at the same or higher OS user privilege while unlocked. State this honestly.

### 9.2 Logging & Audit Rules

Allowed fields: timestamp, event type, operation ID, provider type, status/error category, duration, non-sensitive transfer size.

Never log: access/refresh tokens, Telegram sessions, passphrases, keys, `Authorization` headers, file contents, OAuth codes, credential-bearing URLs, or unredacted sensitive metadata.

Audit events: account connect/disconnect, file deletion, permission changes, encryption enable/disable, key rotation, and destructive sync operations.

### 9.3 Security Acceptance Criteria

| ID     | Area                | Pass Condition                                             |
| :----- | :------------------ | :--------------------------------------------------------- |
| SEC-01 | Credentials at rest | No plaintext provider secrets in DB, config, or cache      |
| SEC-02 | OAuth               | PKCE and `state` validation tested                         |
| SEC-03 | Telegram            | Session never reaches frontend or logs                     |
| SEC-04 | File encryption     | Modified or truncated ciphertext fails authentication      |
| SEC-05 | Key handling        | DEK/KEK never persisted in plaintext                       |
| SEC-06 | WebDAV exposure     | Non-loopback / LAN access rejected                         |
| SEC-07 | Path validation     | Traversal and virtual-root escape fail closed              |
| SEC-08 | IPC                 | No generic shell or arbitrary filesystem commands          |
| SEC-09 | Updates             | Unsigned, invalidly signed, or downgraded updates rejected |
| SEC-10 | Logging             | Secret scan finds no credentials in logs or bundles        |
| SEC-11 | Cache               | Persistent encrypted cache contains no plaintext           |
| SEC-12 | Recovery            | Backup and restore with recovery material tested           |
| SEC-13 | Sync safety         | Partial/failed listing cannot trigger mass deletion        |
| SEC-14 | Provider isolation  | One provider failure does not corrupt another's state      |
| SEC-15 | Transfer integrity  | Corrupt or incomplete transfer is never committed          |

---

## 10. Development Roadmap

Build in order. Do not skip security foundations to rush UI.

| Phase   | Deliverable             | Exit Criteria                                                                                         |
| :------ | :---------------------- | :---------------------------------------------------------------------------------------------------- |
| 1       | Scaffold & foundation   | Tauri 2 layout, `core` + `providers` workspace, SQLite migrations, IPC allowlist, CI (`audit`/`deny`) |
| 2       | Vault & Google OAuth    | `keyring` wrapper, explicit locked-vault errors, PKCE + `state` tested                                |
| 3       | Google Drive provider   | List, stat, CRUD, pagination, streaming, range reads                                                  |
| 4       | Telegram provider       | Auth flow, vault session storage, chunked upload/download                                             |
| 5       | Virtual filesystem      | Unified namespace, identity mapping, traversal tests                                                  |
| 6       | Transfer engine & cache | Persistent queue, resume checkpoints, integrity checks, LRU cache                                     |
| 7       | Loopback WebDAV & media | `axum` + `dav-server`, 256-bit bearer auth, `Host` check, `Range` playback                            |
| 8       | Client-side encryption  | Optional per-root encryption, authenticated chunks, recovery test                                     |
| 9       | Sync engine             | Copy, mirror, two-way, dry-run preview, conflict & partial-listing safety                             |
| 10      | Updater & hardening     | `tauri-plugin-updater` signature tests, full security test suite                                      |
| Post-v1 | Native OS mount         | WinFsp (Windows) and FUSE3 (Linux) over the same VFS                                                  |

---

## 11. Verification & Reporting

Run relevant checks before finishing a task.

For Rust changes:

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo audit
cargo deny check
```

For frontend changes, inspect `package.json` first and run the configured typecheck, lint, and build scripts.

Report briefly when done:

1. What changed.
2. Files affected.
3. Commands/tests executed and actual results.
4. Security implications.
5. Known limitations or next steps.

---

## 12. Change Control (ADRs)

Any change to the following requires a short ADR in `docs/decisions/`:

- Credential storage mechanism or fallback behavior.
- OAuth scopes or authentication flow.
- Telegram session storage model.
- Encryption format, algorithm, KDF, or key hierarchy.
- WebDAV binding, auth, or `Host`/CORS policy.
- Tauri capabilities or IPC allowlist.
- Sync deletion/conflict policy.
- Update trust roots or signature verification.

Security requirements may be tightened without an ADR. They must not be weakened silently.

### Baseline ADRs

- **ADR-001 (Optional Encryption):** Per-root opt-in encryption to preserve native interoperability where needed, with clear loss-of-recovery warnings.
- **ADR-002 (Telegram Storage Model):** Map uploaded payloads to messages in a user-controlled private destination with local metadata mapping; verify current crate limits and Telegram policies before implementation.
- **ADR-003 (Defer Native Mounts):** v1 ships with authenticated loopback WebDAV. Native WinFsp/FUSE3 mounting moves to post-v1 to avoid driver complexity before core storage and sync stabilize.
- **ADR-004 (Platform Priority):** Windows first for development and acceptance testing; Linux remains a required target behind clean `cfg` boundaries.
- **ADR-005 (Explicit Provider Capabilities):** Expose real capabilities; return typed unsupported errors rather than faking guarantees.
- **ADR-006 (Lean Workspace):** Use two Rust crates (`core`, `providers`) with module-level isolation and mature dependencies (`keyring`, `rusqlite`, `axum` + `dav-server`, `tauri-plugin-updater`, `lucide-react`) instead of 17 micro-crates and custom low-level reimplementations.
