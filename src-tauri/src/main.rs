use dockdrive_core::{
    cache::{CacheManager, CacheScope, DEFAULT_CACHE_QUOTA_BYTES},
    db::{Account, Database, TransferArtifact, TransferRow},
    transfer::scheduler::{JobFailure, PauseToken},
    transfer::{
        cleanup_transfer_artifacts, execute_job, finalize_partial_download, partial_path,
        resume_offset, unix_micros, CancelToken, CleanupPolicy, ConcurrencyLimits, RetryPolicy,
        SavedDownload, TransferError, TransferJob, TransferJobObserver, TransferJobStore,
        TransferLocation, TransferOperation, TransferScheduler, TransferStatus,
        UPLOAD_SESSION_KIND,
    },
    vault::{KeyringVault, SecretId, Vault, VaultError},
    vfs::{StorageRoot, VfsResolver},
    webdav::{bind_loopback, RunningServer},
};
use dockdrive_providers::{
    gdrive::{
        api::{
            DriveFile, FilePage, GoogleDriveClient, GoogleDriveError, StorageQuota, UploadCheck,
        },
        oauth::{revoke_refresh_token, GoogleOAuthFlow},
    },
    local::LocalProvider,
    Checksum, Entry, ProviderError, RemotePath, StorageProvider,
};
use std::{
    collections::HashMap,
    env, fs,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

const MAX_PREVIEW_BYTES: u64 = 50 * 1024 * 1024;
const LOCAL_ROOT_ACCOUNT_ID: &str = "local";
const LOCAL_ROOT_ID: &str = "local-root";
const LOCAL_ROOT_MOUNT: &str = "local";
const LOCAL_ROOT_CREDENTIAL_REFERENCE: &str = "local";
const SETTING_LOCAL_ROOT: &str = "local.root_path";
const SETTING_WEBDAV_PORT: &str = "webdav.port";
const DEFAULT_WEBDAV_PORT: u16 = 4918;
const TRANSFER_MAX_ATTEMPTS: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum GateState {
    Running,
    Paused,
    Cancelled,
}

struct TransferGate {
    state: Mutex<GateState>,
    condvar: Condvar,
}

impl TransferGate {
    fn new() -> Self {
        Self {
            state: Mutex::new(GateState::Running),
            condvar: Condvar::new(),
        }
    }

    fn wait(&self) -> Result<(), ()> {
        let mut state = self.state.lock().map_err(|_| ())?;
        loop {
            match *state {
                GateState::Running => return Ok(()),
                GateState::Cancelled => return Err(()),
                GateState::Paused => {
                    state = self.condvar.wait(state).map_err(|_| ())?;
                }
            }
        }
    }

    fn pause(&self) {
        if let Ok(mut state) = self.state.lock() {
            if *state == GateState::Running {
                *state = GateState::Paused;
            }
        }
    }

    fn resume(&self) {
        if let Ok(mut state) = self.state.lock() {
            if *state == GateState::Paused {
                *state = GateState::Running;
                self.condvar.notify_all();
            }
        }
    }

    fn cancel(&self) {
        if let Ok(mut state) = self.state.lock() {
            *state = GateState::Cancelled;
            self.condvar.notify_all();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.state
            .lock()
            .map(|state| *state == GateState::Cancelled)
            .unwrap_or(false)
    }
}

struct AppState {
    database: Arc<Mutex<Database>>,
    transfers: Arc<Mutex<Vec<TransferProgressEvent>>>,
    controls: Arc<Mutex<HashMap<String, Arc<TransferGate>>>>,
    job_cancellations: Arc<Mutex<HashMap<String, CancelToken>>>,
    job_pauses: Arc<Mutex<HashMap<String, PauseToken>>>,
    scheduler: Arc<TransferScheduler>,
    cache: Arc<CacheManager>,
    webdav: Arc<Mutex<Option<RunningServer>>>,
}

struct DatabaseJobStore {
    database: Arc<Mutex<Database>>,
}

impl TransferJobStore for DatabaseJobStore {
    fn save(&self, job: &TransferJob) -> Result<(), String> {
        let database = self
            .database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        database
            .save_transfer_job(job)
            .map_err(|_| "Transfer state could not be persisted".to_owned())
    }
}

struct SpeedSample {
    at: Instant,
    transferred: u64,
    speed_bps: Option<u64>,
}

struct TauriJobObserver {
    app: AppHandle,
    transfers: Arc<Mutex<Vec<TransferProgressEvent>>>,
    speeds: Mutex<HashMap<String, SpeedSample>>,
}

fn job_provider_label(job: &TransferJob) -> &'static str {
    let provider = match &job.source {
        TransferLocation::Provider { provider, .. } => Some(provider.as_str()),
        _ => match &job.destination {
            TransferLocation::Provider { provider, .. } => Some(provider.as_str()),
            _ => None,
        },
    };
    match provider {
        Some("google_drive") => "Google Drive",
        Some("local") => "Local",
        Some(_) => "Provider",
        None => "Local",
    }
}

fn job_progress_event(job: &TransferJob) -> TransferProgressEvent {
    TransferProgressEvent {
        id: job.id.clone(),
        name: job.name.clone(),
        direction: job.operation.as_str(),
        provider: job_provider_label(job),
        status: job.status.as_str(),
        transferred: job.transferred,
        total: job.total,
        speed_bps: None,
        error: job.error.clone(),
    }
}

impl TransferJobObserver for TauriJobObserver {
    fn on_job(&self, job: &TransferJob) {
        let mut event = job_progress_event(job);
        let speed_bps = if job.status == TransferStatus::Running {
            let now = Instant::now();
            let Ok(mut speeds) = self.speeds.lock() else {
                return;
            };
            match speeds.get_mut(&job.id) {
                Some(sample) => {
                    let elapsed = now.duration_since(sample.at).as_secs_f64();
                    if elapsed >= 0.25 {
                        let delta = job.transferred.saturating_sub(sample.transferred);
                        sample.speed_bps = (delta > 0).then(|| (delta as f64 / elapsed) as u64);
                        sample.at = now;
                        sample.transferred = job.transferred;
                    }
                    sample.speed_bps
                }
                None => {
                    speeds.insert(
                        job.id.clone(),
                        SpeedSample {
                            at: now,
                            transferred: job.transferred,
                            speed_bps: None,
                        },
                    );
                    None
                }
            }
        } else {
            if let Ok(mut speeds) = self.speeds.lock() {
                speeds.remove(&job.id);
            }
            None
        };
        event.speed_bps = speed_bps;
        if let Ok(mut list) = self.transfers.lock() {
            if let Some(record) = list.iter_mut().find(|record| record.id == event.id) {
                *record = event.clone();
            } else {
                list.insert(0, event.clone());
                if list.len() > 100 {
                    list.truncate(100);
                }
            }
        }
        let _ = self.app.emit("transfer-progress", event);
    }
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

#[derive(serde::Serialize)]
struct DownloadResponse {
    file_name: String,
    size: u64,
}

#[derive(Clone, serde::Serialize)]
struct TransferProgressEvent {
    id: String,
    name: String,
    direction: &'static str,
    provider: &'static str,
    status: &'static str,
    transferred: u64,
    total: Option<u64>,
    speed_bps: Option<u64>,
    error: Option<String>,
}

struct TransferStart<'a> {
    id: &'a str,
    name: &'a str,
    direction: &'static str,
    transferred: u64,
    total: Option<u64>,
    account_id: &'a str,
    parent_id: Option<String>,
    file_id: Option<String>,
    local_path: Option<String>,
}

#[derive(serde::Serialize)]
struct LocalRootStatus {
    configured: bool,
    path: Option<String>,
}

#[derive(serde::Serialize)]
struct WebDavStatus {
    running: bool,
    url: Option<String>,
    token: Option<String>,
    port: u16,
    mounts: Vec<String>,
    warnings: Vec<String>,
}

#[derive(serde::Serialize)]
struct LocalEntryResponse {
    path: String,
    name: String,
    is_directory: bool,
    size: Option<u64>,
    modified_at: Option<u64>,
}

fn display_local_path(path: &std::path::Path) -> String {
    let text = path.to_string_lossy().to_string();
    text.strip_prefix("\\\\?\\").unwrap_or(&text).to_owned()
}

fn google_mount_name(account_id: &str) -> String {
    let suffix: String = account_id
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .take(8)
        .collect();
    format!("gdrive-{}", suffix.to_ascii_lowercase())
}

fn ensure_google_storage_root(database: &Database, account_id: &str) -> Result<(), String> {
    let roots = database
        .storage_roots()
        .map_err(|_| "Storage root database is unavailable".to_owned())?;
    if roots
        .iter()
        .any(|root| root.provider == "google_drive" && root.account_id == account_id)
    {
        return Ok(());
    }
    let root = StorageRoot::new(
        format!("gdrive-{account_id}"),
        google_mount_name(account_id),
        "google_drive",
        account_id,
        RemotePath::root(),
    )
    .map_err(|_| "Google Drive storage root is invalid".to_owned())?;
    database
        .save_storage_root(&root)
        .map_err(|_| "Google Drive storage root could not be stored".to_owned())
}

fn webdav_status(state: &AppState) -> Result<WebDavStatus, String> {
    let running = state
        .webdav
        .lock()
        .map_err(|_| "WebDAV server state is unavailable".to_owned())?;
    if let Some(server) = running.as_ref() {
        return Ok(WebDavStatus {
            running: true,
            url: Some(format!("http://{}/", server.addr)),
            token: server.token(),
            port: server.addr.port(),
            mounts: server.mounts.clone(),
            warnings: server.warnings.clone(),
        });
    }
    let port = state
        .database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?
        .get_setting(SETTING_WEBDAV_PORT)
        .map_err(|_| "Account database is unavailable".to_owned())?
        .and_then(|value| value.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(DEFAULT_WEBDAV_PORT);
    Ok(WebDavStatus {
        running: false,
        url: None,
        token: None,
        port,
        mounts: Vec::new(),
        warnings: Vec::new(),
    })
}

fn local_root_status(state: &AppState) -> Result<LocalRootStatus, String> {
    let database = state
        .database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?;
    let path = database
        .get_setting(SETTING_LOCAL_ROOT)
        .map_err(|_| "Account database is unavailable".to_owned())?;
    let configured = path.is_some()
        && database
            .storage_roots()
            .map_err(|_| "Account database is unavailable".to_owned())?
            .iter()
            .any(|root| root.id == LOCAL_ROOT_ID);
    Ok(LocalRootStatus { configured, path })
}

fn build_vfs_resolver(state: &AppState) -> Result<(VfsResolver, Vec<String>), String> {
    let (roots, local_path, google_ids) = {
        let database = state
            .database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        let roots = database
            .storage_roots()
            .map_err(|_| "Storage roots could not be loaded".to_owned())?;
        let local_path = database
            .get_setting(SETTING_LOCAL_ROOT)
            .map_err(|_| "Local root setting could not be loaded".to_owned())?;
        let google_ids = database
            .google_accounts()
            .map_err(|_| "Google accounts could not be loaded".to_owned())?
            .into_iter()
            .map(|account| account.id)
            .collect::<Vec<_>>();
        (roots, local_path, google_ids)
    };

    let mut resolver = VfsResolver::new();
    let mut warnings = Vec::new();
    for root in roots {
        match root.provider.as_str() {
            "local" => {
                let Some(path) = local_path.as_ref() else {
                    warnings.push(format!(
                        "Local mount '{}' skipped: root path is not configured",
                        root.name
                    ));
                    continue;
                };
                match LocalProvider::new(std::path::PathBuf::from(path)) {
                    Ok(provider) => {
                        if let Err(error) = resolver.mount(root.clone(), Arc::new(provider)) {
                            warnings.push(format!("Mount '{}' failed: {error}", root.name));
                        }
                    }
                    Err(_) => warnings.push(format!(
                        "Local mount '{}' skipped: folder is unavailable",
                        root.name
                    )),
                }
            }
            "google_drive" => {
                if !google_ids.contains(&root.account_id) {
                    warnings.push(format!(
                        "Google mount '{}' skipped: account was not found",
                        root.name
                    ));
                    continue;
                }
                let refresh_token = match google_refresh_token(state, &root.account_id) {
                    Ok(token) => token,
                    Err(message) => {
                        warnings.push(format!("Google mount '{}' skipped: {message}", root.name));
                        continue;
                    }
                };
                let Ok(client_id) = env::var("DOCKDRIVE_GOOGLE_CLIENT_ID") else {
                    warnings.push(format!(
                        "Google mount '{}' skipped: Google OAuth is not configured",
                        root.name
                    ));
                    continue;
                };
                let client_secret = env::var("DOCKDRIVE_GOOGLE_CLIENT_SECRET").ok();
                let client = Arc::new(GoogleDriveClient::new(
                    client_id,
                    client_secret,
                    refresh_token,
                ));
                if let Err(error) = resolver.mount(root.clone(), client) {
                    warnings.push(format!("Mount '{}' failed: {error}", root.name));
                }
            }
            provider => warnings.push(format!(
                "Mount '{}' skipped: unsupported provider '{provider}'",
                root.name
            )),
        }
    }
    Ok((resolver, warnings))
}

async fn stop_running_webdav(state: &AppState) {
    let server = state
        .webdav
        .lock()
        .ok()
        .and_then(|mut running| running.take());
    if let Some(server) = server {
        server.shutdown().await;
    }
}

fn configured_local_provider(state: &AppState) -> Result<LocalProvider, String> {
    let path = state
        .database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?
        .get_setting(SETTING_LOCAL_ROOT)
        .map_err(|_| "Account database is unavailable".to_owned())?
        .ok_or_else(|| {
            "No local storage root configured. Open Settings to connect a folder.".to_owned()
        })?;
    LocalProvider::new(std::path::PathBuf::from(path))
        .map_err(|_| "Local folder could not be accessed".to_owned())
}

fn local_remote_path(path: &str) -> Result<RemotePath, String> {
    let path = path.trim_matches('/');
    if path.is_empty() {
        Ok(RemotePath::root())
    } else {
        RemotePath::parse(path).map_err(|_| "Local path is invalid".to_owned())
    }
}

fn local_child_path(parent: &str, name: &str) -> Result<RemotePath, String> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return Err("Name is invalid".to_owned());
    }
    let parent = parent.trim_matches('/');
    let relative = if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    };
    RemotePath::parse(relative).map_err(|_| "Local path is invalid".to_owned())
}

