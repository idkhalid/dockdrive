use crate::vfs::{ResolvedPath, VfsError, VfsResolver, VirtualPath};
use axum::{
    body::Body,
    extract::State,
    http::{header, Request, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    Router,
};
use bytes::{Buf, Bytes, BytesMut};
use dav_server::{
    davpath::DavPath,
    fakels::FakeLs,
    fs::{
        DavDirEntry, DavFile, DavFileSystem, DavMetaData, FsError, FsFuture, FsResult, FsStream,
        OpenOptions, ReadDirMeta,
    },
    DavHandler, DavMethod, DavMethodSet,
};
use dockdrive_providers::{
    ByteRange, Entry, ProviderError, ReadStream, RemotePath, StorageProvider,
};
use std::{
    fmt::{Debug, Formatter},
    io::SeekFrom,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    net::TcpListener,
    sync::{oneshot, Semaphore},
    task::JoinHandle,
};
use tower_http::{limit::RequestBodyLimitLayer, timeout::TimeoutLayer};

const MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_CONCURRENT_REQUESTS: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum WebDavError {
    #[error("failed to bind loopback WebDAV server")]
    Bind(#[source] std::io::Error),
    #[error("failed to generate WebDAV bearer token")]
    RandomSource,
}

#[derive(Clone)]
pub struct WebDavAuth {
    token: Arc<RwLock<Option<String>>>,
}

impl WebDavAuth {
    pub fn new() -> Result<Self, WebDavError> {
        Ok(Self {
            token: Arc::new(RwLock::new(Some(generate_token()?))),
        })
    }

    pub fn token(&self) -> Option<String> {
        read_token(&self.token)
    }

    pub fn rotate(&self) -> Result<String, WebDavError> {
        let token = generate_token()?;
        *write_token(&self.token) = Some(token.clone());
        Ok(token)
    }

    pub fn revoke(&self) {
        *write_token(&self.token) = None;
    }

    fn is_authorized(&self, request: &Request<Body>) -> bool {
        let Some(expected) = read_token(&self.token) else {
            return false;
        };
        let Some(header) = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
        else {
            return false;
        };
        let Some(actual) = header.strip_prefix("Bearer ") else {
            return false;
        };
        constant_time_eq(actual.as_bytes(), expected.as_bytes())
    }
}

fn generate_token() -> Result<String, WebDavError> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| WebDavError::RandomSource)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn read_token(lock: &RwLock<Option<String>>) -> Option<String> {
    lock.read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn write_token(lock: &RwLock<Option<String>>) -> std::sync::RwLockWriteGuard<'_, Option<String>> {
    lock.write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (left, right) in left.iter().zip(right) {
        difference |= left ^ right;
    }
    difference == 0
}

struct WebDavState {
    dav: DavHandler,
    auth: WebDavAuth,
    allowed_hosts: Vec<String>,
    concurrency: Arc<Semaphore>,
}

pub fn router(resolver: VfsResolver, auth: WebDavAuth, port: u16) -> Router {
    let fs = VfsDavFs::new(resolver);
    let mut methods = DavMethodSet::WEBDAV_RO;
    methods.add(DavMethod::Put);
    methods.add(DavMethod::MkCol);
    methods.add(DavMethod::Delete);
    methods.add(DavMethod::Move);
    methods.add(DavMethod::Copy);
    let dav = DavHandler::builder()
        .filesystem(Box::new(fs))
        .locksystem(FakeLs::new())
        .methods(methods)
        .build_handler();
    let state = Arc::new(WebDavState {
        dav,
        auth,
        allowed_hosts: allowed_hosts(port),
        concurrency: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
    });
    Router::new()
        .fallback(handle_request)
        .layer(RequestBodyLimitLayer::new(MAX_REQUEST_BYTES))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            REQUEST_TIMEOUT,
        ))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            limit_concurrency,
        ))
        .with_state(state)
}

