use dockdrive_core::{
    db::{Account, Database},
    vault::{KeyringVault, SecretId, Vault},
};
use dockdrive_providers::gdrive::{
    api::{FilePage, GoogleDriveClient},
    oauth::{revoke_refresh_token, GoogleOAuthFlow},
};
use std::{
    env, fs,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use uuid::Uuid;

struct AppState {
    database: Arc<Mutex<Database>>,
}

#[derive(serde::Serialize)]
struct AccountResponse {
    id: String,
    email: String,
    status: String,
}

#[derive(Clone, serde::Serialize)]
struct ConnectResult {
    status: &'static str,
    message: String,
}

#[derive(serde::Serialize)]
struct DriveFileResponse {
    id: String,
    name: String,
    mime_type: String,
    size: Option<u64>,
    modified_time: Option<String>,
}

#[derive(serde::Serialize)]
struct FilePageResponse {
    next_page_token: Option<String>,
    files: Vec<DriveFileResponse>,
}

#[tauri::command]
async fn list_google_folder(
    state: State<'_, AppState>,
    account_id: String,
    folder_id: Option<String>,
    page_token: Option<String>,
) -> Result<FilePageResponse, String> {
    let reference = state
        .database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?
        .google_credential_reference(&account_id)
        .map_err(|_| "Account database is unavailable".to_owned())?
        .ok_or_else(|| "Account was not found".to_owned())?;
    let secret_id = SecretId::parse(reference)
        .map_err(|_| "Stored credential reference is invalid".to_owned())?;
    let refresh_token = KeyringVault
        .load(&secret_id)
        .map_err(|_| "Credential vault is locked or unavailable".to_owned())?;
    let client_id = env::var("DOCKDRIVE_GOOGLE_CLIENT_ID")
        .map_err(|_| "Google OAuth is not configured".to_owned())?;
    let client_secret = env::var("DOCKDRIVE_GOOGLE_CLIENT_SECRET").ok();
    let page = GoogleDriveClient::new(client_id, client_secret, refresh_token)
        .list_folder(folder_id.as_deref(), page_token.as_deref())
        .map_err(|_| "Google Drive listing failed".to_owned())?;
    Ok(file_page_response(page))
}

fn file_page_response(page: FilePage) -> FilePageResponse {
    FilePageResponse {
        next_page_token: page.next_page_token,
        files: page
            .files
            .into_iter()
            .map(|file| DriveFileResponse {
                id: file.id,
                name: file.name,
                mime_type: file.mime_type,
                size: file.size,
                modified_time: file.modified_time,
            })
            .collect(),
    }
}

#[tauri::command]
fn list_google_accounts(state: State<'_, AppState>) -> Result<Vec<AccountResponse>, String> {
    state
        .database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?
        .google_accounts()
        .map_err(|_| "Account database is unavailable".to_owned())
        .map(|accounts| accounts.into_iter().map(account_response).collect())
}

#[tauri::command]
fn connect_google_drive(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let client_id = env::var("DOCKDRIVE_GOOGLE_CLIENT_ID").map_err(|_| "Google OAuth is not configured. Set DOCKDRIVE_GOOGLE_CLIENT_ID before starting Dock Drive.".to_owned())?;
    let client_secret = env::var("DOCKDRIVE_GOOGLE_CLIENT_SECRET").ok();
    let mut flow = GoogleOAuthFlow::new(client_id, client_secret)
        .map_err(|_| "Google OAuth configuration is invalid".to_owned())?;
    let authorization_url = flow
        .begin()
        .map_err(|_| "Google authorization could not be started".to_owned())?
        .authorization_url()
        .to_string();
    app.opener()
        .open_url(authorization_url, None::<&str>)
        .map_err(|_| "System browser could not be opened".to_owned())?;
    let database = Arc::clone(&state.database);
    std::thread::spawn(move || {
        let event = match complete_google_connect(flow, database) {
            Ok(()) => ConnectResult {
                status: "connected",
                message: "Google Drive account connected.".to_owned(),
            },
            Err(message) => ConnectResult {
                status: "error",
                message,
            },
        };
        let _ = app.emit("google-connect-result", event);
    });
    Ok(())
}

#[tauri::command]
fn disconnect_google_drive(state: State<'_, AppState>, account_id: String) -> Result<(), String> {
    let database = state
        .database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?;
    let reference = database
        .google_credential_reference(&account_id)
        .map_err(|_| "Account database is unavailable".to_owned())?
        .ok_or_else(|| "Account was not found".to_owned())?;
    let vault = KeyringVault;
    let secret_id = SecretId::parse(reference)
        .map_err(|_| "Stored credential reference is invalid".to_owned())?;
    let refresh_token = vault
        .load(&secret_id)
        .map_err(|_| "Credential vault is locked or unavailable".to_owned())?;
    revoke_refresh_token(&refresh_token)
        .map_err(|_| "Google token revocation failed. Account remains connected.".to_owned())?;
    vault
        .remove(&secret_id)
        .map_err(|_| "Google token was revoked but credential cleanup failed".to_owned())?;
    database
        .delete_google_account(&account_id)
        .map_err(|_| "Account removal failed".to_owned())
}

fn complete_google_connect(
    mut flow: GoogleOAuthFlow,
    database: Arc<Mutex<Database>>,
) -> Result<(), String> {
    let credentials = flow
        .receive_and_exchange()
        .map_err(|error| format!("Google authorization failed: {error}"))?;
    GoogleDriveClient::validate_access(&credentials.access_token)
        .map_err(|_| "Google Drive account validation failed".to_owned())?;
    let account_id = Uuid::new_v4().to_string();
    let reference = format!("google:{account_id}");
    let secret_id = SecretId::parse(reference.clone())
        .map_err(|_| "Credential reference could not be created".to_owned())?;
    let vault = KeyringVault;
    vault
        .store(&secret_id, &credentials.refresh_token)
        .map_err(|_| "Credential vault is locked or unavailable".to_owned())?;
    let result = database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?
        .save_google_account(
            &account_id,
            &credentials.provider_account_id,
            &reference,
            &credentials.email,
        );
    if result.is_err() {
        let _ = vault.remove(&secret_id);
        return Err("Account persistence failed".to_owned());
    }
    Ok(())
}

fn account_response(account: Account) -> AccountResponse {
    AccountResponse {
        id: account.id,
        email: account.email,
        status: account.status,
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            fs::create_dir_all(&data_dir)?;
            let database = Database::open(&data_dir.join("dockdrive.sqlite3"))?;
            app.manage(AppState {
                database: Arc::new(Mutex::new(database)),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_google_accounts,
            list_google_folder,
            connect_google_drive,
            disconnect_google_drive
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dock Drive");
}