fn map_local_provider_error(error: ProviderError) -> String {
    match error {
        ProviderError::InvalidPath => "Local path is invalid".to_owned(),
        ProviderError::InvalidRange => "Local byte range is invalid".to_owned(),
        ProviderError::NotFound => "Local item was not found".to_owned(),
        ProviderError::AlreadyExists => "An item with that name already exists".to_owned(),
        ProviderError::Unsupported => "Operation is not supported by local storage".to_owned(),
        ProviderError::OperationFailed => "Local file operation failed".to_owned(),
    }
}

fn local_entry_response(entry: Entry) -> LocalEntryResponse {
    LocalEntryResponse {
        path: entry.remote_id,
        name: entry.name,
        is_directory: entry.is_directory,
        size: entry.size,
        modified_at: entry.modified_at,
    }
}

fn is_local_job(job: &TransferJob) -> bool {
    let source_local = match &job.source {
        TransferLocation::Provider { provider, .. } => provider == "local",
        _ => true,
    };
    let destination_local = match &job.destination {
        TransferLocation::Provider { provider, .. } => provider == "local",
        _ => true,
    };
    source_local && destination_local
}

fn is_google_job(job: &TransferJob) -> bool {
    [&job.source, &job.destination].iter().any(|location| {
        matches!(
            location,
            TransferLocation::Provider { provider, .. } if provider == "google_drive"
        )
    })
}

fn job_google_account(job: &TransferJob) -> Option<String> {
    [&job.source, &job.destination]
        .into_iter()
        .find_map(|location| match location {
            TransferLocation::Provider {
                provider,
                account_id,
                ..
            } if provider == "google_drive" => Some(account_id.clone()),
            _ => None,
        })
}

fn require_completed(job: TransferJob) -> Result<TransferJob, String> {
    if job.status == TransferStatus::Completed {
        Ok(job)
    } else {
        Err(job
            .error
            .clone()
            .unwrap_or_else(|| "Transfer did not complete".to_owned()))
    }
}

async fn run_local_job(
    app: AppHandle,
    state: &AppState,
    job: TransferJob,
) -> Result<TransferJob, String> {
    let provider = Arc::new(configured_local_provider(state)?) as Arc<dyn StorageProvider>;
    let checkpoint_dir = app
        .path()
        .app_data_dir()
        .map_err(|_| "Download checkpoint folder is unavailable".to_owned())?
        .join("partials");
    fs::create_dir_all(&checkpoint_dir)
        .map_err(|_| "Download checkpoint folder could not be created".to_owned())?;
    let cancel = CancelToken::new();
    let paused = PauseToken::new();
    let job_id = job.id.clone();
    state
        .job_cancellations
        .lock()
        .map_err(|_| "Transfer controls are unavailable".to_owned())?
        .insert(job_id.clone(), cancel.clone());
    state
        .job_pauses
        .lock()
        .map_err(|_| "Transfer controls are unavailable".to_owned())?
        .insert(job_id.clone(), paused.clone());
    let scheduler = Arc::clone(&state.scheduler);
    let store: Arc<dyn TransferJobStore> = Arc::new(DatabaseJobStore {
        database: Arc::clone(&state.database),
    });
    let result = scheduler
        .run_with_pause(job, cancel, paused, store, move |snapshot, control| {
            let provider = Arc::clone(&provider);
            let checkpoint_dir = checkpoint_dir.clone();
            async move { execute_job(&snapshot, &control, provider, &checkpoint_dir).await }
        })
        .await;
    if let Ok(mut callbacks) = state.job_cancellations.lock() {
        callbacks.remove(&job_id);
    }
    if let Ok(mut pauses) = state.job_pauses.lock() {
        pauses.remove(&job_id);
    }
    result.map_err(|error| error.to_string())
}

fn map_google_job_failure(
    error: GoogleDriveError,
    control: &dockdrive_core::transfer::scheduler::JobControl,
    upload: bool,
) -> JobFailure {
    if control.is_cancelled() {
        return JobFailure::Cancelled;
    }
    let cancelled = matches!(error, GoogleDriveError::Cancelled);
    let permanent = matches!(
        error,
        GoogleDriveError::InvalidId | GoogleDriveError::InvalidName | GoogleDriveError::Integrity
    );
    if cancelled {
        return JobFailure::Cancelled;
    }
    let message = if upload {
        map_google_upload_error(error)
    } else if matches!(error, GoogleDriveError::InvalidId) {
        "File identifier is invalid".to_owned()
    } else {
        map_google_download_error(error)
    };
    if permanent {
        JobFailure::Permanent(message)
    } else {
        JobFailure::Retryable(message)
    }
}

fn execute_google_upload_blocking(
    client: GoogleDriveClient,
    job: &TransferJob,
    control: &dockdrive_core::transfer::scheduler::JobControl,
    gate: &Arc<TransferGate>,
    database: &Arc<Mutex<Database>>,
    result_slot: &Arc<Mutex<Option<DriveFile>>>,
) -> Result<(), JobFailure> {
    let (TransferLocation::LocalFile(source), TransferLocation::Provider { path, .. }) =
        (&job.source, &job.destination)
    else {
        return Err(JobFailure::Permanent(
            "Upload requires a local file and provider destination".to_owned(),
        ));
    };
    let metadata = fs::metadata(source)
        .map_err(|_| JobFailure::Permanent("Upload source file is unavailable".to_owned()))?;
    if !metadata.is_file() {
        return Err(JobFailure::Permanent(
            "Upload source is not a file".to_owned(),
        ));
    }
    let size = metadata.len();
    let parent_id = if path.is_root() {
        None
    } else {
        Some(path.as_str().to_owned())
    };
    let session_id = upload_session_id(&job.id)
        .map_err(|_| JobFailure::Permanent("Transfer identifier is invalid".to_owned()))?;
    let vault = KeyringVault;
    let source_changed = job.total.is_some_and(|known| known != size);
    if source_changed {
        let _ = vault.remove(&session_id);
    }
    let existing = if source_changed {
        None
    } else {
        match vault.load(&session_id) {
            Ok(session) => Some(session),
            Err(VaultError::NotFound) => None,
            Err(_) => {
                return Err(JobFailure::Retryable(
                    "Credential vault is locked or unavailable".to_owned(),
                ))
            }
        }
    };
    let mut offset = 0;
    let session_url = if let Some(session_url) = existing {
        match client.query_upload(&session_url, size) {
            Ok(UploadCheck::Complete(file)) => {
                let _ = vault.remove(&session_id);
                if let Ok(database) = database.lock() {
                    let _ = database.delete_transfer_artifact(&job.id, UPLOAD_SESSION_KIND);
                }
                if let Some(md5) = file.md5_checksum.clone() {
                    control.set_checksum(Some(Checksum::new("md5", md5)));
                }
                control.set_checkpoint(None, None);
                control.report_progress(size, Some(size));
                if let Ok(mut slot) = result_slot.lock() {
                    *slot = Some(file);
                }
                return Ok(());
            }
            Ok(UploadCheck::Incomplete {
                offset: existing_offset,
            }) => {
                offset = existing_offset;
                session_url
            }
            Ok(UploadCheck::Expired) => {
                let _ = vault.remove(&session_id);
                let session = client
                    .create_upload_session(parent_id.as_deref(), &job.name, size)
                    .map_err(|error| map_google_job_failure(error, control, true))?;
                vault.store(&session_id, &session).map_err(|_| {
                    JobFailure::Retryable(
                        "Google Drive upload session could not be stored".to_owned(),
                    )
                })?;
                register_upload_artifact(database, &job.id, &session_id)
                    .map_err(|error| JobFailure::Retryable(map_google_upload_error(error)))?;
                session
            }
            Err(error) => return Err(map_google_job_failure(error, control, true)),
        }
    } else {
        let session = client
            .create_upload_session(parent_id.as_deref(), &job.name, size)
            .map_err(|error| map_google_job_failure(error, control, true))?;
        vault.store(&session_id, &session).map_err(|_| {
            JobFailure::Retryable("Google Drive upload session could not be stored".to_owned())
        })?;
        register_upload_artifact(database, &job.id, &session_id)
            .map_err(|error| JobFailure::Retryable(map_google_upload_error(error)))?;
        session
    };
    control.report_progress(offset, Some(size));
    control.set_checkpoint(None, Some(session_id.as_str().to_owned()));
    let progress_control = control.clone();
    let on_progress = move |transferred: u64| {
        progress_control.report_progress(transferred, Some(size));
    };
    let read_gate = Arc::clone(gate);
    let read_cancel = control.cancel_token();
    let before_read = move || {
        read_gate.wait().map_err(|_| ())?;
        if read_cancel.is_cancelled() {
            Err(())
        } else {
            Ok(())
        }
    };
    match client.upload_to_session(
        &session_url,
        source,
        &job.name,
        size,
        offset,
        on_progress,
        before_read,
    ) {
        Ok(file) => {
            let _ = vault.remove(&session_id);
            if let Ok(database) = database.lock() {
                let _ = database.delete_transfer_artifact(&job.id, UPLOAD_SESSION_KIND);
            }
            if let Some(md5) = file.md5_checksum.clone() {
                control.set_checksum(Some(Checksum::new("md5", md5)));
            }
            control.set_checkpoint(None, None);
            control.report_progress(size, Some(size));
            if let Ok(mut slot) = result_slot.lock() {
                *slot = Some(file);
            }
            Ok(())
        }
        Err(error) => Err(map_google_job_failure(error, control, true)),
    }
}