fn allowed_hosts(port: u16) -> Vec<String> {
    ["127.0.0.1", "localhost", "[::1]"]
        .into_iter()
        .map(|host| format!("{host}:{port}"))
        .collect()
}

async fn limit_concurrency(
    State(state): State<Arc<WebDavState>>,
    request: Request<Body>,
    next: middleware::Next,
) -> Response {
    let Ok(_permit) = state.concurrency.clone().acquire_owned().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    next.run(request).await
}

async fn handle_request(State(state): State<Arc<WebDavState>>, request: Request<Body>) -> Response {
    if !state.auth.is_authorized(&request) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "Unauthorized",
        )
            .into_response();
    }
    if request.headers().contains_key(header::ORIGIN) || !host_is_allowed(&state, &request) {
        return (StatusCode::FORBIDDEN, "Forbidden").into_response();
    }
    let response = state.dav.handle(request).await;
    response.map(Body::new)
}

fn host_is_allowed(state: &WebDavState, request: &Request<Body>) -> bool {
    let Some(host) = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    state
        .allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(host))
}

pub struct RunningServer {
    pub addr: SocketAddr,
    pub auth: WebDavAuth,
    pub mounts: Vec<String>,
    pub warnings: Vec<String>,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl RunningServer {
    pub fn token(&self) -> Option<String> {
        self.auth.token()
    }

    pub async fn shutdown(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        let _ = self.task.await;
    }
}

pub async fn bind_loopback(resolver: VfsResolver, port: u16) -> Result<RunningServer, WebDavError> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .await
        .map_err(WebDavError::Bind)?;
    let addr = listener.local_addr().map_err(WebDavError::Bind)?;
    let auth = WebDavAuth::new()?;
    let mounts = resolver
        .mounts()
        .into_iter()
        .map(|root| root.name.clone())
        .collect();
    let app = router(resolver, auth.clone(), addr.port());
    let (shutdown, receiver) = oneshot::channel();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = receiver.await;
            })
            .await;
    });
    Ok(RunningServer {
        addr,
        auth,
        mounts,
        warnings: Vec::new(),
        shutdown: Some(shutdown),
        task,
    })
}

fn dav_path_to_virtual(path: &DavPath) -> FsResult<VirtualPath> {
    let raw = std::str::from_utf8(path.as_bytes()).map_err(|_| FsError::Forbidden)?;
    VirtualPath::parse(raw).map_err(|_| FsError::Forbidden)
}

fn map_vfs_error(error: VfsError) -> FsError {
    match error {
        VfsError::MountNotFound => FsError::NotFound,
        VfsError::InvalidPath | VfsError::NotMounted => FsError::Forbidden,
        _ => FsError::GeneralFailure,
    }
}

fn map_provider_error(error: ProviderError) -> FsError {
    match error {
        ProviderError::InvalidPath | ProviderError::InvalidRange => FsError::Forbidden,
        ProviderError::NotFound => FsError::NotFound,
        ProviderError::AlreadyExists => FsError::Exists,
        ProviderError::Unsupported => FsError::NotImplemented,
        ProviderError::OperationFailed => FsError::GeneralFailure,
    }
}

