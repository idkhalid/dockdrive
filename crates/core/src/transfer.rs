use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncRead;

pub mod checksum;
pub mod cleanup;
pub mod executor;
pub mod job;
pub mod scheduler;

pub use checksum::{ChecksumError, ContentChecksums, ContentHasher};
pub use cleanup::{
    cleanup_transfer_artifacts, unix_micros, CleanupError, CleanupPolicy, CleanupReport,
    UPLOAD_SESSION_KIND,
};
pub use executor::execute_job;
pub use job::{
    TransferCheckpoint, TransferJob, TransferJobError, TransferLocation, TransferOperation,
    TransferStateError, TransferStatus,
};
pub use scheduler::{
    CancelToken, ConcurrencyGate, ConcurrencyLimits, ConcurrencyPermit, FixedJitter, Jitter,
    JobControl, JobFailure, NoopJobStore, RandomJitter, RetryPolicy, SchedulerError,
    TransferJobObserver, TransferJobStore, TransferScheduler,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedDownload {
    pub file_name: String,
    pub size: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("local download could not be written")]
    Io(#[source] io::Error),
    #[error("provider download failed: {0}")]
    Write(String),
}

pub fn save_download<E: std::fmt::Display>(
    directory: &Path,
    file_name: &str,
    write: impl FnOnce(&mut File) -> Result<u64, E>,
) -> Result<SavedDownload, TransferError> {
    fs::create_dir_all(directory).map_err(TransferError::Io)?;
    let safe_name = sanitize_file_name(file_name);
    let destination = unique_destination(directory, &safe_name);
    let (temp_path, mut file) = create_temp_file(directory).map_err(TransferError::Io)?;

    let size = match write(&mut file) {
        Ok(size) => size,
        Err(error) => {
            drop(file);
            let _ = fs::remove_file(&temp_path);
            return Err(TransferError::Write(error.to_string()));
        }
    };
    if let Err(error) = file.sync_all() {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(TransferError::Io(error));
    }
    drop(file);

    if let Err(error) = fs::rename(&temp_path, &destination) {
        let _ = fs::remove_file(&temp_path);
        return Err(TransferError::Io(error));
    }

    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&safe_name)
        .to_owned();
    Ok(SavedDownload { file_name, size })
}

pub async fn save_download_async<R: AsyncRead + Unpin>(
    directory: &Path,
    file_name: &str,
    mut reader: R,
) -> Result<SavedDownload, TransferError> {
    tokio::fs::create_dir_all(directory)
        .await
        .map_err(TransferError::Io)?;
    let safe_name = sanitize_file_name(file_name);
    let destination = unique_destination(directory, &safe_name);
    let (temp_path, mut file) = create_temp_file_async(directory)
        .await
        .map_err(TransferError::Io)?;
    let result = async {
        let size = tokio::io::copy(&mut reader, &mut file).await?;
        file.sync_all().await?;
        Ok::<u64, io::Error>(size)
    }
    .await;
    let size = match result {
        Ok(size) => size,
        Err(error) => {
            drop(file);
            let _ = tokio::fs::remove_file(&temp_path).await;
            return Err(TransferError::Io(error));
        }
    };
    drop(file);
    if let Err(error) = tokio::fs::rename(&temp_path, &destination).await {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return Err(TransferError::Io(error));
    }
    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&safe_name)
        .to_owned();
    Ok(SavedDownload { file_name, size })
}

pub fn partial_path(directory: &Path, id: &str) -> Result<PathBuf, TransferError> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(TransferError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid transfer identifier",
        )));
    }
    Ok(directory.join(format!("{id}.part")))
}

pub fn resume_offset(partial: &Path, expected_total: Option<u64>, allow_resume: bool) -> u64 {
    if !allow_resume {
        return 0;
    }
    let Some(total) = expected_total else {
        return 0;
    };
    match fs::metadata(partial) {
        Ok(metadata) if metadata.is_file() && metadata.len() > 0 && metadata.len() <= total => {
            metadata.len()
        }
        _ => 0,
    }
}

pub fn finalize_partial_download(
    partial: &Path,
    directory: &Path,
    file_name: &str,
) -> Result<SavedDownload, TransferError> {
    fs::create_dir_all(directory).map_err(TransferError::Io)?;
    let size = fs::metadata(partial).map_err(TransferError::Io)?.len();
    let safe_name = sanitize_file_name(file_name);
    let destination = unique_destination(directory, &safe_name);

    if fs::rename(partial, &destination).is_ok() {
        let file_name = destination
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&safe_name)
            .to_owned();
        return Ok(SavedDownload { file_name, size });
    }

    let (temp_path, mut temp_file) = create_temp_file(directory).map_err(TransferError::Io)?;
    let copy_result = (|| -> io::Result<u64> {
        let mut source = File::open(partial)?;
        let copied = io::copy(&mut source, &mut temp_file)?;
        temp_file.sync_all()?;
        Ok(copied)
    })();
    drop(temp_file);
    let copied = match copy_result {
        Ok(copied) => copied,
        Err(error) => {
            let _ = fs::remove_file(&temp_path);
            return Err(TransferError::Io(error));
        }
    };
    if let Err(error) = fs::rename(&temp_path, &destination) {
        let _ = fs::remove_file(&temp_path);
        return Err(TransferError::Io(error));
    }
    let _ = fs::remove_file(partial);
    let file_name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&safe_name)
        .to_owned();
    Ok(SavedDownload {
        file_name,
        size: copied,
    })
}