fn execute_google_copy_blocking(
    client: GoogleDriveClient,
    job: &TransferJob,
    control: &dockdrive_core::transfer::scheduler::JobControl,
) -> Result<(), JobFailure> {
    let (
        TransferLocation::Provider { path: file_id, .. },
        TransferLocation::Provider {
            path: parent_id, ..
        },
    ) = (&job.source, &job.destination)
    else {
        return Err(JobFailure::Permanent(
            "Copy requires a Google Drive source and destination".to_owned(),
        ));
    };
    let parent = if parent_id.is_root() {
        None
    } else {
        Some(parent_id.as_str())
    };
    let file = client
        .copy_file(file_id.as_str(), parent, &job.name)
        .map_err(|error| {
            if control.is_cancelled() {
                return JobFailure::Cancelled;
            }
            match error {
                GoogleDriveError::InvalidId => {
                    JobFailure::Permanent("File identifier is invalid".to_owned())
                }
                GoogleDriveError::InvalidName => {
                    JobFailure::Permanent("File name is invalid".to_owned())
                }
                GoogleDriveError::Integrity => {
                    JobFailure::Permanent("Transfer integrity check failed".to_owned())
                }
                GoogleDriveError::Cancelled => JobFailure::Cancelled,
                _ => JobFailure::Retryable("Google Drive copy failed".to_owned()),
            }
        })?;
    if let Some(md5) = file.md5_checksum.clone() {
        control.set_checksum(Some(Checksum::new("md5", md5)));
    }
    let size = file.size.or(job.total);
    if let Some(size) = size {
        control.report_progress(size, Some(size));
    }
    Ok(())
}

fn execute_google_download_blocking(
    client: GoogleDriveClient,
    job: &TransferJob,
    control: &dockdrive_core::transfer::scheduler::JobControl,
    gate: &Arc<TransferGate>,
    checkpoint_dir: &std::path::Path,
) -> Result<(), JobFailure> {
    let (
        TransferLocation::Provider { path: file_id, .. },
        TransferLocation::Downloads {
            directory,
            file_name,
        },
    ) = (&job.source, &job.destination)
    else {
        return Err(JobFailure::Permanent(
            "Download requires a Google Drive file and downloads destination".to_owned(),
        ));
    };
    let partial = partial_path(checkpoint_dir, &job.id)
        .map_err(|_| JobFailure::Permanent("Transfer identifier is invalid".to_owned()))?;
    let size = job.total;
    let resume_from = resume_offset(&partial, size, true);
    let skip_download = resume_from > 0 && size.is_some_and(|total| resume_from == total);
    control.report_progress(resume_from, size);
    control.set_checkpoint(Some(partial.clone()), None);
    let progress_control = control.clone();
    let on_progress = move |transferred: u64, content_length: Option<u64>| {
        progress_control.report_progress(transferred, content_length.or(size));
    };
    let download_gate = Arc::clone(gate);
    let download_cancel = control.cancel_token();
    let check_control = move || -> Result<(), GoogleDriveError> {
        download_gate
            .wait()
            .map_err(|_| GoogleDriveError::Cancelled)?;
        if download_cancel.is_cancelled() {
            Err(GoogleDriveError::Cancelled)
        } else {
            Ok(())
        }
    };
    if !skip_download {
        let mut writer = if resume_from > 0 {
            fs::OpenOptions::new().append(true).open(&partial)
        } else {
            fs::File::create(&partial)
        }
        .map_err(|_| {
            JobFailure::Retryable("Download checkpoint could not be written".to_owned())
        })?;
        match client.download_file_range(
            file_id.as_str(),
            &mut writer,
            resume_from,
            size,
            on_progress,
            check_control,
        ) {
            Ok(_) => {
                writer.sync_all().map_err(|_| {
                    JobFailure::Retryable("Download checkpoint could not be written".to_owned())
                })?;
            }
            Err(error) => {
                let _ = writer.sync_all();
                drop(writer);
                if matches!(error, GoogleDriveError::Integrity) {
                    let _ = fs::remove_file(&partial);
                }
                return Err(map_google_job_failure(error, control, false));
            }
        }
        drop(writer);
    }
    let saved =
        finalize_partial_download(&partial, directory, file_name).map_err(|error| match error {
            TransferError::Io(_) => {
                JobFailure::Retryable("Downloads folder could not be written".to_owned())
            }
            TransferError::Write(_) => {
                JobFailure::Retryable("Google Drive download failed".to_owned())
            }
        })?;
    control.set_destination(TransferLocation::Downloads {
        directory: directory.clone(),
        file_name: saved.file_name,
    });
    control.set_checkpoint(None, None);
    control.report_progress(saved.size, Some(saved.size));
    Ok(())
}

async fn run_google_job(
    app: AppHandle,
    state: &AppState,
    job: TransferJob,
    result_slot: Option<Arc<Mutex<Option<DriveFile>>>>,
) -> Result<TransferJob, String> {
    let account_id = job_google_account(&job)
        .ok_or_else(|| "Google Drive account is missing from transfer".to_owned())?;
    let client = google_client(state, &account_id)?;
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|_| "Transfer checkpoint folder is unavailable".to_owned())?;
    let checkpoint_dir = data_dir.join("partials");
    fs::create_dir_all(&checkpoint_dir)
        .map_err(|_| "Transfer checkpoint folder could not be created".to_owned())?;
    let gate = Arc::new(TransferGate::new());
    let cancel = CancelToken::new();
    let job_id = job.id.clone();
    state
        .controls
        .lock()
        .map_err(|_| "Transfer controls are unavailable".to_owned())?
        .insert(job_id.clone(), Arc::clone(&gate));
    state
        .job_cancellations
        .lock()
        .map_err(|_| "Transfer controls are unavailable".to_owned())?
        .insert(job_id.clone(), cancel.clone());
    let scheduler = Arc::clone(&state.scheduler);
    let store: Arc<dyn TransferJobStore> = Arc::new(DatabaseJobStore {
        database: Arc::clone(&state.database),
    });
    let database = Arc::clone(&state.database);
    let slot = result_slot.unwrap_or_else(|| Arc::new(Mutex::new(None)));
    let result = scheduler
        .run(job, cancel, store, move |snapshot, control| {
            let client = client.clone();
            let gate = Arc::clone(&gate);
            let database = Arc::clone(&database);
            let checkpoint_dir = checkpoint_dir.clone();
            let slot = Arc::clone(&slot);
            async move {
                tauri::async_runtime::spawn_blocking(move || match snapshot.operation {
                    TransferOperation::Upload => execute_google_upload_blocking(
                        client, &snapshot, &control, &gate, &database, &slot,
                    ),
                    TransferOperation::Download => execute_google_download_blocking(
                        client,
                        &snapshot,
                        &control,
                        &gate,
                        &checkpoint_dir,
                    ),
                    TransferOperation::Copy => {
                        execute_google_copy_blocking(client, &snapshot, &control)
                    }
                })
                .await
                .map_err(|_| {
                    JobFailure::Retryable("Google Drive transfer worker failed".to_owned())
                })?
            }
        })
        .await;
    if let Ok(mut controls) = state.controls.lock() {
        controls.remove(&job_id);
    }
    if let Ok(mut callbacks) = state.job_cancellations.lock() {
        callbacks.remove(&job_id);
    }
    result.map_err(|error| error.to_string())
}

fn local_provider_endpoint(path: RemotePath) -> TransferLocation {
    TransferLocation::Provider {
        provider: "local".to_owned(),
        account_id: LOCAL_ROOT_ACCOUNT_ID.to_owned(),
        path,
    }
}

fn transfer_start(
    transfers: &Arc<Mutex<Vec<TransferProgressEvent>>>,
    database: &Arc<Mutex<Database>>,
    app: &AppHandle,
    init: TransferStart<'_>,
) {
    let event = TransferProgressEvent {
        id: init.id.to_owned(),
        name: init.name.to_owned(),
        direction: init.direction,
        provider: "Google Drive",
        status: "running",
        transferred: init.transferred,
        total: init.total,
        speed_bps: None,
        error: None,
    };
    let row = TransferRow {
        id: init.id.to_owned(),
        account_id: init.account_id.to_owned(),
        parent_id: init.parent_id,
        direction: init.direction.to_owned(),
        provider: "Google Drive".to_owned(),
        name: init.name.to_owned(),
        status: "running".to_owned(),
        transferred: init.transferred,
        total: init.total,
        speed_bps: None,
        error: None,
        file_id: init.file_id,
        local_path: init.local_path,
    };
    if let Ok(database) = database.lock() {
        let _ = database.insert_transfer(&row);
    }
    if let Ok(mut list) = transfers.lock() {
        list.retain(|record| record.id != init.id);
        list.insert(0, event.clone());
        if list.len() > 100 {
            list.truncate(100);
        }
    }
    let _ = app.emit("transfer-progress", event);
}