fn fnv1a(value: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[derive(Debug, Clone)]
struct VfsMeta {
    len: u64,
    is_dir: bool,
    modified_at: Option<u64>,
    etag: Option<String>,
}

impl VfsMeta {
    fn directory() -> Self {
        Self {
            len: 0,
            is_dir: true,
            modified_at: None,
            etag: None,
        }
    }

    fn from_entry(entry: &Entry) -> Self {
        let etag = (!entry.is_directory).then(|| {
            let id_hash = fnv1a(&entry.remote_id);
            let name_hash = fnv1a(&entry.name);
            format!("{:x}-{:x}{:x}", entry.size.unwrap_or(0), id_hash, name_hash)
        });
        Self {
            len: if entry.is_directory {
                0
            } else {
                entry.size.unwrap_or(0)
            },
            is_dir: entry.is_directory,
            modified_at: entry.modified_at,
            etag,
        }
    }
}

impl DavMetaData for VfsMeta {
    fn len(&self) -> u64 {
        self.len
    }

    fn modified(&self) -> FsResult<SystemTime> {
        Ok(self
            .modified_at
            .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap_or(SystemTime::UNIX_EPOCH))
    }

    fn is_dir(&self) -> bool {
        self.is_dir
    }

    fn is_symlink(&self) -> bool {
        false
    }

    fn etag(&self) -> Option<String> {
        self.etag.clone()
    }
}

struct VfsDirEntry {
    name: Vec<u8>,
    meta: VfsMeta,
}

impl DavDirEntry for VfsDirEntry {
    fn name(&self) -> Vec<u8> {
        self.name.clone()
    }

    fn metadata(&self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        let meta = self.meta.clone();
        Box::pin(async move { Ok(Box::new(meta) as Box<dyn DavMetaData>) })
    }
}

#[derive(Clone)]
pub struct VfsDavFs {
    resolver: VfsResolver,
}

impl VfsDavFs {
    pub fn new(resolver: VfsResolver) -> Self {
        Self { resolver }
    }

    fn resolve(&self, path: &DavPath) -> FsResult<(VirtualPath, ResolvedPath)> {
        let virtual_path = dav_path_to_virtual(path)?;
        if virtual_path.is_root() {
            return Err(FsError::Forbidden);
        }
        let resolved = self
            .resolver
            .resolve(&virtual_path)
            .map_err(map_vfs_error)?;
        Ok((virtual_path, resolved))
    }

    fn is_payload_path(virtual_path: &VirtualPath) -> bool {
        virtual_path.segments().count() > 1
    }
}

impl DavFileSystem for VfsDavFs {
    fn open<'a>(
        &'a self,
        path: &'a DavPath,
        options: OpenOptions,
    ) -> FsFuture<'a, Box<dyn DavFile>> {
        Box::pin(async move {
            let (virtual_path, resolved) = self.resolve(path)?;
            let provider = Arc::clone(&resolved.provider);
            let remote_path = resolved.remote_path.clone();

            if options.write {
                if !Self::is_payload_path(&virtual_path) {
                    return Err(FsError::Forbidden);
                }
                if options.create_new {
                    match provider.stat(&remote_path).await {
                        Ok(_) => return Err(FsError::Exists),
                        Err(ProviderError::NotFound) => {}
                        Err(error) => return Err(map_provider_error(error)),
                    }
                }
                let metadata = match provider.stat(&remote_path).await {
                    Ok(entry) if entry.is_directory => return Err(FsError::Forbidden),
                    Ok(entry) => VfsMeta::from_entry(&entry),
                    Err(ProviderError::NotFound) => VfsMeta {
                        len: 0,
                        is_dir: false,
                        modified_at: None,
                        etag: None,
                    },
                    Err(error) => return Err(map_provider_error(error)),
                };
                let (writer, reader) = tokio::io::duplex(64 * 1024);
                let write_provider = Arc::clone(&provider);
                let write_path = remote_path.clone();
                let task = tokio::spawn(async move {
                    write_provider.write(&write_path, Box::pin(reader)).await
                });
                return Ok(Box::new(VfsDavFile {
                    provider,
                    remote_path,
                    metadata,
                    mode: FileMode::Write {
                        writer: Some(writer),
                        task: Some(task),
                    },
                }) as Box<dyn DavFile>);
            }

            let entry = provider
                .stat(&remote_path)
                .await
                .map_err(map_provider_error)?;
            if entry.is_directory {
                return Err(FsError::Forbidden);
            }
            let reader = provider
                .read(&remote_path)
                .await
                .map_err(map_provider_error)?;
            Ok(Box::new(VfsDavFile {
                provider,
                remote_path,
                metadata: VfsMeta::from_entry(&entry),
                mode: FileMode::Read {
                    reader: tokio::sync::Mutex::new(Some(reader)),
                    position: 0,
                },
            }) as Box<dyn DavFile>)
        })
    }

    fn read_dir<'a>(
        &'a self,
        path: &'a DavPath,
        _meta: ReadDirMeta,
    ) -> FsFuture<'a, FsStream<Box<dyn DavDirEntry>>> {
        Box::pin(async move {
            let virtual_path = dav_path_to_virtual(path)?;
            if virtual_path.is_root() {
                let entries = self
                    .resolver
                    .mounts()
                    .into_iter()
                    .map(|root| {
                        Box::new(VfsDirEntry {
                            name: root.name.as_bytes().to_vec(),
                            meta: VfsMeta::directory(),
                        }) as Box<dyn DavDirEntry>
                    })
                    .collect::<Vec<_>>();
                return Ok(stream_entries(entries));
            }
            let resolved = self
                .resolver
                .resolve(&virtual_path)
                .map_err(map_vfs_error)?;
            let listed = resolved
                .provider
                .list(&resolved.remote_path)
                .await
                .map_err(map_provider_error)?;
            let entries = listed
                .iter()
                .map(|entry| {
                    Box::new(VfsDirEntry {
                        name: entry.name.as_bytes().to_vec(),
                        meta: VfsMeta::from_entry(entry),
                    }) as Box<dyn DavDirEntry>
                })
                .collect::<Vec<_>>();
            Ok(stream_entries(entries))
        })
    }

    fn metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        Box::pin(async move {
            let virtual_path = dav_path_to_virtual(path)?;
            if virtual_path.is_root() {
                return Ok(Box::new(VfsMeta::directory()) as Box<dyn DavMetaData>);
            }
            let resolved = self
                .resolver
                .resolve(&virtual_path)
                .map_err(map_vfs_error)?;
            let entry = resolved
                .provider
                .stat(&resolved.remote_path)
                .await
                .map_err(map_provider_error)?;
            Ok(Box::new(VfsMeta::from_entry(&entry)) as Box<dyn DavMetaData>)
        })
    }

    fn symlink_metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        self.metadata(path)
    }

    fn create_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let (virtual_path, resolved) = self.resolve(path)?;
            if !Self::is_payload_path(&virtual_path) {
                return Err(FsError::Exists);
            }
            resolved
                .provider
                .create_dir(&resolved.remote_path)
                .await
                .map_err(map_provider_error)
        })
    }

    fn remove_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        self.remove(path)
    }

    fn remove_file<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        self.remove(path)
    }

    fn remove_tree<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        self.remove(path)
    }

    fn rename<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let (from_virtual, from_resolved) = self.resolve(from)?;
            let (to_virtual, to_resolved) = self.resolve(to)?;
            if !Self::is_payload_path(&from_virtual) || !Self::is_payload_path(&to_virtual) {
                return Err(FsError::Forbidden);
            }
            if from_resolved.root.id != to_resolved.root.id {
                return Err(FsError::IsRemote);
            }
            from_resolved
                .provider
                .rename(&from_resolved.remote_path, &to_resolved.remote_path)
                .await
                .map_err(map_provider_error)
        })
    }

    fn copy<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let (from_virtual, from_resolved) = self.resolve(from)?;
            let (to_virtual, to_resolved) = self.resolve(to)?;
            if !Self::is_payload_path(&from_virtual) || !Self::is_payload_path(&to_virtual) {
                return Err(FsError::Forbidden);
            }
            let entry = from_resolved
                .provider
                .stat(&from_resolved.remote_path)
                .await
                .map_err(map_provider_error)?;
            if entry.is_directory {
                return Err(FsError::Forbidden);
            }
            let reader = from_resolved
                .provider
                .read(&from_resolved.remote_path)
                .await
                .map_err(map_provider_error)?;
            to_resolved
                .provider
                .write(&to_resolved.remote_path, reader)
                .await
                .map(|_| ())
                .map_err(map_provider_error)
        })
    }
}

