use crate::transfer::{
    TransferCheckpoint, TransferJob, TransferLocation, TransferOperation, TransferStatus,
};
use crate::vfs::StorageRoot;
use dockdrive_providers::{Checksum, RemotePath};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MIGRATIONS: &[(&str, &str)] = &[
    (
        "001_initial.sql",
        include_str!("migrations/001_initial.sql"),
    ),
    (
        "002_account_display_name.sql",
        include_str!("migrations/002_account_display_name.sql"),
    ),
    (
        "003_transfers.sql",
        include_str!("migrations/003_transfers.sql"),
    ),
    (
        "004_storage_roots.sql",
        include_str!("migrations/004_storage_roots.sql"),
    ),
    (
        "005_app_settings.sql",
        include_str!("migrations/005_app_settings.sql"),
    ),
    (
        "006_transfer_jobs.sql",
        include_str!("migrations/006_transfer_jobs.sql"),
    ),
    (
        "007_transfer_checksums.sql",
        include_str!("migrations/007_transfer_checksums.sql"),
    ),
    (
        "008_cache_entries.sql",
        include_str!("migrations/008_cache_entries.sql"),
    ),
    (
        "009_transfer_artifacts.sql",
        include_str!("migrations/009_transfer_artifacts.sql"),
    ),
    (
        "010_transfer_next_attempt.sql",
        include_str!("migrations/010_transfer_next_attempt.sql"),
    ),
];

const TRANSFER_JOB_COLUMNS: &str = "id, name, operation, status, transferred, total, attempts, error, source_json, destination_json, checkpoint_partial_path, checkpoint_session_key, checksum_algorithm, checksum_value, next_attempt_at";

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum StoredLocation {
    LocalFile {
        path: String,
    },
    Downloads {
        directory: String,
        file_name: String,
    },
    Provider {
        provider: String,
        account_id: String,
        path: String,
    },
}

impl StoredLocation {
    fn from_location(location: &TransferLocation) -> Self {
        match location {
            TransferLocation::LocalFile(path) => Self::LocalFile {
                path: path.to_string_lossy().to_string(),
            },
            TransferLocation::Downloads {
                directory,
                file_name,
            } => Self::Downloads {
                directory: directory.to_string_lossy().to_string(),
                file_name: file_name.clone(),
            },
            TransferLocation::Provider {
                provider,
                account_id,
                path,
            } => Self::Provider {
                provider: provider.clone(),
                account_id: account_id.clone(),
                path: path.as_str().to_owned(),
            },
        }
    }

    fn into_location(self) -> Result<TransferLocation, std::io::Error> {
        match self {
            Self::LocalFile { path } => Ok(TransferLocation::LocalFile(PathBuf::from(path))),
            Self::Downloads {
                directory,
                file_name,
            } => Ok(TransferLocation::Downloads {
                directory: PathBuf::from(directory),
                file_name,
            }),
            Self::Provider {
                provider,
                account_id,
                path,
            } => {
                let path = if path.is_empty() {
                    RemotePath::root()
                } else {
                    RemotePath::parse(path).map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "stored transfer provider path is invalid",
                        )
                    })?
                };
                Ok(TransferLocation::Provider {
                    provider,
                    account_id,
                    path,
                })
            }
        }
    }
}

fn text_conversion_error(index: usize, message: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message.to_owned(),
        )),
    )
}

fn encode_location(location: &TransferLocation) -> Result<String, rusqlite::Error> {
    serde_json::to_string(&StoredLocation::from_location(location)).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}

fn decode_location(index: usize, value: &str) -> Result<TransferLocation, rusqlite::Error> {
    let stored = serde_json::from_str::<StoredLocation>(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })?;
    stored.into_location().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn location_owner(job: &TransferJob) -> (String, String) {
    match &job.destination {
        TransferLocation::Provider {
            provider,
            account_id,
            ..
        } => (provider.clone(), account_id.clone()),
        _ => match &job.source {
            TransferLocation::Provider {
                provider,
                account_id,
                ..
            } => (provider.clone(), account_id.clone()),
            _ => ("Local".to_owned(), "local".to_owned()),
        },
    }
}