fn transfer_update(
    transfers: &Arc<Mutex<Vec<TransferProgressEvent>>>,
    database: &Arc<Mutex<Database>>,
    app: &AppHandle,
    id: &str,
    transferred: u64,
    total: Option<u64>,
    speed_bps: Option<u64>,
) {
    let event = transfers.lock().ok().and_then(|mut list| {
        let record = list.iter_mut().find(|record| record.id == id)?;
        record.transferred = transferred;
        record.total = total.or(record.total);
        record.speed_bps = speed_bps;
        Some(record.clone())
    });
    if let Some(event) = event {
        if let Ok(database) = database.lock() {
            let _ = database.update_transfer_progress(
                id,
                event.transferred,
                event.total,
                event.speed_bps,
                "running",
                None,
            );
        }
        let _ = app.emit("transfer-progress", event);
    }
}

fn transfer_finish(
    transfers: &Arc<Mutex<Vec<TransferProgressEvent>>>,
    database: &Arc<Mutex<Database>>,
    app: &AppHandle,
    id: &str,
    status: &'static str,
    error: Option<String>,
) {
    let event = transfers.lock().ok().and_then(|mut list| {
        let record = list.iter_mut().find(|record| record.id == id)?;
        record.status = status;
        record.speed_bps = None;
        record.error = error;
        if status == "completed" {
            record.transferred = record.total.unwrap_or(record.transferred);
        }
        Some(record.clone())
    });
    if let Some(event) = event {
        if let Ok(database) = database.lock() {
            let _ = database.update_transfer_progress(
                id,
                event.transferred,
                event.total,
                None,
                status,
                event.error.as_deref(),
            );
        }
        let _ = app.emit("transfer-progress", event);
    }
}

fn set_transfer_status(
    state: &AppState,
    app: &AppHandle,
    id: &str,
    status: &'static str,
    error: Option<&str>,
) -> Result<(), String> {
    let event = {
        let mut list = state
            .transfers
            .lock()
            .map_err(|_| "Transfer list is unavailable".to_owned())?;
        let record = list
            .iter_mut()
            .find(|record| record.id == id)
            .ok_or_else(|| "Transfer was not found".to_owned())?;
        record.status = status;
        if status != "running" {
            record.speed_bps = None;
        }
        if error.is_some() {
            record.error = error.map(str::to_owned);
        }
        record.clone()
    };
    if let Ok(database) = state.database.lock() {
        let _ = database.update_transfer_progress(
            id,
            event.transferred,
            event.total,
            event.speed_bps,
            status,
            event.error.as_deref(),
        );
    }
    let _ = app.emit("transfer-progress", event);
    Ok(())
}

fn remove_gate(state: &AppState, id: &str) {
    if let Ok(mut controls) = state.controls.lock() {
        controls.remove(id);
    }
}

fn transfer_event_from_row(row: &TransferRow) -> TransferProgressEvent {
    TransferProgressEvent {
        id: row.id.clone(),
        name: row.name.clone(),
        direction: match row.direction.as_str() {
            "upload" => "upload",
            "copy" => "copy",
            _ => "download",
        },
        provider: match row.provider.as_str() {
            "local" => "Local",
            "google_drive" | "Google Drive" => "Google Drive",
            _ => "Local",
        },
        status: match row.status.as_str() {
            "queued" => "queued",
            "completed" => "completed",
            "error" => "error",
            "interrupted" => "interrupted",
            "paused" => "paused",
            "cancelled" => "cancelled",
            _ => "running",
        },
        transferred: row.transferred,
        total: row.total,
        speed_bps: row.speed_bps,
        error: row.error.clone(),
    }
}

#[derive(serde::Serialize)]
struct StorageQuotaResponse {
    limit: Option<u64>,
    usage: u64,
    remaining: Option<u64>,
}

#[tauri::command]
async fn get_google_storage_quota(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<StorageQuotaResponse, String> {
    let client = google_client(&state, &account_id)?;
    let quota = tauri::async_runtime::spawn_blocking(move || client.storage_quota())
        .await
        .map_err(|_| "Google Drive storage info failed".to_owned())?
        .map_err(|_| "Google Drive storage info failed".to_owned())?;
    Ok(storage_quota_response(quota))
}

fn storage_quota_response(quota: StorageQuota) -> StorageQuotaResponse {
    StorageQuotaResponse {
        limit: quota.limit,
        usage: quota.usage,
        remaining: quota.limit.map(|limit| limit.saturating_sub(quota.usage)),
    }
}

fn google_refresh_token(state: &AppState, account_id: &str) -> Result<String, String> {
    let reference = state
        .database
        .lock()
        .map_err(|_| "Account database is unavailable".to_owned())?
        .google_credential_reference(account_id)
        .map_err(|_| "Account database is unavailable".to_owned())?
        .ok_or_else(|| "Account was not found".to_owned())?;
    let secret_id = SecretId::parse(reference)
        .map_err(|_| "Stored credential reference is invalid".to_owned())?;
    KeyringVault.load(&secret_id).map_err(map_vault_load_error)
}

fn map_vault_load_error(error: VaultError) -> String {
    match error {
        VaultError::NotFound => {
            "Stored Google credentials were not found. Disconnect and reconnect the account."
                .to_owned()
        }
        VaultError::InvalidSecretId => "Stored credential reference is invalid".to_owned(),
        VaultError::Locked | VaultError::Unavailable => {
            "Credential vault is locked or unavailable".to_owned()
        }
    }
}

fn google_client(state: &AppState, account_id: &str) -> Result<GoogleDriveClient, String> {
    let refresh_token = google_refresh_token(state, account_id)?;
    let client_id = env::var("DOCKDRIVE_GOOGLE_CLIENT_ID")
        .map_err(|_| "Google OAuth is not configured".to_owned())?;
    let client_secret = env::var("DOCKDRIVE_GOOGLE_CLIENT_SECRET").ok();
    Ok(GoogleDriveClient::new(
        client_id,
        client_secret,
        refresh_token,
    ))
}

#[tauri::command]
async fn list_google_folder(
    state: State<'_, AppState>,
    account_id: String,
    folder_id: Option<String>,
    page_token: Option<String>,
) -> Result<FilePageResponse, String> {
    let client = google_client(&state, &account_id)?;
    let page = tauri::async_runtime::spawn_blocking(move || {
        client.list_folder(folder_id.as_deref(), page_token.as_deref())
    })
    .await
    .map_err(|_| "Google Drive listing failed".to_owned())?
    .map_err(|_| "Google Drive listing failed".to_owned())?;
    Ok(file_page_response(page))
}

#[tauri::command]
async fn create_google_folder(
    state: State<'_, AppState>,
    account_id: String,
    parent_id: Option<String>,
    name: String,
) -> Result<DriveFileResponse, String> {
    let client = google_client(&state, &account_id)?;
    let file = tauri::async_runtime::spawn_blocking(move || {
        client.create_folder(parent_id.as_deref(), &name)
    })
    .await
    .map_err(|_| "Google Drive folder creation failed".to_owned())?
    .map_err(|error| match error {
        GoogleDriveError::InvalidName => "Folder name is invalid".to_owned(),
        GoogleDriveError::InvalidId => "Folder location is invalid".to_owned(),
        _ => "Google Drive folder creation failed".to_owned(),
    })?;
    Ok(drive_file_response(file))
}

#[tauri::command]
async fn rename_google_file(
    state: State<'_, AppState>,
    account_id: String,
    file_id: String,
    name: String,
) -> Result<DriveFileResponse, String> {
    let client = google_client(&state, &account_id)?;
    let file = tauri::async_runtime::spawn_blocking(move || client.rename_file(&file_id, &name))
        .await
        .map_err(|_| "Google Drive rename failed".to_owned())?
        .map_err(|error| match error {
            GoogleDriveError::InvalidName => "File name is invalid".to_owned(),
            GoogleDriveError::InvalidId => "File identifier is invalid".to_owned(),
            _ => "Google Drive rename failed".to_owned(),
        })?;
    Ok(drive_file_response(file))
}

#[tauri::command]
async fn trash_google_file(
    state: State<'_, AppState>,
    account_id: String,
    file_id: String,
) -> Result<(), String> {
    let client = google_client(&state, &account_id)?;
    tauri::async_runtime::spawn_blocking(move || client.trash_file(&file_id))
        .await
        .map_err(|_| "Google Drive delete failed".to_owned())?
        .map_err(|error| match error {
            GoogleDriveError::InvalidId => "File identifier is invalid".to_owned(),
            _ => "Google Drive delete failed".to_owned(),
        })
}

#[tauri::command]
async fn upload_google_file(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    parent_id: Option<String>,
) -> Result<Option<DriveFileResponse>, String> {
    let picker_app = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        picker_app.dialog().file().blocking_pick_file()
    })
    .await
    .map_err(|_| "File picker could not be opened".to_owned())?;
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path = file_path
        .into_path()
        .map_err(|_| "Selected file path is invalid".to_owned())?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Selected file name is invalid".to_owned())?
        .to_owned();
    let metadata = fs::metadata(&path).map_err(|_| "Selected file could not be read".to_owned())?;
    if !metadata.is_file() {
        return Err("Selected item is not a file".to_owned());
    }
    let parent_ref = parent_id.unwrap_or_else(|| "root".to_owned());
    let destination = TransferLocation::Provider {
        provider: "google_drive".to_owned(),
        account_id,
        path: RemotePath::parse(&parent_ref).map_err(|_| "Upload folder is invalid".to_owned())?,
    };
    let mut job = TransferJob::new(
        Uuid::new_v4().to_string(),
        file_name,
        TransferOperation::Upload,
        TransferLocation::LocalFile(path),
        destination,
    )
    .map_err(|error| error.to_string())?;
    job.total = Some(metadata.len());
    let slot = Arc::new(Mutex::new(None));
    let completed =
        require_completed(run_google_job(app, &state, job, Some(Arc::clone(&slot))).await?)?;
    if let Some(file) = slot.lock().ok().and_then(|slot| slot.clone()) {
        return Ok(Some(drive_file_response(file)));
    }
    Ok(Some(DriveFileResponse {
        id: String::new(),
        name: completed.name,
        mime_type: "application/octet-stream".to_owned(),
        size: completed.total,
        modified_time: None,
    }))
}

fn register_upload_artifact(
    database: &Arc<Mutex<Database>>,
    transfer_id: &str,
    session_id: &SecretId,
) -> Result<(), GoogleDriveError> {
    let database = database
        .lock()
        .map_err(|_| GoogleDriveError::UploadSession)?;
    database
        .upsert_transfer_artifact(&TransferArtifact {
            transfer_id: transfer_id.to_owned(),
            kind: UPLOAD_SESSION_KIND.to_owned(),
            reference: session_id.as_str().to_owned(),
            updated_at: unix_micros(SystemTime::now()),
        })
        .map_err(|_| GoogleDriveError::UploadSession)
}

fn map_google_upload_error(error: GoogleDriveError) -> String {
    match error {
        GoogleDriveError::InvalidName => "File name is invalid".to_owned(),
        GoogleDriveError::InvalidId => "Upload folder is invalid".to_owned(),
        GoogleDriveError::UploadSession => "Google Drive upload session failed".to_owned(),
        GoogleDriveError::Cancelled => "Transfer cancelled".to_owned(),
        GoogleDriveError::Integrity => "Transfer integrity check failed".to_owned(),
        _ => "Google Drive upload failed".to_owned(),
    }
}

