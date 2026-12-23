use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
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
