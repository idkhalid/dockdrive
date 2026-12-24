use crate::db::Database;
use crate::vault::{SecretId, Vault, VaultError};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const UPLOAD_SESSION_KIND: &str = "upload_session";

#[derive(Debug, Clone, Copy)]
pub struct CleanupPolicy {
    pub artifact_ttl: Duration,
}

impl Default for CleanupPolicy {
    fn default() -> Self {
        Self {
            artifact_ttl: Duration::from_secs(7 * 24 * 60 * 60),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub partials_removed: usize,
    pub sessions_removed: usize,
    pub artifacts_pruned: usize,
    pub skipped_sessions: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum CleanupError {
    #[error("cleanup I/O failed")]
    Io(#[from] std::io::Error),
    #[error("cleanup database failed")]
    Database(#[from] rusqlite::Error),
}

pub fn unix_micros(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_micros().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

pub fn cleanup_transfer_artifacts(
    partial_dir: &Path,
    database: &Database,
    vault: &dyn Vault,
    now: SystemTime,
    policy: CleanupPolicy,
) -> Result<CleanupReport, CleanupError> {
    let mut report = CleanupReport::default();
    let statuses = database
        .transfers()?
        .into_iter()
        .map(|row| (row.id, row.status))
        .collect::<HashMap<_, _>>();
    let now_micros = unix_micros(now);
    let ttl_micros = policy.artifact_ttl.as_micros().min(i64::MAX as u128) as i64;
    let cutoff = now_micros.saturating_sub(ttl_micros);

    for artifact in database.transfer_artifacts()? {
        let status = statuses.get(&artifact.transfer_id).map(String::as_str);
        let active = status.is_some_and(is_active_status);
        let orphan = status.is_none();
        let completed = status == Some("completed");
        let expired = artifact.updated_at < cutoff;
        if !orphan && !completed && (active || !expired) {
            continue;
        }
        let Ok(secret_id) = SecretId::parse(artifact.reference.clone()) else {
            report.skipped_sessions += 1;
            continue;
        };
        match vault.remove(&secret_id) {
            Ok(()) | Err(VaultError::NotFound) => {
                database.delete_transfer_artifact(&artifact.transfer_id, &artifact.kind)?;
                report.sessions_removed += 1;
                report.artifacts_pruned += 1;
            }
            Err(_) => {
                report.skipped_sessions += 1;
            }
        }
    }

    if partial_dir.exists() {
        for entry in fs::read_dir(partial_dir)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = fs::metadata(&path)?;
            if !metadata.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(transfer_id) = name.strip_suffix(".part") else {
                continue;
            };
            if transfer_id.is_empty() {
                continue;
            }
            let status = statuses.get(transfer_id).map(String::as_str);
            let active = status.is_some_and(is_active_status);
            let orphan = status.is_none();
            let completed = status == Some("completed");
            let modified = metadata
                .modified()
                .ok()
                .map(unix_micros)
                .unwrap_or(now_micros);
            let expired = modified < cutoff;
            if orphan || completed || (!active && expired) {
                match fs::remove_file(&path) {
                    Ok(()) => report.partials_removed += 1,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }

    Ok(report)
}

fn is_active_status(status: &str) -> bool {
    matches!(status, "queued" | "running" | "paused")
}

#[cfg(test)]
mod tests {
    use super::{cleanup_transfer_artifacts, unix_micros, CleanupPolicy, UPLOAD_SESSION_KIND};
    use crate::db::{Database, TransferArtifact};
    use crate::transfer::{TransferJob, TransferLocation, TransferOperation, TransferStatus};
    use crate::vault::{SecretId, Vault, VaultError};
    use dockdrive_providers::RemotePath;
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::Mutex,
        time::{Duration, SystemTime},
    };

    struct FakeVault {
        secrets: Mutex<HashMap<String, String>>,
    }

    impl FakeVault {
        fn new() -> Self {
            Self {
                secrets: Mutex::new(HashMap::new()),
            }
        }

        fn insert(&self, id: &str, value: &str) {
            self.secrets
                .lock()
                .unwrap()
                .insert(id.to_owned(), value.to_owned());
        }

        fn contains(&self, id: &str) -> bool {
            self.secrets.lock().unwrap().contains_key(id)
        }
    }

    impl Vault for FakeVault {
        fn store(&self, id: &SecretId, secret: &str) -> Result<(), VaultError> {
            self.secrets
                .lock()
                .unwrap()
                .insert(id.as_str().to_owned(), secret.to_owned());
            Ok(())
        }

        fn load(&self, id: &SecretId) -> Result<String, VaultError> {
            self.secrets
                .lock()
                .unwrap()
                .get(id.as_str())
                .cloned()
                .ok_or(VaultError::NotFound)
        }

        fn remove(&self, id: &SecretId) -> Result<(), VaultError> {
            if self.secrets.lock().unwrap().remove(id.as_str()).is_some() {
                Ok(())
            } else {
                Err(VaultError::NotFound)
            }
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "dockdrive-cleanup-{label}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn save_job(database: &Database, id: &str, status: TransferStatus) {
        let mut job = TransferJob::new(
            id,
            "file.bin",
            TransferOperation::Copy,
            TransferLocation::Provider {
                provider: "local".to_owned(),
                account_id: "local".to_owned(),
                path: RemotePath::parse("from.bin").unwrap(),
            },
            TransferLocation::Provider {
                provider: "local".to_owned(),
                account_id: "local".to_owned(),
                path: RemotePath::parse("to.bin").unwrap(),
            },
        )
        .unwrap();
        match status {
            TransferStatus::Running => {
                job.transition(TransferStatus::Running).unwrap();
            }
            TransferStatus::Cancelled => {
                job.transition(TransferStatus::Cancelled).unwrap();
            }
            TransferStatus::Completed => {
                job.transition(TransferStatus::Running).unwrap();
                job.transition(TransferStatus::Completed).unwrap();
            }
            _ => {}
        }
        database.save_transfer_job(&job).unwrap();
    }

    fn artifact(database: &Database, transfer_id: &str, updated_at: i64) {
        database
            .upsert_transfer_artifact(&TransferArtifact {
                transfer_id: transfer_id.to_owned(),
                kind: UPLOAD_SESSION_KIND.to_owned(),
                reference: format!("upload:{transfer_id}"),
                updated_at,
            })
            .unwrap();
    }

    #[test]
    fn cleanup_removes_orphans_expired_terminal_and_keeps_active_or_fresh() {
        let partials = temp_dir("partials");
        let database = Database::open_in_memory().unwrap();
        let vault = FakeVault::new();
        save_job(&database, "active", TransferStatus::Running);
        save_job(&database, "old-cancelled", TransferStatus::Cancelled);
        save_job(&database, "fresh-cancelled", TransferStatus::Cancelled);
        save_job(&database, "completed", TransferStatus::Completed);

        let now = SystemTime::now();
        let old_time = now - Duration::from_secs(10 * 24 * 60 * 60);
        let old_micros = unix_micros(old_time);
        let fresh_micros = unix_micros(now);
        for id in ["active", "old-cancelled", "fresh-cancelled", "completed"] {
            vault.insert(&format!("upload:{id}"), "session");
        }
        vault.insert("upload:orphan", "session");
        artifact(&database, "active", old_micros);
        artifact(&database, "old-cancelled", old_micros);
        artifact(&database, "fresh-cancelled", fresh_micros);
        artifact(&database, "completed", fresh_micros);
        artifact(&database, "orphan", fresh_micros);

        for id in [
            "active.part",
            "old-cancelled.part",
            "fresh-cancelled.part",
            "completed.part",
            "orphan.part",
        ] {
            let path = partials.join(id);
            std::fs::write(&path, b"partial").unwrap();
            let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(if id.contains("old-cancelled") {
                old_time
            } else {
                now
            })
            .unwrap();
        }

        let report = cleanup_transfer_artifacts(
            &partials,
            &database,
            &vault,
            now,
            CleanupPolicy {
                artifact_ttl: Duration::from_secs(7 * 24 * 60 * 60),
            },
        )
        .unwrap();
        assert_eq!(report.artifacts_pruned, 3);
        assert_eq!(report.sessions_removed, 3);
        assert_eq!(report.partials_removed, 3);
        assert_eq!(report.skipped_sessions, 0);

        assert!(vault.contains("upload:active"));
        assert!(vault.contains("upload:fresh-cancelled"));
        assert!(!vault.contains("upload:old-cancelled"));
        assert!(!vault.contains("upload:completed"));
        assert!(!vault.contains("upload:orphan"));

        assert!(partials.join("active.part").exists());
        assert!(partials.join("fresh-cancelled.part").exists());
        assert!(!partials.join("old-cancelled.part").exists());
        assert!(!partials.join("completed.part").exists());
        assert!(!partials.join("orphan.part").exists());

        let remaining = database
            .transfer_artifacts()
            .unwrap()
            .into_iter()
            .map(|artifact| artifact.transfer_id)
            .collect::<Vec<_>>();
        assert!(remaining.contains(&"active".to_owned()));
        assert!(remaining.contains(&"fresh-cancelled".to_owned()));
        assert_eq!(remaining.len(), 2);
        std::fs::remove_dir_all(partials).unwrap();
    }
}