fn upload_session_id(transfer_id: &str) -> Result<SecretId, String> {
    SecretId::parse(format!("upload:{transfer_id}"))
        .map_err(|_| "Transfer session identifier is invalid".to_owned())
}

#[allow(clippy::too_many_arguments)]
async fn run_upload(
    app: AppHandle,
    state: &AppState,
    account_id: String,
    parent_id: Option<String>,
    path: std::path::PathBuf,
    file_name: String,
    transfer_id: Option<String>,
    initial_transferred: u64,
) -> Result<DriveFileResponse, String> {
    let metadata = fs::metadata(&path).map_err(|_| "Selected file could not be read".to_owned())?;
    if !metadata.is_file() {
        return Err("Selected item is not a file".to_owned());
    }
    let size = metadata.len();
    let client = google_client(state, &account_id)?;
    let resuming = transfer_id.is_some();
    let progress_id = transfer_id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let session_id = upload_session_id(&progress_id)?;
    let progress_name = file_name.clone();
    let transfers = Arc::clone(&state.transfers);
    let database = Arc::clone(&state.database);
    let gate = Arc::new(TransferGate::new());
    if let Ok(mut controls) = state.controls.lock() {
        controls.insert(progress_id.clone(), Arc::clone(&gate));
    }
    let local_path = path.to_string_lossy().to_string();
    transfer_start(
        &transfers,
        &database,
        &app,
        TransferStart {
            id: &progress_id,
            name: &progress_name,
            direction: "upload",
            transferred: initial_transferred,
            total: Some(size),
            account_id: &account_id,
            parent_id: parent_id.clone(),
            file_id: None,
            local_path: Some(local_path),
        },
    );
    let progress_app = app.clone();
    let progress_transfers = Arc::clone(&transfers);
    let progress_database = Arc::clone(&database);
    let event_id = progress_id.clone();
    let progress_started = Instant::now();
    let mut last_percent = u64::MAX;
    let mut last_emit = Instant::now();
    let on_progress = move |transferred: u64| {
        let percent = transferred
            .saturating_mul(100)
            .checked_div(size)
            .unwrap_or(100);
        if percent != last_percent || last_emit.elapsed() >= Duration::from_millis(250) {
            last_percent = percent;
            last_emit = Instant::now();
            let elapsed = progress_started.elapsed().as_secs_f64();
            let speed = (elapsed > 0.0).then(|| (transferred as f64 / elapsed) as u64);
            transfer_update(
                &progress_transfers,
                &progress_database,
                &progress_app,
                &event_id,
                transferred,
                Some(size),
                speed,
            );
        }
    };
    let control_gate = Arc::clone(&gate);
    let before_read = move || control_gate.wait();
    let artifact_database = Arc::clone(&database);
    let artifact_transfer_id = progress_id.clone();
    let result =
        tauri::async_runtime::spawn_blocking(move || -> Result<DriveFile, GoogleDriveError> {
            let vault = KeyringVault;
            let existing_session = if resuming {
                match vault.load(&session_id) {
                    Ok(session) => Some(session),
                    Err(VaultError::NotFound) => None,
                    Err(_) => return Err(GoogleDriveError::UploadSession),
                }
            } else {
                let _ = vault.remove(&session_id);
                None
            };
            let (session_url, offset) = if let Some(session_url) = existing_session {
                match client.query_upload(&session_url, size)? {
                    UploadCheck::Complete(file) => {
                        let _ = vault.remove(&session_id);
                        if let Ok(database) = artifact_database.lock() {
                            let _ = database.delete_transfer_artifact(
                                &artifact_transfer_id,
                                UPLOAD_SESSION_KIND,
                            );
                        }
                        return Ok(file);
                    }
                    UploadCheck::Incomplete { offset } => (session_url, offset),
                    UploadCheck::Expired => {
                        let _ = vault.remove(&session_id);
                        let session =
                            client.create_upload_session(parent_id.as_deref(), &file_name, size)?;
                        vault
                            .store(&session_id, &session)
                            .map_err(|_| GoogleDriveError::UploadSession)?;
                        if let Err(error) = register_upload_artifact(
                            &artifact_database,
                            &artifact_transfer_id,
                            &session_id,
                        ) {
                            let _ = vault.remove(&session_id);
                            return Err(error);
                        }
                        (session, 0)
                    }
                }
            } else {
                let session =
                    client.create_upload_session(parent_id.as_deref(), &file_name, size)?;
                vault
                    .store(&session_id, &session)
                    .map_err(|_| GoogleDriveError::UploadSession)?;
                if let Err(error) =
                    register_upload_artifact(&artifact_database, &artifact_transfer_id, &session_id)
                {
                    let _ = vault.remove(&session_id);
                    return Err(error);
                }
                (session, 0)
            };
            let file = client.upload_to_session(
                &session_url,
                &path,
                &file_name,
                size,
                offset,
                on_progress,
                before_read,
            )?;
            let _ = vault.remove(&session_id);
            if let Ok(database) = artifact_database.lock() {
                let _ =
                    database.delete_transfer_artifact(&artifact_transfer_id, UPLOAD_SESSION_KIND);
            }
            Ok(file)
        })
        .await
        .map_err(|_| "Google Drive upload failed".to_owned())
        .and_then(|result| result.map_err(map_google_upload_error));
    match result {
        Ok(file) => {
            remove_gate(state, &progress_id);
            transfer_finish(&transfers, &database, &app, &progress_id, "completed", None);
            Ok(drive_file_response(file))
        }
        Err(message) => {
            let cancelled = gate.is_cancelled();
            let (status, error) = if cancelled {
                ("cancelled", "Transfer cancelled".to_owned())
            } else {
                ("error", message)
            };
            remove_gate(state, &progress_id);
            transfer_finish(
                &transfers,
                &database,
                &app,
                &progress_id,
                status,
                Some(error.clone()),
            );
            Err(error)
        }
    }
}

#[tauri::command]
async fn preview_google_file(
    state: State<'_, AppState>,
    account_id: String,
    file_id: String,
    size: Option<u64>,
) -> Result<tauri::ipc::Response, String> {
    if size.is_some_and(|size| size > MAX_PREVIEW_BYTES) {
        return Err("File is too large to preview. Download it instead.".to_owned());
    }
    let client = google_client(&state, &account_id)?;
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        client.read_file_limited(&file_id, MAX_PREVIEW_BYTES)
    })
    .await
    .map_err(|_| "Google Drive preview failed".to_owned())?
    .map_err(|error| match error {
        GoogleDriveError::InvalidId => "File identifier is invalid".to_owned(),
        GoogleDriveError::TooLarge => {
            "File is too large to preview. Download it instead.".to_owned()
        }
        _ => "Google Drive preview failed".to_owned(),
    })?;
    Ok(tauri::ipc::Response::new(bytes))
}

fn drive_file_response(file: DriveFile) -> DriveFileResponse {
    DriveFileResponse {
        id: file.id,
        name: file.name,
        mime_type: file.mime_type,
        size: file.size,
        modified_time: file.modified_time,
    }
}

#[tauri::command]
async fn download_google_file(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    file_id: String,
    file_name: String,
    size: Option<u64>,
) -> Result<DownloadResponse, String> {
    let directory = app
        .path()
        .download_dir()
        .map_err(|_| "Downloads folder is unavailable".to_owned())?;
    let mut job = TransferJob::new(
        Uuid::new_v4().to_string(),
        file_name.clone(),
        TransferOperation::Download,
        TransferLocation::Provider {
            provider: "google_drive".to_owned(),
            account_id,
            path: RemotePath::parse(&file_id)
                .map_err(|_| "File identifier is invalid".to_owned())?,
        },
        TransferLocation::Downloads {
            directory,
            file_name,
        },
    )
    .map_err(|error| error.to_string())?;
    job.total = size;
    let completed = require_completed(run_google_job(app, &state, job, None).await?)?;
    let file_name = match completed.destination {
        TransferLocation::Downloads { file_name, .. } => file_name,
        _ => completed.name.clone(),
    };
    Ok(DownloadResponse {
        file_name,
        size: completed.total.unwrap_or(completed.transferred),
    })
}

#[tauri::command]
async fn copy_google_file(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    file_id: String,
    parent_id: Option<String>,
    name: String,
) -> Result<(), String> {
    let parent_ref = parent_id.unwrap_or_else(|| "root".to_owned());
    let job = TransferJob::new(
        Uuid::new_v4().to_string(),
        name,
        TransferOperation::Copy,
        TransferLocation::Provider {
            provider: "google_drive".to_owned(),
            account_id: account_id.clone(),
            path: RemotePath::parse(&file_id)
                .map_err(|_| "File identifier is invalid".to_owned())?,
        },
        TransferLocation::Provider {
            provider: "google_drive".to_owned(),
            account_id,
            path: RemotePath::parse(&parent_ref)
                .map_err(|_| "Destination folder is invalid".to_owned())?,
        },
    )
    .map_err(|error| error.to_string())?;
    let _ = require_completed(run_google_job(app, &state, job, None).await?)?;
    Ok(())
}

fn map_google_download_error(error: GoogleDriveError) -> String {
    match error {
        GoogleDriveError::InvalidId => "File identifier is invalid".to_owned(),
        GoogleDriveError::Cancelled => "Transfer cancelled".to_owned(),
        GoogleDriveError::Integrity => "Transfer integrity check failed".to_owned(),
        _ => "Google Drive download failed".to_owned(),
    }
}