impl VfsDavFs {
    fn remove<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let (virtual_path, resolved) = self.resolve(path)?;
            if !Self::is_payload_path(&virtual_path) {
                return Err(FsError::Forbidden);
            }
            resolved
                .provider
                .delete(&resolved.remote_path)
                .await
                .map_err(map_provider_error)
        })
    }
}

fn stream_entries(entries: Vec<Box<dyn DavDirEntry>>) -> FsStream<Box<dyn DavDirEntry>> {
    Box::pin(futures_util::stream::iter(
        entries.into_iter().map(Ok::<_, FsError>),
    ))
}

enum FileMode {
    Read {
        reader: tokio::sync::Mutex<Option<ReadStream>>,
        position: u64,
    },
    Write {
        writer: Option<DuplexStream>,
        task: Option<JoinHandle<Result<Entry, ProviderError>>>,
    },
}

struct VfsDavFile {
    provider: Arc<dyn StorageProvider>,
    remote_path: RemotePath,
    metadata: VfsMeta,
    mode: FileMode,
}

impl Debug for VfsDavFile {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VfsDavFile")
            .field("remote_path", &self.remote_path)
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

impl DavFile for VfsDavFile {
    fn metadata(&mut self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        let metadata = self.metadata.clone();
        Box::pin(async move { Ok(Box::new(metadata) as Box<dyn DavMetaData>) })
    }

