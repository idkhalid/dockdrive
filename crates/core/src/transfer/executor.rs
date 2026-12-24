use super::{
    checksum::{ContentChecksums, ContentHasher},
    finalize_partial_download, partial_path, resume_offset,
    scheduler::{JobControl, JobFailure},
    TransferError, TransferJob, TransferLocation, TransferOperation,
};
use dockdrive_providers::{ByteRange, ProviderError, RemotePath, StorageProvider};
use std::{
    io,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, ReadBuf};

pub async fn execute_job(
    job: &TransferJob,
    control: &JobControl,
    provider: Arc<dyn StorageProvider>,
    checkpoint_dir: &Path,
) -> Result<(), JobFailure> {
    match job.operation {
        TransferOperation::Upload => execute_upload(job, control, provider).await,
        TransferOperation::Download => {
            execute_download(job, control, provider, checkpoint_dir).await
        }
        TransferOperation::Copy => execute_copy(job, control, provider).await,
    }
}

async fn execute_upload(
    job: &TransferJob,
    control: &JobControl,
    provider: Arc<dyn StorageProvider>,
) -> Result<(), JobFailure> {
    let (TransferLocation::LocalFile(source), TransferLocation::Provider { path, .. }) =
        (&job.source, &job.destination)
    else {
        return Err(JobFailure::Permanent(
            "Upload requires a local file and provider destination".to_owned(),
        ));
    };
    let metadata = tokio::fs::metadata(source)
        .await
        .map_err(|_| JobFailure::Permanent("Upload source file is unavailable".to_owned()))?;
    if !metadata.is_file() {
        return Err(JobFailure::Permanent(
            "Upload source is not a file".to_owned(),
        ));
    }
    let total = metadata.len();
    let file = tokio::fs::File::open(source)
        .await
        .map_err(|_| JobFailure::Permanent("Upload source file could not be opened".to_owned()))?;
    control.report_progress(0, Some(total));
    let hasher = Arc::new(Mutex::new(ContentHasher::new()));
    let reader = ProgressReader::new(
        file,
        0,
        Some(total),
        control.clone(),
        Some(Arc::clone(&hasher)),
    );
    let entry = provider
        .write(path, Box::pin(reader))
        .await
        .map_err(|error| map_provider_error(error, control))?;
    let hashes = finish_hasher(&hasher);
    verify_provider_checksum(&provider, path, &hashes, control).await?;
    control.set_checksum(Some(hashes.sha256_checksum()));
    let completed = entry.size.unwrap_or(total);
    control.report_progress(completed, Some(completed));
    Ok(())
}