async fn run_download(
    app: AppHandle,
    state: &AppState,
    account_id: String,
    file_id: String,
    file_name: String,
    size: Option<u64>,
    transfer_id: Option<String>,
) -> Result<DownloadResponse, String> {
    let client = google_client(state, &account_id)?;
    let directory = app
        .path()
        .download_dir()
        .map_err(|_| "Downloads folder is unavailable".to_owned())?;
    let checkpoint_dir = app
        .path()
        .app_data_dir()
        .map_err(|_| "Download checkpoint folder is unavailable".to_owned())?
        .join("partials");
    fs::create_dir_all(&checkpoint_dir)
        .map_err(|_| "Download checkpoint folder could not be created".to_owned())?;
    let resuming = transfer_id.is_some();
    let progress_id = transfer_id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let partial = partial_path(&checkpoint_dir, &progress_id)
        .map_err(|_| "Transfer identifier is invalid".to_owned())?;
    let resume_from = resume_offset(&partial, size, resuming);
    let progress_name = file_name.clone();
    let transfers = Arc::clone(&state.transfers);
    let database = Arc::clone(&state.database);
    let gate = Arc::new(TransferGate::new());
    if let Ok(mut controls) = state.controls.lock() {
        controls.insert(progress_id.clone(), Arc::clone(&gate));
    }
    transfer_start(
        &transfers,
        &database,
        &app,
        TransferStart {
            id: &progress_id,
            name: &progress_name,
            direction: "download",
            transferred: resume_from,
            total: size,
            account_id: &account_id,
            parent_id: None,
            file_id: Some(file_id.clone()),
            local_path: None,
        },
    );
    let progress_app = app.clone();
    let progress_transfers = Arc::clone(&transfers);
    let progress_database = Arc::clone(&database);
    let event_id = progress_id.clone();
    let progress_started = Instant::now();
    let mut last_percent = u64::MAX;
    let mut last_emit = Instant::now();
    let on_progress = move |transferred: u64, content_length: Option<u64>| {
        let total = content_length.or(size);
        let percent = total
            .filter(|value| *value > 0)
            .map(|value| transferred.saturating_mul(100) / value)
            .unwrap_or(u64::MAX);
        if percent != last_percent || last_emit.elapsed() >= Duration::from_millis(250) {
            last_percent = percent;
            last_emit = Instant::now();
            let elapsed = progress_started.elapsed().as_secs_f64();
            let speed = (elapsed > 0.0).then(|| (transferred as f64 / elapsed) as u64);
            transfer_update(
                &progress_transfers,
                &progress_database,
                &progress_app,
                &event_id,
                transferred,
                total,
                speed,
            );
        }
    };
    let control_gate = Arc::clone(&gate);
    let control = move || control_gate.wait().map_err(|_| GoogleDriveError::Cancelled);
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<SavedDownload, String> {
        let skip_download = resume_from > 0 && size.is_some_and(|total| resume_from == total);
        if !skip_download {
            let mut writer = if resume_from > 0 {
                std::fs::OpenOptions::new().append(true).open(&partial)
            } else {
                std::fs::File::create(&partial)
            }
            .map_err(|_| "Download checkpoint could not be written".to_owned())?;
            match client.download_file_range(
                &file_id,
                &mut writer,
                resume_from,
                size,
                on_progress,
                control,
            ) {
                Ok(_) => {
                    writer
                        .sync_all()
                        .map_err(|_| "Download checkpoint could not be written".to_owned())?;
                }
                Err(error) => {
                    let _ = writer.sync_all();
                    drop(writer);
                    if matches!(error, GoogleDriveError::Integrity) {
                        let _ = std::fs::remove_file(&partial);
                    }
                    return Err(map_google_download_error(error));
                }
            }
            drop(writer);
        }
        finalize_partial_download(&partial, &directory, &file_name).map_err(|error| match error {
            TransferError::Io(_) => "Downloads folder could not be written".to_owned(),
            TransferError::Write(_) => "Google Drive download failed".to_owned(),
        })
    })
    .await
    .map_err(|_| "Google Drive download failed".to_owned())
    .and_then(|result| result);
    match result {
        Ok(saved) => {
            remove_gate(state, &progress_id);
            transfer_finish(&transfers, &database, &app, &progress_id, "completed", None);
            Ok(DownloadResponse {
                file_name: saved.file_name,
                size: saved.size,
            })
        }
        Err(message) => {
            let cancelled = gate.is_cancelled();
            let (status, error) = if cancelled {
                ("cancelled", "Transfer cancelled".to_owned())
            } else {
                ("error", message)
            };
            remove_gate(state, &progress_id);
            transfer_finish(
                &transfers,
                &database,
                &app,
                &progress_id,
                status,
                Some(error.clone()),
            );
            Err(error)
        }
    }
}

#[tauri::command]
fn pause_transfer(
    app: AppHandle,
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), String> {
    let job_pause = state
        .job_pauses
        .lock()
        .ok()
        .and_then(|pauses| pauses.get(&transfer_id).cloned());
    if let Some(pause) = job_pause {
        pause.pause();
        return set_transfer_status(&state, &app, &transfer_id, "paused", None);
    }
    let gate = state
        .controls
        .lock()
        .map_err(|_| "Transfer controls are unavailable".to_owned())?
        .get(&transfer_id)
        .cloned()
        .ok_or_else(|| "Transfer is not active".to_owned())?;
    gate.pause();
    set_transfer_status(&state, &app, &transfer_id, "paused", None)
}

#[tauri::command]
fn resume_transfer(
    app: AppHandle,
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), String> {
    let job_pause = state
        .job_pauses
        .lock()
        .ok()
        .and_then(|pauses| pauses.get(&transfer_id).cloned());
    if let Some(pause) = job_pause {
        pause.resume();
        return set_transfer_status(&state, &app, &transfer_id, "running", None);
    }
    let gate = state
        .controls
        .lock()
        .map_err(|_| "Transfer controls are unavailable".to_owned())?
        .get(&transfer_id)
        .cloned()
        .ok_or_else(|| "Transfer is not active".to_owned())?;
    gate.resume();
    set_transfer_status(&state, &app, &transfer_id, "running", None)
}

#[tauri::command]
fn cancel_transfer(state: State<'_, AppState>, transfer_id: String) -> Result<(), String> {
    let job_cancel = state
        .job_cancellations
        .lock()
        .ok()
        .and_then(|callbacks| callbacks.get(&transfer_id).cloned());
    if let Some(cancel) = job_cancel {
        if let Ok(controls) = state.controls.lock() {
            if let Some(gate) = controls.get(&transfer_id) {
                gate.cancel();
            }
        }
        cancel.cancel();
        return Ok(());
    }
    let gate = state
        .controls
        .lock()
        .map_err(|_| "Transfer controls are unavailable".to_owned())?
        .get(&transfer_id)
        .cloned()
        .ok_or_else(|| "Transfer is not active".to_owned())?;
    gate.cancel();
    Ok(())
}

#[tauri::command]
async fn retry_transfer(
    app: AppHandle,
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), String> {
    let (job, row) = {
        let database = state
            .database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        (
            database
                .transfer_job(&transfer_id)
                .map_err(|_| "Account database is unavailable".to_owned())?,
            database
                .find_transfer(&transfer_id)
                .map_err(|_| "Account database is unavailable".to_owned())?,
        )
    };
    if let Some(job) = job {
        if matches!(
            job.status,
            TransferStatus::Queued | TransferStatus::Running | TransferStatus::Paused
        ) {
            return Err("Transfer is already active".to_owned());
        }
        if job.status == TransferStatus::Completed {
            return Err("Completed transfers cannot be retried".to_owned());
        }
        if is_google_job(&job) {
            let _ = require_completed(run_google_job(app, &state, job, None).await?)?;
            return Ok(());
        }
        if !is_local_job(&job) {
            return Err(
                "Only local and Google Drive transfers can be retried by this engine path"
                    .to_owned(),
            );
        }
        let _ = require_completed(run_local_job(app, &state, job).await?)?;
        return Ok(());
    }
    let row = row.ok_or_else(|| "Transfer was not found".to_owned())?;
    if row.status == "running" || row.status == "paused" {
        return Err("Transfer is already active".to_owned());
    }
    if row.status == "completed" {
        return Err("Completed transfers cannot be retried".to_owned());
    }
    let retry_id = row.id.clone();
    match row.direction.as_str() {
        "download" => {
            let file_id = row
                .file_id
                .ok_or_else(|| "Transfer metadata is incomplete".to_owned())?;
            let mut total = row.total;
            if let Ok(client) = google_client(&state, &row.account_id) {
                let lookup_id = file_id.clone();
                if let Ok(Ok(Some(remote_size))) =
                    tauri::async_runtime::spawn_blocking(move || client.file_size(&lookup_id)).await
                {
                    if total != Some(remote_size) {
                        if let Ok(data_dir) = app.path().app_data_dir() {
                            if let Ok(partial) = partial_path(&data_dir.join("partials"), &retry_id)
                            {
                                let _ = fs::remove_file(partial);
                            }
                        }
                        total = Some(remote_size);
                    }
                }
            }
            let _ = run_download(
                app,
                &state,
                row.account_id,
                file_id,
                row.name,
                total,
                Some(retry_id),
            )
            .await?;
        }
        "upload" => {
            let local_path = row
                .local_path
                .ok_or_else(|| "Transfer metadata is incomplete".to_owned())?;
            let local_path = std::path::PathBuf::from(local_path);
            let mut initial_transferred = row.transferred;
            if let Ok(metadata) = fs::metadata(&local_path) {
                if row.total.is_some_and(|total| metadata.len() != total) {
                    if let Ok(session_id) = upload_session_id(&retry_id) {
                        let _ = KeyringVault.remove(&session_id);
                    }
                    initial_transferred = 0;
                }
            }
            let _ = run_upload(
                app,
                &state,
                row.account_id,
                row.parent_id,
                local_path,
                row.name,
                Some(retry_id),
                initial_transferred,
            )
            .await?;
        }
        _ => return Err("Unsupported transfer direction".to_owned()),
    }
    Ok(())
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
fn get_local_root_status(state: State<'_, AppState>) -> Result<LocalRootStatus, String> {
    local_root_status(&state)
}

#[tauri::command]
async fn pick_local_root_folder(app: AppHandle) -> Result<Option<String>, String> {
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|_| "Folder picker could not be opened".to_owned())?;
    let Some(folder) = picked else {
        return Ok(None);
    };
    let path = folder
        .into_path()
        .map_err(|_| "Selected folder path is invalid".to_owned())?;
    Ok(Some(display_local_path(&path)))
}

#[tauri::command]
async fn set_local_root(
    state: State<'_, AppState>,
    path: String,
) -> Result<LocalRootStatus, String> {
    let path = path.trim().to_owned();
    if path.is_empty() {
        return Err("Enter or choose a local folder first".to_owned());
    }
    let provider = tauri::async_runtime::spawn_blocking(move || {
        LocalProvider::new(std::path::PathBuf::from(path))
    })
    .await
    .map_err(|_| "Local folder could not be checked".to_owned())?
    .map_err(|_| "Local folder could not be created or accessed".to_owned())?;
    let stored_path = display_local_path(provider.root());
    {
        let database = state
            .database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        database
            .set_setting(SETTING_LOCAL_ROOT, &stored_path)
            .map_err(|_| "Local root setting could not be saved".to_owned())?;
        database
            .save_account(
                LOCAL_ROOT_ACCOUNT_ID,
                "local",
                LOCAL_ROOT_ACCOUNT_ID,
                LOCAL_ROOT_CREDENTIAL_REFERENCE,
                "Local Storage",
            )
            .map_err(|_| "Local account could not be saved".to_owned())?;
        let root = StorageRoot::new(
            LOCAL_ROOT_ID,
            LOCAL_ROOT_MOUNT,
            "local",
            LOCAL_ROOT_ACCOUNT_ID,
            RemotePath::root(),
        )
        .map_err(|_| "Local storage root is invalid".to_owned())?;
        database
            .save_storage_root(&root)
            .map_err(|_| "Local storage root could not be saved".to_owned())?;
    }
    stop_running_webdav(&state).await;
    local_root_status(&state)
}

#[tauri::command]
async fn remove_local_root(state: State<'_, AppState>) -> Result<LocalRootStatus, String> {
    {
        let database = state
            .database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        database
            .delete_account(LOCAL_ROOT_ACCOUNT_ID)
            .map_err(|_| "Local account could not be removed".to_owned())?;
        database
            .delete_setting(SETTING_LOCAL_ROOT)
            .map_err(|_| "Local root setting could not be removed".to_owned())?;
    }
    stop_running_webdav(&state).await;
    local_root_status(&state)
}