fn transfer_job_from_row(row: &rusqlite::Row<'_>) -> Result<TransferJob, rusqlite::Error> {
    let id: String = row.get(0)?;
    let name: String = row.get(1)?;
    let operation_value: String = row.get(2)?;
    let operation = TransferOperation::parse(&operation_value)
        .ok_or_else(|| text_conversion_error(2, "stored transfer operation is invalid"))?;
    let status = TransferStatus::parse(&row.get::<_, String>(3)?)
        .ok_or_else(|| text_conversion_error(3, "stored transfer status is invalid"))?;
    let transferred = row.get::<_, i64>(4)?;
    let total = row.get::<_, Option<i64>>(5)?;
    let attempts = row.get::<_, i64>(6)?;
    let error: Option<String> = row.get(7)?;
    let source = decode_location(8, &row.get::<_, String>(8)?)?;
    let destination = decode_location(9, &row.get::<_, String>(9)?)?;
    let partial_path = row.get::<_, Option<String>>(10)?.map(PathBuf::from);
    let session_key: Option<String> = row.get(11)?;
    let checksum_algorithm: Option<String> = row.get(12)?;
    let checksum_value: Option<String> = row.get(13)?;
    let next_attempt_at: Option<i64> = row.get(14)?;
    let checksum = match (checksum_algorithm, checksum_value) {
        (Some(algorithm), Some(value))
            if !algorithm.trim().is_empty() && !value.trim().is_empty() =>
        {
            Some(Checksum::new(algorithm, value))
        }
        (None, None) => None,
        _ => {
            return Err(text_conversion_error(
                12,
                "stored transfer checksum is invalid",
            ))
        }
    };
    Ok(TransferJob {
        id,
        name,
        operation,
        source,
        destination,
        status,
        transferred: u64::try_from(transferred)
            .map_err(|_| text_conversion_error(4, "stored transfer progress is invalid"))?,
        total: total
            .map(|value| {
                u64::try_from(value)
                    .map_err(|_| text_conversion_error(5, "stored transfer total is invalid"))
            })
            .transpose()?,
        attempts: u32::try_from(attempts)
            .map_err(|_| text_conversion_error(6, "stored transfer attempts are invalid"))?,
        error,
        checkpoint: TransferCheckpoint {
            partial_path,
            session_key,
        },
        checksum,
        next_attempt_at,
    })
}

pub struct Database {
    connection: Connection,
}