async fn execute_download(
    job: &TransferJob,
    control: &JobControl,
    provider: Arc<dyn StorageProvider>,
    checkpoint_dir: &Path,
) -> Result<(), JobFailure> {
    let (
        TransferLocation::Provider { path: source, .. },
        TransferLocation::Downloads {
            directory,
            file_name,
        },
    ) = (&job.source, &job.destination)
    else {
        return Err(JobFailure::Permanent(
            "Download requires a provider source and Downloads destination".to_owned(),
        ));
    };
    let metadata = provider
        .stat(source)
        .await
        .map_err(|error| map_provider_error(error, control))?;
    if metadata.is_directory {
        return Err(JobFailure::Permanent(
            "Folders cannot be downloaded".to_owned(),
        ));
    }
    let total = metadata.size.or(job.total);
    let partial = partial_path(checkpoint_dir, &job.id)
        .map_err(|_| JobFailure::Permanent("Transfer identifier is invalid".to_owned()))?;
    if job.checkpoint.partial_path.as_deref() != Some(partial.as_path()) {
        control.set_checkpoint(Some(partial.clone()), None);
    }

    let mut resume_from = resume_offset(&partial, total, true);
    if resume_from > 0 && !provider.capabilities().range_reads {
        resume_from = 0;
    }
    let skip_download = resume_from > 0 && total.is_some_and(|total| resume_from == total);
    let mut hasher = ContentHasher::new();
    if resume_from > 0 {
        let mut existing = tokio::fs::File::open(&partial).await.map_err(|_| {
            JobFailure::Retryable("Download checkpoint could not be read".to_owned())
        })?;
        let mut remaining = resume_from;
        let mut buffer = [0_u8; 64 * 1024];
        while remaining > 0 {
            let want = remaining.min(buffer.len() as u64) as usize;
            let read = existing.read(&mut buffer[..want]).await.map_err(|_| {
                JobFailure::Retryable("Download checkpoint could not be read".to_owned())
            })?;
            if read == 0 {
                return Err(JobFailure::Retryable(
                    "Download checkpoint is incomplete".to_owned(),
                ));
            }
            hasher.update(&buffer[..read]);
            remaining -= read as u64;
        }
    }
    if !skip_download {
        let mut output = if resume_from > 0 {
            tokio::fs::OpenOptions::new()
                .append(true)
                .open(&partial)
                .await
        } else {
            tokio::fs::File::create(&partial).await
        }
        .map_err(|_| {
            JobFailure::Retryable("Download checkpoint could not be written".to_owned())
        })?;
        let mut stream = if resume_from > 0 {
            let range = ByteRange::new(resume_from, None)
                .map_err(|_| JobFailure::Permanent("Download range is invalid".to_owned()))?;
            provider
                .read_range(source, range)
                .await
                .map_err(|error| map_provider_error(error, control))?
        } else {
            provider
                .read(source)
                .await
                .map_err(|error| map_provider_error(error, control))?
        };
        let mut transferred = resume_from;
        control.report_progress(transferred, total);
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            if control.is_cancelled() {
                let _ = output.sync_all().await;
                return Err(JobFailure::Cancelled);
            }
            let read = stream.read(&mut buffer).await.map_err(|_| {
                if control.is_cancelled() {
                    JobFailure::Cancelled
                } else {
                    JobFailure::Retryable("Download stream failed".to_owned())
                }
            })?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read]).await.map_err(|_| {
                JobFailure::Retryable("Download checkpoint could not be written".to_owned())
            })?;
            hasher.update(&buffer[..read]);
            transferred += read as u64;
            control.report_progress(transferred, total);
        }
        output.sync_all().await.map_err(|_| {
            JobFailure::Retryable("Download checkpoint could not be written".to_owned())
        })?;
        drop(output);
        if let Some(total) = total {
            if transferred != total {
                return Err(JobFailure::Retryable(
                    "Download ended before expected size".to_owned(),
                ));
            }
        }
    }

    let hashes = hasher.finish();
    if let Err(error) = verify_provider_checksum(&provider, source, &hashes, control).await {
        if matches!(error, JobFailure::Permanent(_)) {
            let _ = tokio::fs::remove_file(&partial).await;
        }
        return Err(error);
    }
    control.set_checksum(Some(hashes.sha256_checksum()));

    let finalize_directory = directory.clone();
    let finalize_name = file_name.clone();
    let finalize_partial = partial.clone();
    let saved = tokio::task::spawn_blocking(move || {
        finalize_partial_download(&finalize_partial, &finalize_directory, &finalize_name)
    })
    .await
    .map_err(|_| JobFailure::Retryable("Download finalization failed".to_owned()))?
    .map_err(|error| match error {
        TransferError::Io(_) => {
            JobFailure::Retryable("Downloads folder could not be written".to_owned())
        }
        TransferError::Write(_) => JobFailure::Retryable("Download finalization failed".to_owned()),
    })?;
    control.set_destination(TransferLocation::Downloads {
        directory: directory.clone(),
        file_name: saved.file_name,
    });
    control.set_checkpoint(None, None);
    control.report_progress(saved.size, Some(saved.size));
    Ok(())
}

async fn execute_copy(
    job: &TransferJob,
    control: &JobControl,
    provider: Arc<dyn StorageProvider>,
) -> Result<(), JobFailure> {
    let (
        TransferLocation::Provider { path: source, .. },
        TransferLocation::Provider {
            path: destination, ..
        },
    ) = (&job.source, &job.destination)
    else {
        return Err(JobFailure::Permanent(
            "Copy requires provider source and destination".to_owned(),
        ));
    };
    let metadata = provider
        .stat(source)
        .await
        .map_err(|error| map_provider_error(error, control))?;
    if metadata.is_directory {
        return Err(JobFailure::Permanent(
            "Folders cannot be copied by this operation".to_owned(),
        ));
    }
    let total = metadata.size;
    control.report_progress(0, total);
    let reader = provider
        .read(source)
        .await
        .map_err(|error| map_provider_error(error, control))?;
    let hasher = Arc::new(Mutex::new(ContentHasher::new()));
    let reader = ProgressReader::new(reader, 0, total, control.clone(), Some(Arc::clone(&hasher)));
    let entry = provider
        .write(destination, Box::pin(reader))
        .await
        .map_err(|error| map_provider_error(error, control))?;
    let hashes = finish_hasher(&hasher);
    verify_provider_checksum(&provider, destination, &hashes, control).await?;
    control.set_checksum(Some(hashes.sha256_checksum()));
    let completed = entry.size.or(total).unwrap_or(0);
    control.report_progress(completed, Some(completed));
    Ok(())
}

fn finish_hasher(hasher: &Arc<Mutex<ContentHasher>>) -> ContentChecksums {
    let mut guard = hasher
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::mem::take(&mut *guard).finish()
}