    fn write_buf(&mut self, mut buf: Box<dyn Buf + Send>) -> FsFuture<'_, ()> {
        let length = buf.remaining();
        Box::pin(async move {
            if length == 0 {
                return Ok(());
            }
            let bytes = buf.copy_to_bytes(length);
            self.write_bytes(bytes).await
        })
    }

    fn write_bytes(&mut self, buf: Bytes) -> FsFuture<'_, ()> {
        Box::pin(async move {
            if buf.is_empty() {
                return Ok(());
            }
            let FileMode::Write { writer, .. } = &mut self.mode else {
                return Err(FsError::Forbidden);
            };
            let Some(writer) = writer.as_mut() else {
                return Err(FsError::GeneralFailure);
            };
            writer
                .write_all(&buf)
                .await
                .map_err(|_| FsError::GeneralFailure)?;
            self.metadata.len = self.metadata.len.saturating_add(buf.len() as u64);
            Ok(())
        })
    }

    fn read_bytes(&mut self, count: usize) -> FsFuture<'_, Bytes> {
        Box::pin(async move {
            let FileMode::Read { reader, position } = &mut self.mode else {
                return Err(FsError::Forbidden);
            };
            if count == 0 || self.metadata.len == 0 || *position >= self.metadata.len {
                return Ok(Bytes::new());
            }
            let target = count.min(64 * 1024) as u64;
            let target = target.min(self.metadata.len.saturating_sub(*position)) as usize;
            let mut bytes = BytesMut::with_capacity(target);
            let mut reader = reader.lock().await;
            while bytes.len() < target {
                let remaining = target - bytes.len();
                let mut chunk = vec![0_u8; remaining.min(16 * 1024)];
                let read = match reader.as_mut() {
                    Some(stream) => stream
                        .read(&mut chunk)
                        .await
                        .map_err(|_| FsError::GeneralFailure)?,
                    None => 0,
                };
                if read == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..read]);
                *position += read as u64;
            }
            Ok(bytes.freeze())
        })
    }

    fn seek(&mut self, pos: SeekFrom) -> FsFuture<'_, u64> {
        Box::pin(async move {
            let length = self.metadata.len;
            let current = match &self.mode {
                FileMode::Read { position, .. } => *position as i128,
                FileMode::Write { .. } => return Err(FsError::NotImplemented),
            };
            let target = match pos {
                SeekFrom::Start(offset) => offset as i128,
                SeekFrom::Current(delta) => current + i128::from(delta),
                SeekFrom::End(delta) => length as i128 + i128::from(delta),
            };
            if target < 0 || target > u64::MAX as i128 {
                return Err(FsError::GeneralFailure);
            }
            let target = target as u64;
            let provider = Arc::clone(&self.provider);
            let remote_path = self.remote_path.clone();
            let FileMode::Read { reader, position } = &mut self.mode else {
                return Err(FsError::NotImplemented);
            };
            if target == *position {
                return Ok(target);
            }
            let mut reader = reader.lock().await;
            if target >= length {
                *reader = None;
                *position = target;
                return Ok(target);
            }
            *reader = Some(if target == 0 {
                provider
                    .read(&remote_path)
                    .await
                    .map_err(map_provider_error)?
            } else if provider.capabilities().range_reads {
                let range = ByteRange::new(target, None).map_err(|_| FsError::Forbidden)?;
                provider
                    .read_range(&remote_path, range)
                    .await
                    .map_err(map_provider_error)?
            } else {
                return Err(FsError::NotImplemented);
            });
            *position = target;
            Ok(target)
        })
    }

    fn flush(&mut self) -> FsFuture<'_, ()> {
        Box::pin(async move {
            let FileMode::Write { writer, task } = &mut self.mode else {
                return Ok(());
            };
            drop(writer.take());
            if let Some(task) = task.take() {
                let entry = task
                    .await
                    .map_err(|_| FsError::GeneralFailure)?
                    .map_err(map_provider_error)?;
                self.metadata = VfsMeta::from_entry(&entry);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{bind_loopback, WebDavAuth};
    use crate::vfs::{StorageRoot, VfsResolver};
    use dockdrive_providers::{local::LocalProvider, RemotePath, StorageProvider};
    use std::sync::Arc;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };

    fn temp_root(label: &str) -> std::path::PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "dockdrive-webdav-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    fn resolver_with_local(root: &std::path::Path) -> VfsResolver {
        let provider = Arc::new(LocalProvider::new(root).unwrap());
        let mut resolver = VfsResolver::new();
        resolver
            .mount(
                StorageRoot::new("root-1", "local", "local", "account-1", RemotePath::root())
                    .unwrap(),
                provider,
            )
            .unwrap();
        resolver
    }

    async fn request(
        addr: std::net::SocketAddr,
        host: &str,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, String, Vec<u8>) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut payload =
            format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        for (name, value) in headers {
            payload.push_str(&format!("{name}: {value}\r\n"));
        }
        payload.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
        stream.write_all(payload.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let split = response
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap();
        let head = String::from_utf8_lossy(&response[..split]).to_string();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (
            status,
            head.to_ascii_lowercase(),
            response[split + 4..].to_vec(),
        )
    }

    #[test]
    fn auth_tokens_are_long_and_rotate_and_revoke() {
        let auth = WebDavAuth::new().unwrap();
        let first = auth.token().unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let second = auth.rotate().unwrap();
        assert_ne!(first, second);
        assert_eq!(auth.token().unwrap(), second);
        auth.revoke();
        assert!(auth.token().is_none());
    }

    #[tokio::test]
    async fn webdav_requires_auth_host_and_serves_ranges_and_crud() {
        let root = temp_root("crud");
        let provider = LocalProvider::new(&root).unwrap();
        let write_path = RemotePath::parse("hello.txt").unwrap();
        let (mut writer, reader) = tokio::io::duplex(64);
        tokio::spawn(async move {
            writer.write_all(b"hello world").await.unwrap();
        });
        provider.write(&write_path, Box::pin(reader)).await.unwrap();

        let server = bind_loopback(resolver_with_local(&root), 0).await.unwrap();
        assert!(server.addr.ip().is_loopback());
        let host = format!("127.0.0.1:{}", server.addr.port());
        let token = server.token().unwrap();
        let auth_header = format!("Bearer {token}");

        let (status, _, _) = request(server.addr, &host, "GET", "/local/hello.txt", &[], b"").await;
        assert_eq!(status, 401);

        let (status, _, _) = request(
            server.addr,
            "evil.example",
            "GET",
            "/local/hello.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 403);

        let (status, _, _) = request(
            server.addr,
            &host,
            "GET",
            "/local/hello.txt",
            &[
                ("Authorization", &auth_header),
                ("Origin", "https://evil.example"),
            ],
            b"",
        )
        .await;
        assert_eq!(status, 403);

        let (status, _, body) = request(
            server.addr,
            &host,
            "GET",
            "/local/hello.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body, b"hello world");

        let (status, head, body) = request(
            server.addr,
            &host,
            "GET",
            "/local/hello.txt",
            &[("Authorization", &auth_header), ("Range", "bytes=6-10")],
            b"",
        )
        .await;
        assert_eq!(status, 206);
        assert!(head.contains("content-range: bytes 6-10/11"));
        assert_eq!(body, b"world");

        let (status, _, body) = request(
            server.addr,
            &host,
            "PROPFIND",
            "/",
            &[("Authorization", &auth_header), ("Depth", "1")],
            b"",
        )
        .await;
        assert_eq!(status, 207);
        assert!(String::from_utf8_lossy(&body).contains("local"));

        let (status, _, _) = request(
            server.addr,
            &host,
            "PUT",
            "/local/new.txt",
            &[("Authorization", &auth_header)],
            b"new file",
        )
        .await;
        assert!(matches!(status, 201 | 204));
        let (status, _, body) = request(
            server.addr,
            &host,
            "GET",
            "/local/new.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body, b"new file");

        let (status, _, _) = request(
            server.addr,
            &host,
            "COPY",
            "/local/new.txt",
            &[
                ("Authorization", &auth_header),
                ("Destination", &format!("http://{host}/local/copied.txt")),
            ],
            b"",
        )
        .await;
        assert_eq!(status, 201);
        let (status, _, body) = request(
            server.addr,
            &host,
            "GET",
            "/local/copied.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body, b"new file");
        let (status, _, _) = request(
            server.addr,
            &host,
            "DELETE",
            "/local/copied.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 204);

        let (status, _, _) = request(
            server.addr,
            &host,
            "MKCOL",
            "/local/newdir",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 201);

        let (status, _, _) = request(
            server.addr,
            &host,
            "MOVE",
            "/local/new.txt",
            &[
                ("Authorization", &auth_header),
                (
                    "Destination",
                    &format!("http://{host}/local/newdir/moved.txt"),
                ),
            ],
            b"",
        )
        .await;
        assert_eq!(status, 201);
        let (status, _, body) = request(
            server.addr,
            &host,
            "GET",
            "/local/newdir/moved.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 200);
        assert_eq!(body, b"new file");

        let (status, _, _) = request(
            server.addr,
            &host,
            "DELETE",
            "/local/newdir/moved.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 204);

        let rotated = server.auth.rotate().unwrap();
        let (status, _, _) = request(
            server.addr,
            &host,
            "GET",
            "/local/hello.txt",
            &[("Authorization", &auth_header)],
            b"",
        )
        .await;
        assert_eq!(status, 401);
        let rotated_header = format!("Bearer {rotated}");
        let (status, _, _) = request(
            server.addr,
            &host,
            "GET",
            "/local/hello.txt",
            &[("Authorization", &rotated_header)],
            b"",
        )
        .await;
        assert_eq!(status, 200);
        server.auth.revoke();
        let (status, _, _) = request(
            server.addr,
            &host,
            "GET",
            "/local/hello.txt",
            &[("Authorization", &rotated_header)],
            b"",
        )
        .await;
        assert_eq!(status, 401);

        server.shutdown().await;
        std::fs::remove_dir_all(root).unwrap();
    }
}