#[tauri::command]
fn get_webdav_status(state: State<'_, AppState>) -> Result<WebDavStatus, String> {
    webdav_status(&state)
}

#[tauri::command]
async fn start_webdav(state: State<'_, AppState>, port: u16) -> Result<WebDavStatus, String> {
    if port == 0 {
        return Err("WebDAV port must be between 1 and 65535".to_owned());
    }
    if state
        .webdav
        .lock()
        .map_err(|_| "WebDAV server state is unavailable".to_owned())?
        .is_some()
    {
        return webdav_status(&state);
    }
    let (resolver, warnings) = build_vfs_resolver(&state)?;
    if resolver.mounts().is_empty() {
        return Err(
            "Connect a local folder or Google Drive account before starting WebDAV".to_owned(),
        );
    }
    let mut server = bind_loopback(resolver, port)
        .await
        .map_err(|error| format!("WebDAV server could not bind 127.0.0.1:{port}: {error}"))?;
    server.warnings = warnings;
    {
        let database = state
            .database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        database
            .set_setting(SETTING_WEBDAV_PORT, &port.to_string())
            .map_err(|_| "WebDAV port setting could not be saved".to_owned())?;
    }
    let mut server = Some(server);
    let existing = {
        let mut running = state
            .webdav
            .lock()
            .map_err(|_| "WebDAV server state is unavailable".to_owned())?;
        if let Some(existing) = running.as_ref() {
            Some(WebDavStatus {
                running: true,
                url: Some(format!("http://{}/", existing.addr)),
                token: existing.token(),
                port: existing.addr.port(),
                mounts: existing.mounts.clone(),
                warnings: existing.warnings.clone(),
            })
        } else {
            *running = server.take();
            None
        }
    };
    if let Some(status) = existing {
        if let Some(server) = server {
            server.shutdown().await;
        }
        return Ok(status);
    }
    webdav_status(&state)
}

#[tauri::command]
async fn stop_webdav(state: State<'_, AppState>) -> Result<WebDavStatus, String> {
    stop_running_webdav(&state).await;
    webdav_status(&state)
}

#[tauri::command]
fn rotate_webdav_token(state: State<'_, AppState>) -> Result<WebDavStatus, String> {
    {
        let running = state
            .webdav
            .lock()
            .map_err(|_| "WebDAV server state is unavailable".to_owned())?;
        let server = running
            .as_ref()
            .ok_or_else(|| "WebDAV server is not running".to_owned())?;
        server
            .auth
            .rotate()
            .map_err(|_| "WebDAV token could not be rotated".to_owned())?;
    }
    webdav_status(&state)
}

#[tauri::command]
async fn list_local_folder(
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<Vec<LocalEntryResponse>, String> {
    let provider = configured_local_provider(&state)?;
    let remote = local_remote_path(path.as_deref().unwrap_or(""))?;
    let entries = provider
        .list(&remote)
        .await
        .map_err(map_local_provider_error)?;
    Ok(entries.into_iter().map(local_entry_response).collect())
}

#[tauri::command]
async fn create_local_folder(
    state: State<'_, AppState>,
    parent_path: String,
    name: String,
) -> Result<(), String> {
    let provider = configured_local_provider(&state)?;
    let target = local_child_path(&parent_path, &name)?;
    provider
        .create_dir(&target)
        .await
        .map_err(map_local_provider_error)
}

#[tauri::command]
async fn rename_local_file(
    state: State<'_, AppState>,
    path: String,
    name: String,
) -> Result<(), String> {
    let provider = configured_local_provider(&state)?;
    let source = local_remote_path(&path)?;
    if source.is_root() {
        return Err("Local root cannot be renamed".to_owned());
    }
    let trimmed = path.trim_matches('/');
    let parent = trimmed
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("");
    let target = local_child_path(parent, &name)?;
    provider
        .rename(&source, &target)
        .await
        .map_err(map_local_provider_error)
}

#[tauri::command]
async fn delete_local_file(state: State<'_, AppState>, path: String) -> Result<(), String> {
    let provider = configured_local_provider(&state)?;
    let source = local_remote_path(&path)?;
    if source.is_root() {
        return Err("Local root cannot be deleted".to_owned());
    }
    provider
        .delete(&source)
        .await
        .map_err(map_local_provider_error)
}

#[tauri::command]
async fn upload_local_file(
    app: AppHandle,
    state: State<'_, AppState>,
    parent_path: String,
) -> Result<Option<LocalEntryResponse>, String> {
    let picker_app = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        picker_app.dialog().file().blocking_pick_file()
    })
    .await
    .map_err(|_| "File picker could not be opened".to_owned())?;
    let Some(file) = picked else {
        return Ok(None);
    };
    let source_path = file
        .into_path()
        .map_err(|_| "Selected file path is invalid".to_owned())?;
    let metadata =
        fs::metadata(&source_path).map_err(|_| "Selected file could not be read".to_owned())?;
    if !metadata.is_file() {
        return Err("Selected item is not a file".to_owned());
    }
    let file_name = source_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Selected file name is invalid".to_owned())?
        .to_owned();
    let provider = configured_local_provider(&state)?;
    let target = local_child_path(&parent_path, &file_name)?;
    match provider.stat(&target).await {
        Ok(_) => return Err("A file or folder with that name already exists".to_owned()),
        Err(ProviderError::NotFound) => {}
        Err(error) => return Err(map_local_provider_error(error)),
    }
    let job = TransferJob::new(
        Uuid::new_v4().to_string(),
        file_name,
        TransferOperation::Upload,
        TransferLocation::LocalFile(source_path),
        local_provider_endpoint(target.clone()),
    )
    .map_err(|error| error.to_string())?;
    let _ = require_completed(run_local_job(app, &state, job).await?)?;
    let entry = provider
        .stat(&target)
        .await
        .map_err(map_local_provider_error)?;
    Ok(Some(local_entry_response(entry)))
}

#[tauri::command]
async fn preview_local_file(
    state: State<'_, AppState>,
    path: String,
    size: Option<u64>,
) -> Result<tauri::ipc::Response, String> {
    if size.is_some_and(|size| size > MAX_PREVIEW_BYTES) {
        return Err("File is too large to preview. Download it instead.".to_owned());
    }
    let provider = configured_local_provider(&state)?;
    let source = local_remote_path(&path)?;
    if source.is_root() {
        return Err("Local root cannot be previewed".to_owned());
    }
    let metadata = provider
        .stat(&source)
        .await
        .map_err(map_local_provider_error)?;
    if metadata.is_directory {
        return Err("Folders cannot be previewed".to_owned());
    }
    if metadata.size.is_some_and(|size| size > MAX_PREVIEW_BYTES) {
        return Err("File is too large to preview. Download it instead.".to_owned());
    }
    let scope = CacheScope::new("local", LOCAL_ROOT_ACCOUNT_ID, LOCAL_ROOT_ID)
        .map_err(|_| "Local preview cache scope is invalid".to_owned())?;
    let cache_key = format!(
        "preview:{}:{}:{}",
        source.as_str(),
        metadata.size.unwrap_or(0),
        metadata.modified_at.unwrap_or(0)
    );
    let cache = Arc::clone(&state.cache);
    let database = Arc::clone(&state.database);
    let cache_scope = scope.clone();
    let lookup_key = cache_key.clone();
    let cached =
        tauri::async_runtime::spawn_blocking(move || -> Result<Option<Vec<u8>>, String> {
            let database = database
                .lock()
                .map_err(|_| "Account database is unavailable".to_owned())?;
            cache
                .get_content(&database, &cache_scope, &lookup_key)
                .map_err(|_| "Local preview cache failed".to_owned())
        })
        .await
        .map_err(|_| "Local preview cache failed".to_owned())??;
    if let Some(bytes) = cached {
        return Ok(tauri::ipc::Response::new(bytes));
    }
    let reader = provider
        .read(&source)
        .await
        .map_err(map_local_provider_error)?;
    let mut bytes = Vec::new();
    reader
        .take(MAX_PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| "Local preview failed".to_owned())?;
    if bytes.len() as u64 > MAX_PREVIEW_BYTES {
        return Err("File is too large to preview. Download it instead.".to_owned());
    }
    let cache = Arc::clone(&state.cache);
    let database = Arc::clone(&state.database);
    let bytes = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        if let Ok(database) = database.lock() {
            let _ = cache.store_content(&database, &scope, &cache_key, &bytes);
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| "Local preview cache failed".to_owned())??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
async fn download_local_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    name: String,
) -> Result<DownloadResponse, String> {
    let provider = configured_local_provider(&state)?;
    let source = local_remote_path(&path)?;
    if source.is_root() {
        return Err("Local root cannot be downloaded".to_owned());
    }
    let metadata = provider
        .stat(&source)
        .await
        .map_err(map_local_provider_error)?;
    if metadata.is_directory {
        return Err("Folders cannot be downloaded".to_owned());
    }
    let directory = app
        .path()
        .download_dir()
        .map_err(|_| "Downloads folder is unavailable".to_owned())?;
    let job = TransferJob::new(
        Uuid::new_v4().to_string(),
        name.clone(),
        TransferOperation::Download,
        local_provider_endpoint(source),
        TransferLocation::Downloads {
            directory,
            file_name: name.clone(),
        },
    )
    .map_err(|error| error.to_string())?;
    let completed = require_completed(run_local_job(app, &state, job).await?)?;
    let file_name = match completed.destination {
        TransferLocation::Downloads { file_name, .. } => file_name,
        _ => name,
    };
    Ok(DownloadResponse {
        file_name,
        size: completed.total.unwrap_or(completed.transferred),
    })
}

#[tauri::command]
async fn copy_local_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<LocalEntryResponse, String> {
    let provider = configured_local_provider(&state)?;
    let source = local_remote_path(&path)?;
    if source.is_root() {
        return Err("Local root cannot be copied".to_owned());
    }
    let metadata = provider
        .stat(&source)
        .await
        .map_err(map_local_provider_error)?;
    if metadata.is_directory {
        return Err("Folders cannot be copied yet".to_owned());
    }
    let trimmed = path.trim_matches('/');
    let (parent, source_name) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
    let source_path = std::path::Path::new(source_name);
    let stem = source_path
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "Local file name is invalid".to_owned())?;
    let extension = source_path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    let mut destination = None;
    for index in 0..1000 {
        let candidate = if index == 0 {
            format!("{stem} (copy){extension}")
        } else {
            format!("{stem} (copy {}){extension}", index + 1)
        };
        let target = local_child_path(parent, &candidate)?;
        match provider.stat(&target).await {
            Err(ProviderError::NotFound) => {
                destination = Some(target);
                break;
            }
            Ok(_) => continue,
            Err(error) => return Err(map_local_provider_error(error)),
        }
    }
    let target = destination.ok_or_else(|| "No free copy name is available".to_owned())?;
    let target_name = target
        .as_str()
        .rsplit('/')
        .next()
        .unwrap_or(source_name)
        .to_owned();
    let job = TransferJob::new(
        Uuid::new_v4().to_string(),
        target_name,
        TransferOperation::Copy,
        local_provider_endpoint(source),
        local_provider_endpoint(target.clone()),
    )
    .map_err(|error| error.to_string())?;
    let _ = require_completed(run_local_job(app, &state, job).await?)?;
    let entry = provider
        .stat(&target)
        .await
        .map_err(map_local_provider_error)?;
    Ok(local_entry_response(entry))
}