async fn verify_provider_checksum(
    provider: &Arc<dyn StorageProvider>,
    path: &RemotePath,
    hashes: &ContentChecksums,
    control: &JobControl,
) -> Result<(), JobFailure> {
    if !provider.capabilities().checksums {
        return Ok(());
    }
    match provider.checksum(path).await {
        Ok(Some(expected)) => hashes.verify(&expected).map_err(|error| {
            JobFailure::Permanent(format!("Checksum verification failed: {error}"))
        }),
        Ok(None) => Ok(()),
        Err(error) => Err(map_provider_error(error, control)),
    }
}

fn map_provider_error(error: ProviderError, control: &JobControl) -> JobFailure {
    if control.is_cancelled() {
        return JobFailure::Cancelled;
    }
    match error {
        ProviderError::InvalidPath
        | ProviderError::InvalidRange
        | ProviderError::NotFound
        | ProviderError::AlreadyExists
        | ProviderError::Unsupported => JobFailure::Permanent(error.to_string()),
        ProviderError::OperationFailed => {
            JobFailure::Retryable("Provider operation failed".to_owned())
        }
    }
}

struct ProgressReader<R> {
    inner: R,
    transferred: u64,
    total: Option<u64>,
    control: JobControl,
    hasher: Option<Arc<Mutex<ContentHasher>>>,
}

