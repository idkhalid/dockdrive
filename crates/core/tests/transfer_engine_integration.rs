use dockdrive_core::{
    cache::{CacheKind, CacheManager, CacheScope},
    db::Database,
    transfer::{
        execute_job, partial_path, CancelToken, ConcurrencyLimits, FixedJitter, RetryPolicy,
        TransferJob, TransferJobStore, TransferLocation, TransferOperation, TransferScheduler,
        TransferStatus,
    },
};
use dockdrive_providers::{local::LocalProvider, RemotePath, StorageProvider};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tokio::io::AsyncWriteExt;

struct DatabaseStore(Arc<Mutex<Database>>);

impl TransferJobStore for DatabaseStore {
    fn save(&self, job: &TransferJob) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|_| "database unavailable".to_owned())?
            .save_transfer_job(job)
            .map_err(|_| "transfer persistence failed".to_owned())
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = std::env::temp_dir().join(format!(
        "dockdrive-integration-{label}-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn scheduler() -> TransferScheduler {
    TransferScheduler::new(
        RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(4),
        },
        ConcurrencyLimits {
            global: 2,
            per_provider: 1,
        },
    )
    .with_jitter(Box::new(FixedJitter(0.0)))
}

fn provider_location(path: &str) -> TransferLocation {
    TransferLocation::Provider {
        provider: "local".to_owned(),
        account_id: "local".to_owned(),
        path: RemotePath::parse(path).unwrap(),
    }
}

async fn provider_write(provider: &LocalProvider, path: &str, bytes: &'static [u8]) {
    let (mut writer, reader) = tokio::io::duplex(1024);
    tokio::spawn(async move {
        writer.write_all(bytes).await.unwrap();
    });
    provider
        .write(&RemotePath::parse(path).unwrap(), Box::pin(reader))
        .await
        .unwrap();
}

#[tokio::test]
async fn interrupted_download_recovers_after_restart_and_resumes_with_checksum() {
    let data = temp_dir("data");
    let root = temp_dir("root");
    let downloads = temp_dir("downloads");
    let checkpoints = temp_dir("checkpoints");
    let database_path = data.join("dockdrive.sqlite3");
    let provider = Arc::new(LocalProvider::new(&root).unwrap());
    provider
        .create_dir(&RemotePath::parse("docs").unwrap())
        .await
        .unwrap();
    provider_write(&provider, "docs/data.bin", b"abcdefghij").await;
    let partial = partial_path(&checkpoints, "resume-1").unwrap();
    std::fs::write(&partial, b"abcd").unwrap();

    {
        let database = Database::open(&database_path).unwrap();
        let mut job = TransferJob::new(
            "resume-1",
            "data.bin",
            TransferOperation::Download,
            provider_location("docs/data.bin"),
            TransferLocation::Downloads {
                directory: downloads.clone(),
                file_name: "data.bin".to_owned(),
            },
        )
        .unwrap();
        job.transition(TransferStatus::Running).unwrap();
        job.apply_progress(4, Some(10));
        job.checkpoint.partial_path = Some(partial.clone());
        database.save_transfer_job(&job).unwrap();
    }

    let database = Database::open(&database_path).unwrap();
    assert_eq!(database.recover_transfer_jobs().unwrap(), 1);
    let recovered = database.transfer_job("resume-1").unwrap().unwrap();
    assert_eq!(recovered.status, TransferStatus::Interrupted);
    assert_eq!(recovered.checkpoint.partial_path, Some(partial.clone()));
    let database = Arc::new(Mutex::new(database));
    let store: Arc<dyn TransferJobStore> = Arc::new(DatabaseStore(Arc::clone(&database)));
    let download_provider = Arc::clone(&provider);
    let run_checkpoints = checkpoints.clone();
    let result = scheduler()
        .run(recovered, CancelToken::new(), store, move |job, control| {
            let provider = Arc::clone(&download_provider);
            let checkpoints = run_checkpoints.clone();
            async move { execute_job(&job, &control, provider, &checkpoints).await }
        })
        .await
        .unwrap();

    assert_eq!(result.status, TransferStatus::Completed);
    assert_eq!(
        result
            .checksum
            .as_ref()
            .map(|checksum| checksum.value.as_str()),
        Some("72399361da6a7754fec986dca5b7cbaf1c810a28ded4abaf56b2106d06cb78b0")
    );
    assert_eq!(
        std::fs::read(downloads.join("data.bin")).unwrap(),
        b"abcdefghij"
    );
    assert!(!partial.exists());
    let persisted = database
        .lock()
        .unwrap()
        .transfer_job("resume-1")
        .unwrap()
        .unwrap();
    assert_eq!(persisted.status, TransferStatus::Completed);
    assert!(persisted.checkpoint.partial_path.is_none());

    drop(database);
    drop(provider);
    std::fs::remove_dir_all(data).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(downloads).unwrap();
    std::fs::remove_dir_all(checkpoints).unwrap();
}

