# ADR-008: Configurable Google OAuth Scopes

## Context

`drive.file` only exposes files created or opened by DockDrive. Showing existing Drive files requires a broader Google OAuth scope and Google verification. Hardcoding a scope change would require a code change after verification.

## Decision

Allow an explicit allowlist of scopes through the runtime environment variable `DOCKDRIVE_GOOGLE_SCOPES`. The default remains `drive.file` with `openid` and `email` automatically included. The frontend cannot change scopes.

Allowed scopes:

- `https://www.googleapis.com/auth/drive.file`
- `https://www.googleapis.com/auth/drive.readonly`
- `https://www.googleapis.com/auth/drive`
- `openid`
- `email`

## Consequences

- Switching to `drive.readonly` or `drive` after Google verification requires only updating the environment and reconnecting accounts.
- Google Cloud Console consent-screen Data Access must also include the configured scopes.
- Existing accounts must disconnect and reconnect to obtain a refresh token with the new scopes.
- The default remains least-privilege; broader scopes are explicit local configuration.