impl Database {
    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch("PRAGMA foreign_keys = ON;")?;
        let database = Self { connection };
        database.migrate()?;
        Ok(database)
    }

    pub fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        let connection = Connection::open(path)?;
        connection.execute_batch("PRAGMA foreign_keys = ON;")?;
        let database = Self { connection };
        database.migrate()?;
        Ok(database)
    }

    pub fn save_account(
        &self,
        id: &str,
        provider: &str,
        provider_account_id: &str,
        credential: &str,
        display_name: &str,
    ) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO accounts (id, provider, provider_account_id, credential_reference, display_name, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'connected')
             ON CONFLICT(provider, provider_account_id) DO UPDATE SET credential_reference = excluded.credential_reference, display_name = excluded.display_name, status = 'connected', updated_at = CURRENT_TIMESTAMP",
            (id, provider, provider_account_id, credential, display_name),
        )?;
        Ok(())
    }

    pub fn save_google_account(
        &self,
        id: &str,
        provider_id: &str,
        credential: &str,
        email: &str,
    ) -> Result<(), rusqlite::Error> {
        self.save_account(id, "google_drive", provider_id, credential, email)
    }

    pub fn google_accounts(&self) -> Result<Vec<Account>, rusqlite::Error> {
        let mut statement = self.connection.prepare("SELECT id, display_name, status FROM accounts WHERE provider = 'google_drive' ORDER BY created_at DESC")?;
        let accounts = statement
            .query_map([], |row| {
                Ok(Account {
                    id: row.get(0)?,
                    email: row.get(1)?,
                    status: row.get(2)?,
                })
            })?
            .collect();
        accounts
    }

    pub fn google_credential_reference(&self, id: &str) -> Result<Option<String>, rusqlite::Error> {
        self.connection.query_row("SELECT credential_reference FROM accounts WHERE id = ?1 AND provider = 'google_drive'", [id], |row| row.get(0)).optional()
    }

    pub fn delete_google_account(&self, id: &str) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "DELETE FROM accounts WHERE id = ?1 AND provider = 'google_drive'",
            [id],
        )?;
        Ok(())
    }

    pub fn delete_account(&self, id: &str) -> Result<(), rusqlite::Error> {
        self.connection
            .execute("DELETE FROM accounts WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, rusqlite::Error> {
        self.connection
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = CURRENT_TIMESTAMP",
            (key, value),
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<(), rusqlite::Error> {
        self.connection
            .execute("DELETE FROM app_settings WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn save_storage_root(&self, root: &StorageRoot) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO storage_roots (id, name, provider, account_id, remote_root)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               provider = excluded.provider,
               account_id = excluded.account_id,
               remote_root = excluded.remote_root",
            (
                &root.id,
                &root.name,
                &root.provider,
                &root.account_id,
                root.remote_root.as_str(),
            ),
        )?;
        Ok(())
    }

    pub fn storage_roots(&self) -> Result<Vec<StorageRoot>, rusqlite::Error> {
        let mut statement = self.connection.prepare(
            "SELECT id, name, provider, account_id, remote_root
             FROM storage_roots ORDER BY name",
        )?;
        let rows = statement
            .query_map([], |row| {
                let id: String = row.get(0)?;
                let name: String = row.get(1)?;
                let provider: String = row.get(2)?;
                let account_id: String = row.get(3)?;
                let remote_root: String = row.get(4)?;
                let remote_root = if remote_root.is_empty() {
                    RemotePath::root()
                } else {
                    RemotePath::parse(remote_root).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            4,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?
                };
                StorageRoot::new(id, name, provider, account_id, remote_root).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })
            })?
            .collect();
        rows
    }

    pub fn delete_storage_root(&self, id: &str) -> Result<(), rusqlite::Error> {
        self.connection
            .execute("DELETE FROM storage_roots WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn insert_transfer(&self, row: &TransferRow) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO transfers (id, account_id, parent_id, direction, provider, name, status, transferred, total, speed_bps, error, file_id, local_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET
               status = excluded.status,
               transferred = excluded.transferred,
               total = COALESCE(excluded.total, transfers.total),
               speed_bps = excluded.speed_bps,
               error = excluded.error,
               updated_at = CURRENT_TIMESTAMP",
            (
                &row.id,
                &row.account_id,
                &row.parent_id,
                &row.direction,
                &row.provider,
                &row.name,
                &row.status,
                row.transferred.min(i64::MAX as u64) as i64,
                row.total.map(|value| value.min(i64::MAX as u64) as i64),
                row.speed_bps.map(|value| value.min(i64::MAX as u64) as i64),
                &row.error,
                &row.file_id,
                &row.local_path,
            ),
        )?;
        Ok(())
    }

    pub fn update_transfer_progress(
        &self,
        id: &str,
        transferred: u64,
        total: Option<u64>,
        speed_bps: Option<u64>,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "UPDATE transfers SET transferred = ?2, total = COALESCE(?3, total), speed_bps = ?4, status = ?5, error = ?6, updated_at = CURRENT_TIMESTAMP WHERE id = ?1",
            (
                id,
                transferred.min(i64::MAX as u64) as i64,
                total.map(|value| value.min(i64::MAX as u64) as i64),
                speed_bps.map(|value| value.min(i64::MAX as u64) as i64),
                status,
                error,
            ),
        )?;
        Ok(())
    }

    pub fn transfers(&self) -> Result<Vec<TransferRow>, rusqlite::Error> {
        let mut statement = self.connection.prepare(
            "SELECT id, account_id, parent_id, direction, provider, name, status, transferred, total, speed_bps, error, file_id, local_path
             FROM transfers ORDER BY rowid DESC LIMIT 100",
        )?;
        let rows = statement.query_map([], transfer_from_row)?.collect();
        rows
    }

    pub fn find_transfer(&self, id: &str) -> Result<Option<TransferRow>, rusqlite::Error> {
        self.connection
            .query_row(
                "SELECT id, account_id, parent_id, direction, provider, name, status, transferred, total, speed_bps, error, file_id, local_path
                 FROM transfers WHERE id = ?1",
                [id],
                transfer_from_row,
            )
            .optional()
    }

    pub fn interrupt_running_transfers(&self) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "UPDATE transfers SET status = 'interrupted', speed_bps = NULL, error = COALESCE(error, 'Interrupted by app exit'), updated_at = CURRENT_TIMESTAMP WHERE status IN ('running', 'paused')",
            [],
        )?;
        Ok(())
    }

    pub fn clear_finished_transfers(&self) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "DELETE FROM transfers WHERE status NOT IN ('running', 'paused', 'queued')",
            [],
        )?;
        Ok(())
    }

    pub fn save_transfer_job(&self, job: &TransferJob) -> Result<(), rusqlite::Error> {
        let (provider, account_id) = location_owner(job);
        let source = encode_location(&job.source)?;
        let destination = encode_location(&job.destination)?;
        let partial_path = job
            .checkpoint
            .partial_path
            .as_ref()
            .map(|path| path.to_string_lossy().to_string());
        let progress = job.transferred.min(i64::MAX as u64) as i64;
        let total = job.total.map(|value| value.min(i64::MAX as u64) as i64);
        let attempts = i64::from(job.attempts);
        let checksum_algorithm = job
            .checksum
            .as_ref()
            .map(|checksum| checksum.algorithm.as_str());
        let checksum_value = job
            .checksum
            .as_ref()
            .map(|checksum| checksum.value.as_str());
        self.connection.execute(
            "INSERT INTO transfers (id, account_id, parent_id, direction, provider, name, status, transferred, total, speed_bps, error, file_id, local_path, operation, source_json, destination_json, checkpoint_partial_path, checkpoint_session_key, attempts, checksum_algorithm, checksum_value, next_attempt_at)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9, NULL, NULL, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
             ON CONFLICT(id) DO UPDATE SET
               account_id = excluded.account_id,
               direction = excluded.direction,
               provider = excluded.provider,
               name = excluded.name,
               status = excluded.status,
               transferred = excluded.transferred,
               total = excluded.total,
               speed_bps = NULL,
               error = excluded.error,
               operation = excluded.operation,
               source_json = excluded.source_json,
               destination_json = excluded.destination_json,
               checkpoint_partial_path = excluded.checkpoint_partial_path,
               checkpoint_session_key = excluded.checkpoint_session_key,
               attempts = excluded.attempts,
               checksum_algorithm = excluded.checksum_algorithm,
               checksum_value = excluded.checksum_value,
               next_attempt_at = excluded.next_attempt_at,
               updated_at = CURRENT_TIMESTAMP",
            rusqlite::params![
                &job.id,
                &account_id,
                job.operation.as_str(),
                &provider,
                &job.name,
                job.status.as_str(),
                progress,
                total,
                &job.error,
                job.operation.as_str(),
                &source,
                &destination,
                partial_path,
                &job.checkpoint.session_key,
                attempts,
                checksum_algorithm,
                checksum_value,
                job.next_attempt_at,
            ],
        )?;
        Ok(())
    }

    pub fn transfer_job(&self, id: &str) -> Result<Option<TransferJob>, rusqlite::Error> {
        self.connection
            .query_row(
                &format!(
                    "SELECT {TRANSFER_JOB_COLUMNS} FROM transfers WHERE id = ?1 AND operation <> ''"
                ),
                [id],
                transfer_job_from_row,
            )
            .optional()
    }

    pub fn transfer_jobs(&self) -> Result<Vec<TransferJob>, rusqlite::Error> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {TRANSFER_JOB_COLUMNS} FROM transfers WHERE operation <> '' ORDER BY rowid DESC"
        ))?;
        let jobs = statement.query_map([], transfer_job_from_row)?.collect();
        jobs
    }

    pub fn recover_transfer_jobs(&self) -> Result<usize, rusqlite::Error> {
        let jobs = self.transfer_jobs()?;
        let mut recovered = 0;
        for mut job in jobs {
            if !matches!(job.status, TransferStatus::Running | TransferStatus::Paused) {
                continue;
            }
            job.status = job
                .status
                .transition(TransferStatus::Interrupted)
                .map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
            if job.error.is_none() {
                job.error = Some("Interrupted by app exit".to_owned());
            }
            self.save_transfer_job(&job)?;
            recovered += 1;
        }
        Ok(recovered)
    }

    pub fn upsert_cache_entry(&self, entry: &CacheEntry) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO cache_entries (id, provider, account_id, root_id, kind, cache_key, size_bytes, last_accessed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(provider, account_id, root_id, kind, cache_key) DO UPDATE SET
               id = excluded.id,
               size_bytes = excluded.size_bytes,
               last_accessed = excluded.last_accessed",
            (
                &entry.id,
                &entry.provider,
                &entry.account_id,
                &entry.root_id,
                &entry.kind,
                &entry.cache_key,
                entry.size_bytes.min(i64::MAX as u64) as i64,
                entry.last_accessed,
            ),
        )?;
        Ok(())
    }

    pub fn cache_entry(
        &self,
        provider: &str,
        account_id: &str,
        root_id: &str,
        kind: &str,
        cache_key: &str,
    ) -> Result<Option<CacheEntry>, rusqlite::Error> {
        self.connection
            .query_row(
                "SELECT id, provider, account_id, root_id, kind, cache_key, size_bytes, last_accessed
                 FROM cache_entries
                 WHERE provider = ?1 AND account_id = ?2 AND root_id = ?3 AND kind = ?4 AND cache_key = ?5",
                (provider, account_id, root_id, kind, cache_key),
                cache_entry_from_row,
            )
            .optional()
    }

    pub fn touch_cache_entry(&self, id: &str, last_accessed: i64) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "UPDATE cache_entries SET last_accessed = ?2 WHERE id = ?1",
            (id, last_accessed),
        )?;
        Ok(())
    }

    pub fn delete_cache_entry(&self, id: &str) -> Result<(), rusqlite::Error> {
        self.connection
            .execute("DELETE FROM cache_entries WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn cache_entries_by_lru(&self) -> Result<Vec<CacheEntry>, rusqlite::Error> {
        let mut statement = self.connection.prepare(
            "SELECT id, provider, account_id, root_id, kind, cache_key, size_bytes, last_accessed
             FROM cache_entries ORDER BY last_accessed ASC, rowid ASC",
        )?;
        let entries = statement.query_map([], cache_entry_from_row)?.collect();
        entries
    }

    pub fn cache_total_bytes(&self) -> Result<u64, rusqlite::Error> {
        let total: i64 = self.connection.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM cache_entries",
            [],
            |row| row.get(0),
        )?;
        Ok(total.max(0) as u64)
    }

    pub fn upsert_transfer_artifact(
        &self,
        artifact: &TransferArtifact,
    ) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO transfer_artifacts (transfer_id, kind, reference, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(transfer_id, kind) DO UPDATE SET
               reference = excluded.reference,
               updated_at = excluded.updated_at",
            (
                &artifact.transfer_id,
                &artifact.kind,
                &artifact.reference,
                artifact.updated_at,
            ),
        )?;
        Ok(())
    }

    pub fn delete_transfer_artifact(
        &self,
        transfer_id: &str,
        kind: &str,
    ) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "DELETE FROM transfer_artifacts WHERE transfer_id = ?1 AND kind = ?2",
            (transfer_id, kind),
        )?;
        Ok(())
    }

    pub fn transfer_artifacts(&self) -> Result<Vec<TransferArtifact>, rusqlite::Error> {
        let mut statement = self.connection.prepare(
            "SELECT transfer_id, kind, reference, updated_at
             FROM transfer_artifacts ORDER BY updated_at ASC, transfer_id ASC",
        )?;
        let artifacts = statement
            .query_map([], |row| {
                Ok(TransferArtifact {
                    transfer_id: row.get(0)?,
                    kind: row.get(1)?,
                    reference: row.get(2)?,
                    updated_at: row.get(3)?,
                })
            })?
            .collect();
        artifacts
    }

    pub fn migrate(&self) -> Result<(), rusqlite::Error> {
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                name TEXT PRIMARY KEY NOT NULL,
                applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );",
        )?;

        for (name, sql) in MIGRATIONS {
            let applied = self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE name = ?1)",
                [name],
                |row| row.get::<_, bool>(0),
            )?;
            if !applied {
                let transaction = self.connection.unchecked_transaction()?;
                transaction.execute_batch(sql)?;
                transaction.execute("INSERT INTO schema_migrations (name) VALUES (?1)", [name])?;
                transaction.commit()?;
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferArtifact {
    pub transfer_id: String,
    pub kind: String,
    pub reference: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub id: String,
    pub provider: String,
    pub account_id: String,
    pub root_id: String,
    pub kind: String,
    pub cache_key: String,
    pub size_bytes: u64,
    pub last_accessed: i64,
}

fn cache_entry_from_row(row: &rusqlite::Row<'_>) -> Result<CacheEntry, rusqlite::Error> {
    Ok(CacheEntry {
        id: row.get(0)?,
        provider: row.get(1)?,
        account_id: row.get(2)?,
        root_id: row.get(3)?,
        kind: row.get(4)?,
        cache_key: row.get(5)?,
        size_bytes: row.get::<_, i64>(6)?.max(0) as u64,
        last_accessed: row.get(7)?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferRow {
    pub id: String,
    pub account_id: String,
    pub parent_id: Option<String>,
    pub direction: String,
    pub provider: String,
    pub name: String,
    pub status: String,
    pub transferred: u64,
    pub total: Option<u64>,
    pub speed_bps: Option<u64>,
    pub error: Option<String>,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
}

fn transfer_from_row(row: &rusqlite::Row<'_>) -> Result<TransferRow, rusqlite::Error> {
    Ok(TransferRow {
        id: row.get(0)?,
        account_id: row.get(1)?,
        parent_id: row.get(2)?,
        direction: row.get(3)?,
        provider: row.get(4)?,
        name: row.get(5)?,
        status: row.get(6)?,
        transferred: row.get::<_, i64>(7)? as u64,
        total: row.get::<_, Option<i64>>(8)?.map(|value| value as u64),
        speed_bps: row.get::<_, Option<i64>>(9)?.map(|value| value as u64),
        error: row.get(10)?,
        file_id: row.get(11)?,
        local_path: row.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use super::Database;

    #[test]
    fn migrations_create_the_accounts_table_without_secret_columns() {
        let database = Database::open_in_memory().unwrap();
        let has_accounts_table: bool = database
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'accounts')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let secret_columns: i64 = database
            .connection
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('accounts') WHERE name IN ('access_token', 'refresh_token', 'session', 'secret')",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert!(has_accounts_table);
        assert_eq!(secret_columns, 0);
    }

    #[test]
    fn transfers_persist_progress_and_interrupt_running_rows() {
        let database = Database::open_in_memory().unwrap();
        let row = super::TransferRow {
            id: "transfer-1".to_owned(),
            account_id: "account-1".to_owned(),
            parent_id: Some("root".to_owned()),
            direction: "upload".to_owned(),
            provider: "Google Drive".to_owned(),
            name: "report.pdf".to_owned(),
            status: "running".to_owned(),
            transferred: 0,
            total: Some(42),
            speed_bps: None,
            error: None,
            file_id: None,
            local_path: Some("C:\\temp\\report.pdf".to_owned()),
        };
        database.insert_transfer(&row).unwrap();
        database
            .update_transfer_progress("transfer-1", 10, Some(42), Some(5), "running", None)
            .unwrap();
        assert_eq!(
            database
                .find_transfer("transfer-1")
                .unwrap()
                .unwrap()
                .transferred,
            10
        );

        database.interrupt_running_transfers().unwrap();
        let interrupted = database.find_transfer("transfer-1").unwrap().unwrap();
        assert_eq!(interrupted.status, "interrupted");
        assert!(interrupted.error.is_some());

        let mut retry = interrupted.clone();
        retry.status = "running".to_owned();
        retry.transferred = 0;
        retry.error = None;
        database.insert_transfer(&retry).unwrap();
        let retried = database.transfers().unwrap();
        assert_eq!(retried.len(), 1);
        assert_eq!(retried[0].status, "running");
        assert_eq!(retried[0].transferred, 0);

        database.interrupt_running_transfers().unwrap();
        database.clear_finished_transfers().unwrap();
        assert!(database.transfers().unwrap().is_empty());
    }

    #[test]
    fn storage_roots_round_trip_and_cascade_with_account() {
        let database = Database::open_in_memory().unwrap();
        database
            .save_google_account("account-1", "drive-1", "vault-ref", "user@example.com")
            .unwrap();
        let root = crate::vfs::StorageRoot::new(
            "root-1",
            "gdrive",
            "google_drive",
            "account-1",
            dockdrive_providers::RemotePath::parse("My Drive").unwrap(),
        )
        .unwrap();
        database.save_storage_root(&root).unwrap();
        assert_eq!(database.storage_roots().unwrap(), vec![root]);

        let mut renamed = database.storage_roots().unwrap().remove(0);
        renamed.name = "drive".to_owned();
        database.save_storage_root(&renamed).unwrap();
        let roots = database.storage_roots().unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].name, "drive");

        database.delete_google_account("account-1").unwrap();
        assert!(database.storage_roots().unwrap().is_empty());
    }

    #[test]
    fn transfer_jobs_round_trip_and_recover_running_and_paused() {
        use crate::transfer::{TransferJob, TransferLocation, TransferOperation, TransferStatus};
        use dockdrive_providers::RemotePath;
        use std::path::PathBuf;

        let database = Database::open_in_memory().unwrap();
        let local = TransferLocation::LocalFile(PathBuf::from("C:\\tmp\\report.pdf"));
        let provider = |path: &str| TransferLocation::Provider {
            provider: "google_drive".to_owned(),
            account_id: "account-1".to_owned(),
            path: RemotePath::parse(path).unwrap(),
        };
        let downloads = TransferLocation::Downloads {
            directory: PathBuf::from("C:\\Downloads"),
            file_name: "report.pdf".to_owned(),
        };

        let mut running = TransferJob::new(
            "running-1",
            "report.pdf",
            TransferOperation::Upload,
            local.clone(),
            provider("docs/report.pdf"),
        )
        .unwrap();
        running.transition(TransferStatus::Running).unwrap();
        running.apply_progress(12, Some(42));
        running.checkpoint.session_key = Some("upload:running-1".to_owned());
        running.attempts = 2;
        running.checksum = Some(dockdrive_providers::Checksum::new("sha256", "abc123"));
        database.save_transfer_job(&running).unwrap();

        let mut paused = TransferJob::new(
            "paused-1",
            "report.pdf",
            TransferOperation::Download,
            provider("docs/report.pdf"),
            downloads,
        )
        .unwrap();
        paused.transition(TransferStatus::Running).unwrap();
        paused.transition(TransferStatus::Paused).unwrap();
        paused.checkpoint.partial_path = Some(PathBuf::from("C:\\partials\\paused-1.part"));
        database.save_transfer_job(&paused).unwrap();

        let queued = TransferJob::new(
            "queued-1",
            "copy.pdf",
            TransferOperation::Copy,
            provider("docs/copy.pdf"),
            provider("backup/copy.pdf"),
        )
        .unwrap();
        database.save_transfer_job(&queued).unwrap();

        let loaded = database.transfer_job("running-1").unwrap().unwrap();
        assert_eq!(loaded, running);
        assert_eq!(database.transfer_jobs().unwrap().len(), 3);
        assert_eq!(database.transfer_job("missing").unwrap(), None);

        assert_eq!(database.recover_transfer_jobs().unwrap(), 2);
        let recovered = database.transfer_job("running-1").unwrap().unwrap();
        assert_eq!(recovered.status, TransferStatus::Interrupted);
        assert_eq!(recovered.error.as_deref(), Some("Interrupted by app exit"));
        assert_eq!(recovered.transferred, 12);
        assert_eq!(
            recovered.checkpoint.session_key.as_deref(),
            Some("upload:running-1")
        );
        assert_eq!(
            recovered.checksum,
            Some(dockdrive_providers::Checksum::new("sha256", "abc123"))
        );
        let recovered_paused = database.transfer_job("paused-1").unwrap().unwrap();
        assert_eq!(recovered_paused.status, TransferStatus::Interrupted);
        assert_eq!(
            recovered_paused.checkpoint.partial_path,
            Some(PathBuf::from("C:\\partials\\paused-1.part"))
        );
        assert_eq!(
            database.transfer_job("queued-1").unwrap().unwrap().status,
            TransferStatus::Queued
        );
        assert_eq!(database.recover_transfer_jobs().unwrap(), 0);

        database.clear_finished_transfers().unwrap();
        assert!(database.transfer_job("queued-1").unwrap().is_some());
        assert!(database.transfer_job("running-1").unwrap().is_none());
    }

    #[test]
    fn app_settings_round_trip() {
        let database = Database::open_in_memory().unwrap();
        assert_eq!(database.get_setting("local.root_path").unwrap(), None);
        database.set_setting("local.root_path", r"C:\data").unwrap();
        assert_eq!(
            database.get_setting("local.root_path").unwrap().as_deref(),
            Some(r"C:\data")
        );
        database.set_setting("local.root_path", r"D:\data").unwrap();
        assert_eq!(
            database.get_setting("local.root_path").unwrap().as_deref(),
            Some(r"D:\data")
        );
        database.delete_setting("local.root_path").unwrap();
        assert_eq!(database.get_setting("local.root_path").unwrap(), None);
    }
}