#[tokio::test]
async fn upload_and_copy_jobs_use_persistent_store_and_checksums() {
    let data = temp_dir("upload-data");
    let root = temp_dir("upload-root");
    let source_dir = temp_dir("upload-source");
    let checkpoints = temp_dir("upload-checkpoints");
    let database_path = data.join("dockdrive.sqlite3");
    let database = Arc::new(Mutex::new(Database::open(&database_path).unwrap()));
    let provider = Arc::new(LocalProvider::new(&root).unwrap());
    provider
        .create_dir(&RemotePath::parse("docs").unwrap())
        .await
        .unwrap();
    let source_file = source_dir.join("hello.txt");
    std::fs::write(&source_file, b"hello world").unwrap();
    let store: Arc<dyn TransferJobStore> = Arc::new(DatabaseStore(Arc::clone(&database)));

    let upload = TransferJob::new(
        "upload-1",
        "hello.txt",
        TransferOperation::Upload,
        TransferLocation::LocalFile(source_file),
        provider_location("docs/hello.txt"),
    )
    .unwrap();
    let upload_provider = Arc::clone(&provider);
    let upload_checkpoints = checkpoints.clone();
    let uploaded = scheduler()
        .run(
            upload,
            CancelToken::new(),
            Arc::clone(&store),
            move |job, control| {
                let provider = Arc::clone(&upload_provider);
                let checkpoints = upload_checkpoints.clone();
                async move { execute_job(&job, &control, provider, &checkpoints).await }
            },
        )
        .await
        .unwrap();
    assert_eq!(uploaded.status, TransferStatus::Completed);
    assert_eq!(
        uploaded
            .checksum
            .as_ref()
            .map(|checksum| checksum.value.as_str()),
        Some("b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9")
    );

    let copy = TransferJob::new(
        "copy-1",
        "hello-copy.txt",
        TransferOperation::Copy,
        provider_location("docs/hello.txt"),
        provider_location("docs/hello-copy.txt"),
    )
    .unwrap();
    let copy_provider = Arc::clone(&provider);
    let copy_checkpoints = checkpoints.clone();
    let copied = scheduler()
        .run(copy, CancelToken::new(), store, move |job, control| {
            let provider = Arc::clone(&copy_provider);
            let checkpoints = copy_checkpoints.clone();
            async move { execute_job(&job, &control, provider, &checkpoints).await }
        })
        .await
        .unwrap();
    assert_eq!(copied.status, TransferStatus::Completed);
    {
        let database = database.lock().unwrap();
        assert_eq!(
            database.transfer_job("upload-1").unwrap().unwrap().status,
            TransferStatus::Completed
        );
        assert_eq!(
            database.transfer_job("copy-1").unwrap().unwrap().status,
            TransferStatus::Completed
        );
    }
    drop(database);
    drop(provider);
    for directory in [data, root, source_dir, checkpoints] {
        std::fs::remove_dir_all(directory).unwrap();
    }
}

#[test]
fn cache_entries_survive_database_reopen_and_expire_by_ttl() {
    let data = temp_dir("cache-data");
    let cache_root = temp_dir("cache-root");
    let database_path = data.join("dockdrive.sqlite3");
    let scope = CacheScope::new("local", "account", "root").unwrap();
    let now = SystemTime::now();

    {
        let database = Database::open(&database_path).unwrap();
        let manager = CacheManager::new(&cache_root, 12).unwrap();
        assert!(manager
            .store(&database, CacheKind::Content, &scope, "old", b"111111")
            .unwrap());
        assert!(manager
            .store(&database, CacheKind::Content, &scope, "fresh", b"222222")
            .unwrap());
        let old = database
            .cache_entry("local", "account", "root", "content", "old")
            .unwrap()
            .unwrap();
        database.touch_cache_entry(&old.id, 1).unwrap();
    }

    let database = Database::open(&database_path).unwrap();
    let manager = CacheManager::new(&cache_root, 12).unwrap();
    assert_eq!(
        manager.get_content(&database, &scope, "fresh").unwrap(),
        Some(b"222222".to_vec())
    );
    assert_eq!(
        manager
            .cleanup_stale(&database, Duration::from_secs(60))
            .unwrap(),
        1
    );
    assert_eq!(manager.get_content(&database, &scope, "old").unwrap(), None);
    assert!(now.elapsed().unwrap() < Duration::from_secs(60));
    drop(database);
    std::fs::remove_dir_all(data).unwrap();
    std::fs::remove_dir_all(cache_root).unwrap();
}
