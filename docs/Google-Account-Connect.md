# Google Account Connection

## Configuration

Set the Google Desktop OAuth client ID before launching the Tauri app:

```powershell
$env:DOCKDRIVE_GOOGLE_CLIENT_ID = "your-client-id.apps.googleusercontent.com"
$env:DOCKDRIVE_GOOGLE_CLIENT_SECRET = "client-secret-from-downloaded-desktop-oauth-json"
npm run tauri dev
```

Use a Google OAuth **Desktop app** client. The client secret is read only from the runtime environment, never embedded, logged, or stored. Google requires it for this configured client.

## Scopes

The default is least-privilege `drive.file`, which only exposes files created or opened by DockDrive. Configure scopes without code changes through `DOCKDRIVE_GOOGLE_SCOPES`; `openid` and `email` are added automatically.

Default:

```powershell
$env:DOCKDRIVE_GOOGLE_SCOPES = "https://www.googleapis.com/auth/drive.file"
```

Show existing Drive files and keep app-created write access:

```powershell
$env:DOCKDRIVE_GOOGLE_SCOPES = "https://www.googleapis.com/auth/drive.file,https://www.googleapis.com/auth/drive.readonly"
```

Full Drive access:

```powershell
$env:DOCKDRIVE_GOOGLE_SCOPES = "https://www.googleapis.com/auth/drive"
```

After changing scopes:

- Add the same scopes under Google Cloud Console OAuth consent screen Data Access.
- Complete Google verification first if required for the broader scope.
- Disconnect existing accounts in DockDrive, then Add Account again to re-consent.

Only the allowlisted scopes above are accepted. The frontend cannot change scopes.

## Flow

- The Accounts screen does not start OAuth automatically.
- Selecting **Add Account** opens the system browser.
- Rust creates PKCE S256 and an ephemeral `127.0.0.1` callback listener.
- Rust validates state, exchanges the authorization code, and retrieves the Google account identity.
- Refresh tokens are stored only in the OS credential vault.
- SQLite stores account metadata and a credential reference only.
- Disconnect revokes the Google refresh token, removes the vault credential, then removes local metadata.

## Limits

- Browser preview cannot connect accounts; use `npm run tauri dev`.
- Failed revocation returns an error and does not remove the account metadata.