#[tauri::command]
fn list_transfers(state: State<'_, AppState>) -> Result<Vec<TransferProgressEvent>, String> {
    state
        .transfers
        .lock()
        .map(|list| list.clone())
        .map_err(|_| "Transfer list is unavailable".to_owned())
}

fn cleanup_finished_transfer_artifacts(app: &AppHandle, row: &TransferRow) {
    if row.direction == "upload" {
        if let Ok(session_id) = upload_session_id(&row.id) {
            let _ = KeyringVault.remove(&session_id);
        }
    }
    if row.direction == "download" {
        if let Ok(data_dir) = app.path().app_data_dir() {
            if let Ok(partial) = partial_path(&data_dir.join("partials"), &row.id) {
                let _ = fs::remove_file(partial);
            }
        }
    }
}

#[tauri::command]
fn clear_finished_transfers(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let cleared = {
        let database = state
            .database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        let rows = database
            .transfers()
            .map_err(|_| "Transfer history could not be loaded".to_owned())?;
        for row in rows.iter().filter(|row| {
            row.status != "queued" && row.status != "running" && row.status != "paused"
        }) {
            cleanup_finished_transfer_artifacts(&app, row);
            let _ = database.delete_transfer_artifact(&row.id, UPLOAD_SESSION_KIND);
        }
        database
            .clear_finished_transfers()
            .map_err(|_| "Transfer history could not be cleared".to_owned())?;
        rows.into_iter()
            .filter(|row| {
                row.status != "queued" && row.status != "running" && row.status != "paused"
            })
            .map(|row| row.id)
            .collect::<Vec<_>>()
    };
    let mut list = state
        .transfers
        .lock()
        .map_err(|_| "Transfer list is unavailable".to_owned())?;
    list.retain(|record| !cleared.contains(&record.id));
    Ok(())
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
    let scopes = env::var("DOCKDRIVE_GOOGLE_SCOPES").ok().map(|value| {
        value
            .split(|character: char| character == ',' || character.is_whitespace())
            .filter(|scope| !scope.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    });
    let mut flow = match scopes {
        Some(scopes) => GoogleOAuthFlow::with_scopes(client_id, client_secret, scopes),
        None => GoogleOAuthFlow::new(client_id, client_secret),
    }
    .map_err(|error| format!("Google OAuth configuration is invalid: {error}"))?;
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
    let refresh_token = match vault.load(&secret_id) {
        Ok(token) => Some(token),
        Err(VaultError::NotFound) => None,
        Err(_) => return Err("Credential vault is locked or unavailable".to_owned()),
    };
    if let Some(refresh_token) = refresh_token {
        revoke_refresh_token(&refresh_token)
            .map_err(|_| "Google token revocation failed. Account remains connected.".to_owned())?;
        vault
            .remove(&secret_id)
            .map_err(|_| "Google token was revoked but credential cleanup failed".to_owned())?;
    }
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
    let result = {
        let database = database
            .lock()
            .map_err(|_| "Account database is unavailable".to_owned())?;
        let result = database.save_google_account(
            &account_id,
            &credentials.provider_account_id,
            &reference,
            &credentials.email,
        );
        if result.is_ok() {
            let _ = ensure_google_storage_root(&database, &account_id);
        }
        result
    };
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
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            fs::create_dir_all(&data_dir)?;
            let database = Database::open(&data_dir.join("dockdrive.sqlite3"))?;
            database.recover_transfer_jobs()?;
            database.interrupt_running_transfers()?;
            let google_ids = database
                .google_accounts()?
                .into_iter()
                .map(|account| account.id)
                .collect::<Vec<_>>();
            for account_id in google_ids {
                let _ = ensure_google_storage_root(&database, &account_id);
            }
            let pending_local_jobs = database
                .transfer_jobs()?
                .into_iter()
                .filter(|job| {
                    (matches!(
                        job.status,
                        TransferStatus::Queued | TransferStatus::Interrupted
                    ) || (job.status == TransferStatus::Failed
                        && job.next_attempt_at.is_some()
                        && job.attempts < TRANSFER_MAX_ATTEMPTS))
                        && (is_local_job(job) || is_google_job(job))
                })
                .collect::<Vec<_>>();
            let initial_transfers = database
                .transfers()?
                .iter()
                .map(transfer_event_from_row)
                .collect();
            let transfers = Arc::new(Mutex::new(initial_transfers));
            let cache = Arc::new(CacheManager::new(
                data_dir.join("cache"),
                DEFAULT_CACHE_QUOTA_BYTES,
            )?);
            let _ = cleanup_transfer_artifacts(
                &data_dir.join("partials"),
                &database,
                &KeyringVault,
                SystemTime::now(),
                CleanupPolicy::default(),
            );
            let _ = cache.cleanup_stale(&database, Duration::from_secs(30 * 24 * 60 * 60));
            let scheduler = Arc::new(
                TransferScheduler::new(
                    RetryPolicy {
                        max_attempts: TRANSFER_MAX_ATTEMPTS,
                        base_delay: Duration::from_secs(1),
                        max_delay: Duration::from_secs(30),
                    },
                    ConcurrencyLimits {
                        global: 4,
                        per_provider: 2,
                    },
                )
                .with_observer(Arc::new(TauriJobObserver {
                    app: app.handle().clone(),
                    transfers: Arc::clone(&transfers),
                    speeds: Mutex::new(HashMap::new()),
                })),
            );
            app.manage(AppState {
                database: Arc::new(Mutex::new(database)),
                transfers,
                controls: Arc::new(Mutex::new(HashMap::new())),
                job_cancellations: Arc::new(Mutex::new(HashMap::new())),
                job_pauses: Arc::new(Mutex::new(HashMap::new())),
                scheduler,
                cache,
                webdav: Arc::new(Mutex::new(None)),
            });
            let resume_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                for job in pending_local_jobs {
                    let handle = resume_handle.clone();
                    tauri::async_runtime::spawn(async move {
                        let state = handle.state::<AppState>();
                        if is_google_job(&job) {
                            let _ = run_google_job(handle.clone(), &state, job, None).await;
                        } else {
                            let _ = run_local_job(handle.clone(), &state, job).await;
                        }
                    });
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_transfers,
            clear_finished_transfers,
            list_google_accounts,
            get_google_storage_quota,
            list_google_folder,
            create_google_folder,
            rename_google_file,
            trash_google_file,
            upload_google_file,
            download_google_file,
            copy_google_file,
            preview_google_file,
            retry_transfer,
            pause_transfer,
            resume_transfer,
            cancel_transfer,
            connect_google_drive,
            disconnect_google_drive,
            get_local_root_status,
            pick_local_root_folder,
            set_local_root,
            remove_local_root,
            get_webdav_status,
            start_webdav,
            stop_webdav,
            rotate_webdav_token,
            list_local_folder,
            create_local_folder,
            rename_local_file,
            delete_local_file,
            upload_local_file,
            download_local_file,
            copy_local_file,
            preview_local_file
        ])
        .run(tauri::generate_context!())
        .expect("error while running Dock Drive");
}

#[cfg(test)]
mod tests {
    use super::{
        google_mount_name, local_child_path, local_remote_path, transfer_event_from_row,
        TransferGate, TransferRow,
    };
    use std::sync::Arc;

    #[test]
    fn local_paths_stay_relative_and_reject_traversal() {
        assert_eq!(
            local_child_path("docs", "note.txt").unwrap().as_str(),
            "docs/note.txt"
        );
        assert_eq!(
            local_child_path("", "note.txt").unwrap().as_str(),
            "note.txt"
        );
        for name in ["", ".", "..", "a/b", "a\\b", "bad\nname"] {
            assert!(
                local_child_path("docs", name).is_err(),
                "name should be rejected: {name:?}"
            );
        }
        assert!(local_remote_path("").unwrap().is_root());
        assert!(local_remote_path("../escape").is_err());
        assert!(local_remote_path("docs/../escape").is_err());
        assert!(local_remote_path("docs/note.txt").is_ok());
    }

    #[test]
    fn google_mount_names_are_safe_and_stable() {
        assert_eq!(
            google_mount_name("A1B2C3D4-0000-0000-0000-000000000000"),
            "gdrive-a1b2c3d4"
        );
        assert_eq!(google_mount_name("---"), "gdrive-");
        assert!(google_mount_name("account/with\\bad")
            .chars()
            .all(|character| { character.is_ascii_alphanumeric() || character == '-' }));
    }

    #[test]
    fn transfer_rows_map_local_copy_and_legacy_google_events() {
        let local = transfer_event_from_row(&TransferRow {
            id: "copy-1".to_owned(),
            account_id: "local".to_owned(),
            parent_id: None,
            direction: "copy".to_owned(),
            provider: "local".to_owned(),
            name: "hello.txt".to_owned(),
            status: "queued".to_owned(),
            transferred: 0,
            total: Some(11),
            speed_bps: None,
            error: None,
            file_id: None,
            local_path: None,
        });
        assert_eq!(local.direction, "copy");
        assert_eq!(local.provider, "Local");
        assert_eq!(local.status, "queued");

        let legacy = transfer_event_from_row(&TransferRow {
            id: "google-1".to_owned(),
            account_id: "account-1".to_owned(),
            parent_id: Some("root".to_owned()),
            direction: "upload".to_owned(),
            provider: "Google Drive".to_owned(),
            name: "report.pdf".to_owned(),
            status: "running".to_owned(),
            transferred: 5,
            total: Some(42),
            speed_bps: Some(3),
            error: None,
            file_id: None,
            local_path: Some("C:\tmp\report.pdf".to_owned()),
        });
        assert_eq!(legacy.direction, "upload");
        assert_eq!(legacy.provider, "Google Drive");
        assert_eq!(legacy.status, "running");
    }

    #[test]
    fn paused_gate_resumes_waiters() {
        let gate = Arc::new(TransferGate::new());
        gate.pause();
        let waiter = {
            let gate = Arc::clone(&gate);
            std::thread::spawn(move || gate.wait())
        };
        gate.resume();
        assert_eq!(waiter.join().unwrap(), Ok(()));
    }

    #[test]
    fn cancelled_gate_aborts_waiters() {
        let gate = Arc::new(TransferGate::new());
        gate.pause();
        let waiter = {
            let gate = Arc::clone(&gate);
            std::thread::spawn(move || gate.wait())
        };
        gate.cancel();
        assert_eq!(waiter.join().unwrap(), Err(()));
        assert!(gate.is_cancelled());
    }
}