impl<R> ProgressReader<R> {
    fn new(
        inner: R,
        transferred: u64,
        total: Option<u64>,
        control: JobControl,
        hasher: Option<Arc<Mutex<ContentHasher>>>,
    ) -> Self {
        Self {
            inner,
            transferred,
            total,
            control,
            hasher,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for ProgressReader<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.control.is_cancelled() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "transfer cancelled",
            )));
        }
        let before = buffer.filled().len();
        match Pin::new(&mut this.inner).poll_read(cx, buffer) {
            Poll::Ready(Ok(())) => {
                let read = buffer.filled().len().saturating_sub(before);
                if read > 0 {
                    if let Some(hasher) = &this.hasher {
                        hasher
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .update(&buffer.filled()[before..]);
                    }
                    this.transferred = this.transferred.saturating_add(read as u64);
                    this.control.report_progress(this.transferred, this.total);
                }
                Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::execute_job;
    use crate::transfer::{
        CancelToken, ConcurrencyLimits, FixedJitter, RetryPolicy, TransferJob, TransferJobStore,
        TransferLocation, TransferOperation, TransferScheduler, TransferStatus,
    };
    use dockdrive_providers::{local::LocalProvider, RemotePath, StorageProvider};
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct MemoryStore(Mutex<Vec<TransferJob>>);

    impl TransferJobStore for MemoryStore {
        fn save(&self, job: &TransferJob) -> Result<(), String> {
            self.0.lock().unwrap().push(job.clone());
            Ok(())
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "dockdrive-executor-{label}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn scheduler() -> TransferScheduler {
        TransferScheduler::new(
            RetryPolicy::new(2, Duration::from_millis(1), Duration::from_millis(4)).unwrap(),
            ConcurrencyLimits::new(2, 1).unwrap(),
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

    async fn read_all(provider: &LocalProvider, path: &str) -> Vec<u8> {
        let mut reader = provider
            .read(&RemotePath::parse(path).unwrap())
            .await
            .unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        bytes
    }

    #[tokio::test]
    async fn executes_local_upload_download_copy_through_scheduler() {
        let root = temp_dir("root");
        let source_dir = temp_dir("source");
        let downloads = temp_dir("downloads");
        let checkpoints = temp_dir("checkpoints");
        let provider = Arc::new(LocalProvider::new(&root).unwrap());
        provider
            .create_dir(&RemotePath::parse("docs").unwrap())
            .await
            .unwrap();

        let source_file = source_dir.join("hello.txt");
        std::fs::write(&source_file, b"hello world").unwrap();
        let upload = TransferJob::new(
            "upload-1",
            "hello.txt",
            TransferOperation::Upload,
            TransferLocation::LocalFile(source_file.clone()),
            provider_location("docs/hello.txt"),
        )
        .unwrap();
        let store = Arc::new(MemoryStore(Mutex::new(Vec::new())));
        let upload_provider = Arc::clone(&provider);
        let upload_checkpoints = checkpoints.clone();
        let result = scheduler()
            .run(upload, CancelToken::new(), store, move |job, control| {
                let provider = Arc::clone(&upload_provider);
                let checkpoints = upload_checkpoints.clone();
                async move { execute_job(&job, &control, provider, &checkpoints).await }
            })
            .await
            .unwrap();
        assert_eq!(
            result.status,
            TransferStatus::Completed,
            "error: {:?}",
            result.error
        );
        assert_eq!(
            result.checksum,
            Some(dockdrive_providers::Checksum::new(
                "sha256",
                "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
            ))
        );
        assert_eq!(read_all(&provider, "docs/hello.txt").await, b"hello world");

        let download = TransferJob::new(
            "download-1",
            "hello.txt",
            TransferOperation::Download,
            provider_location("docs/hello.txt"),
            TransferLocation::Downloads {
                directory: downloads.clone(),
                file_name: "hello.txt".to_owned(),
            },
        )
        .unwrap();
        let store = Arc::new(MemoryStore(Mutex::new(Vec::new())));
        let download_provider = Arc::clone(&provider);
        let download_checkpoints = checkpoints.clone();
        let result = scheduler()
            .run(download, CancelToken::new(), store, move |job, control| {
                let provider = Arc::clone(&download_provider);
                let checkpoints = download_checkpoints.clone();
                async move { execute_job(&job, &control, provider, &checkpoints).await }
            })
            .await
            .unwrap();
        assert_eq!(
            result.status,
            TransferStatus::Completed,
            "error: {:?}",
            result.error
        );
        assert_eq!(
            result.checksum,
            Some(dockdrive_providers::Checksum::new(
                "sha256",
                "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
            ))
        );
        assert_eq!(
            std::fs::read(downloads.join("hello.txt")).unwrap(),
            b"hello world"
        );
        assert!(matches!(
            result.destination,
            TransferLocation::Downloads { .. }
        ));

        let copy = TransferJob::new(
            "copy-1",
            "hello-copy.txt",
            TransferOperation::Copy,
            provider_location("docs/hello.txt"),
            provider_location("docs/hello-copy.txt"),
        )
        .unwrap();
        let store = Arc::new(MemoryStore(Mutex::new(Vec::new())));
        let copy_provider = Arc::clone(&provider);
        let copy_checkpoints = checkpoints.clone();
        let result = scheduler()
            .run(copy, CancelToken::new(), store, move |job, control| {
                let provider = Arc::clone(&copy_provider);
                let checkpoints = copy_checkpoints.clone();
                async move { execute_job(&job, &control, provider, &checkpoints).await }
            })
            .await
            .unwrap();
        assert_eq!(
            result.status,
            TransferStatus::Completed,
            "error: {:?}",
            result.error
        );
        assert_eq!(
            result.checksum,
            Some(dockdrive_providers::Checksum::new(
                "sha256",
                "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
            ))
        );
        assert_eq!(
            read_all(&provider, "docs/hello-copy.txt").await,
            b"hello world"
        );

        drop(provider);
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(source_dir).unwrap();
        std::fs::remove_dir_all(downloads).unwrap();
        std::fs::remove_dir_all(checkpoints).unwrap();
    }

    #[tokio::test]
    async fn download_resumes_from_validated_partial_checkpoint() {
        let root = temp_dir("resume-root");
        let downloads = temp_dir("resume-downloads");
        let checkpoints = temp_dir("resume-checkpoints");
        let provider = Arc::new(LocalProvider::new(&root).unwrap());
        provider
            .create_dir(&RemotePath::parse("docs").unwrap())
            .await
            .unwrap();
        let (mut writer, reader) = tokio::io::duplex(64);
        tokio::spawn(async move {
            writer.write_all(b"abcdefghij").await.unwrap();
        });
        provider
            .write(
                &RemotePath::parse("docs/data.bin").unwrap(),
                Box::pin(reader),
            )
            .await
            .unwrap();

        let job = TransferJob::new(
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
        let partial = crate::transfer::partial_path(&checkpoints, "resume-1").unwrap();
        std::fs::write(&partial, b"abcd").unwrap();
        let store = Arc::new(MemoryStore(Mutex::new(Vec::new())));
        let download_provider = Arc::clone(&provider);
        let download_checkpoints = checkpoints.clone();
        let result = scheduler()
            .run(job, CancelToken::new(), store, move |job, control| {
                let provider = Arc::clone(&download_provider);
                let checkpoints = download_checkpoints.clone();
                async move { execute_job(&job, &control, provider, &checkpoints).await }
            })
            .await
            .unwrap();
        assert_eq!(
            result.status,
            TransferStatus::Completed,
            "error: {:?}",
            result.error
        );
        assert_eq!(
            result.checksum,
            Some(dockdrive_providers::Checksum::new(
                "sha256",
                "72399361da6a7754fec986dca5b7cbaf1c810a28ded4abaf56b2106d06cb78b0"
            ))
        );
        assert_eq!(
            std::fs::read(downloads.join("data.bin")).unwrap(),
            b"abcdefghij"
        );
        assert!(!partial.exists());
        assert!(result.checkpoint.partial_path.is_none());

        drop(provider);
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(downloads).unwrap();
        std::fs::remove_dir_all(checkpoints).unwrap();
    }
}