pub fn sanitize_file_name(name: &str) -> String {
    let mut sanitized: String = name
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    sanitized = sanitized
        .trim()
        .trim_matches(|character| character == '.' || character == ' ')
        .chars()
        .take(200)
        .collect();
    if sanitized.is_empty() {
        sanitized = "download".to_owned();
    }

    let stem = sanitized
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        sanitized.insert(0, '_');
    }
    sanitized
}

fn unique_destination(directory: &Path, name: &str) -> PathBuf {
    let candidate = directory.join(name);
    if !candidate.exists() {
        return candidate;
    }

    let path = Path::new(name);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(name);
    let extension = path.extension().and_then(|value| value.to_str());
    for index in 1..10_000 {
        let file_name = match extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = directory.join(file_name);
        if !candidate.exists() {
            return candidate;
        }
    }

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    directory.join(format!("{nonce}-{name}"))
}

async fn create_temp_file_async(directory: &Path) -> io::Result<(PathBuf, tokio::fs::File)> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for attempt in 0..100 {
        let path = directory.join(format!(
            ".dockdrive-{}-{nonce}-{attempt}.part",
            std::process::id()
        ));
        match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create temporary download file",
    ))
}

fn create_temp_file(directory: &Path) -> io::Result<(PathBuf, File)> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for attempt in 0..100 {
        let path = directory.join(format!(
            ".dockdrive-{}-{nonce}-{attempt}.part",
            std::process::id()
        ));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "temporary file could not be created",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "dockdrive-test-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn sanitizes_unsafe_file_names() {
        assert_eq!(sanitize_file_name("../../evil.txt"), "_.._evil.txt");
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("   "), "download");
        assert_eq!(sanitize_file_name("report.pdf"), "report.pdf");
    }

    #[test]
    fn saves_download_and_avoids_overwrite() {
        let directory = temp_dir("save");
        let first = save_download(
            &directory,
            "report.txt",
            |file| -> Result<u64, &'static str> {
                file.write_all(b"hello").map_err(|_| "write")?;
                Ok(5)
            },
        )
        .unwrap();
        let second = save_download(
            &directory,
            "report.txt",
            |file| -> Result<u64, &'static str> {
                file.write_all(b"world!").map_err(|_| "write")?;
                Ok(6)
            },
        )
        .unwrap();

        assert_eq!(first.file_name, "report.txt");
        assert_eq!(first.size, 5);
        assert_eq!(second.file_name, "report (1).txt");
        assert_eq!(
            fs::read_to_string(directory.join("report.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            fs::read_to_string(directory.join("report (1).txt")).unwrap(),
            "world!"
        );
        assert!(fs::read_dir(&directory).unwrap().all(|entry| !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".part")));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn checks_partial_checkpoints_and_finalizes_files() {
        let directory = temp_dir("partial");
        let partial_dir = directory.join("partials");
        fs::create_dir_all(&partial_dir).unwrap();
        let partial = super::partial_path(&partial_dir, "transfer-1").unwrap();
        fs::write(&partial, b"partial-data").unwrap();

        assert_eq!(super::resume_offset(&partial, Some(20), true), 12);
        assert_eq!(super::resume_offset(&partial, Some(10), true), 0);
        assert_eq!(super::resume_offset(&partial, Some(20), false), 0);
        assert_eq!(super::resume_offset(&partial, None, true), 0);
        assert!(super::partial_path(&partial_dir, "../escape").is_err());

        let downloads = directory.join("downloads");
        let saved = super::finalize_partial_download(&partial, &downloads, "report.txt").unwrap();
        assert_eq!(saved.file_name, "report.txt");
        assert_eq!(saved.size, 12);
        assert!(!partial.exists());
        assert_eq!(
            fs::read_to_string(downloads.join("report.txt")).unwrap(),
            "partial-data"
        );
        fs::write(&partial, b"second").unwrap();
        let second = super::finalize_partial_download(&partial, &downloads, "report.txt").unwrap();
        assert_eq!(second.file_name, "report (1).txt");
        fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn async_download_saves_and_avoids_overwrite() {
        let directory = temp_dir("async-save");
        let first = save_download_async(&directory, "report.txt", &b"hello"[..])
            .await
            .unwrap();
        let second = save_download_async(&directory, "report.txt", &b"world!"[..])
            .await
            .unwrap();
        assert_eq!(first.file_name, "report.txt");
        assert_eq!(first.size, 5);
        assert_eq!(second.file_name, "report (1).txt");
        assert_eq!(second.size, 6);
        assert_eq!(
            fs::read_to_string(directory.join("report.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            fs::read_to_string(directory.join("report (1).txt")).unwrap(),
            "world!"
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failed_download_leaves_no_partial_file() {
        let directory = temp_dir("fail");
        let result = save_download(
            &directory,
            "broken.bin",
            |file| -> Result<u64, &'static str> {
                file.write_all(b"partial").map_err(|_| "write")?;
                Err("network")
            },
        );

        assert!(matches!(result, Err(TransferError::Write(_))));
        assert!(fs::read_dir(&directory).unwrap().next().is_none());
        fs::remove_dir_all(directory).unwrap();
    }
}
