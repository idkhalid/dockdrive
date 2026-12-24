use dockdrive_providers::{Checksum, RemotePath};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransferOperation {
    Upload,
    Download,
    Copy,
}

impl TransferOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Copy => "copy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "upload" => Some(Self::Upload),
            "download" => Some(Self::Download),
            "copy" => Some(Self::Copy),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransferStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl TransferStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "error",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "error" | "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Queued => matches!(next, Self::Running | Self::Cancelled),
            Self::Running => matches!(
                next,
                Self::Paused | Self::Completed | Self::Failed | Self::Cancelled | Self::Interrupted
            ),
            Self::Paused => matches!(next, Self::Running | Self::Cancelled | Self::Interrupted),
            Self::Failed => matches!(next, Self::Queued | Self::Cancelled),
            Self::Interrupted => matches!(next, Self::Queued | Self::Cancelled),
            Self::Cancelled => matches!(next, Self::Queued),
            Self::Completed => false,
        }
    }

    pub fn transition(self, next: Self) -> Result<Self, TransferStateError> {
        if self.can_transition_to(next) {
            Ok(next)
        } else {
            Err(TransferStateError {
                from: self,
                to: next,
            })
        }
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid transfer state transition: {from:?} -> {to:?}")]
pub struct TransferStateError {
    pub from: TransferStatus,
    pub to: TransferStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferLocation {
    LocalFile(PathBuf),
    Downloads {
        directory: PathBuf,
        file_name: String,
    },
    Provider {
        provider: String,
        account_id: String,
        path: RemotePath,
    },
}

impl TransferLocation {
    fn validate(&self) -> Result<(), TransferJobError> {
        match self {
            Self::LocalFile(path) => {
                if path.as_os_str().is_empty() {
                    return Err(TransferJobError::EmptyPath);
                }
            }
            Self::Downloads {
                directory,
                file_name,
            } => {
                if directory.as_os_str().is_empty() || file_name.trim().is_empty() {
                    return Err(TransferJobError::EmptyPath);
                }
                if file_name.chars().any(char::is_control) {
                    return Err(TransferJobError::InvalidName);
                }
            }
            Self::Provider {
                provider,
                account_id,
                ..
            } => {
                if provider.trim().is_empty() {
                    return Err(TransferJobError::EmptyProvider);
                }
                if account_id.trim().is_empty() {
                    return Err(TransferJobError::EmptyAccount);
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferCheckpoint {
    pub partial_path: Option<PathBuf>,
    pub session_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferJob {
    pub id: String,
    pub name: String,
    pub operation: TransferOperation,
    pub source: TransferLocation,
    pub destination: TransferLocation,
    pub status: TransferStatus,
    pub transferred: u64,
    pub total: Option<u64>,
    pub attempts: u32,
    pub error: Option<String>,
    pub checkpoint: TransferCheckpoint,
    pub checksum: Option<Checksum>,
    pub next_attempt_at: Option<i64>,
}

impl TransferJob {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        operation: TransferOperation,
        source: TransferLocation,
        destination: TransferLocation,
    ) -> Result<Self, TransferJobError> {
        let id = id.into();
        let name = name.into();
        validate_id(&id)?;
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 255 || name.chars().any(char::is_control) {
            return Err(TransferJobError::InvalidName);
        }
        source.validate()?;
        destination.validate()?;
        let valid_endpoints = match operation {
            TransferOperation::Upload => {
                matches!(source, TransferLocation::LocalFile(_))
                    && matches!(destination, TransferLocation::Provider { .. })
            }
            TransferOperation::Download => {
                matches!(source, TransferLocation::Provider { .. })
                    && matches!(
                        destination,
                        TransferLocation::Downloads { .. } | TransferLocation::LocalFile(_)
                    )
            }
            TransferOperation::Copy => {
                matches!(source, TransferLocation::Provider { .. })
                    && matches!(destination, TransferLocation::Provider { .. })
            }
        };
        if !valid_endpoints {
            return Err(TransferJobError::InvalidEndpoints { operation });
        }
        Ok(Self {
            id,
            name,
            operation,
            source,
            destination,
            status: TransferStatus::Queued,
            transferred: 0,
            total: None,
            attempts: 0,
            error: None,
            checkpoint: TransferCheckpoint::default(),
            checksum: None,
            next_attempt_at: None,
        })
    }

    pub fn transition(&mut self, next: TransferStatus) -> Result<(), TransferStateError> {
        let next = self.status.transition(next)?;
        self.status = next;
        if next == TransferStatus::Completed {
            if let Some(total) = self.total {
                self.transferred = total;
            }
            self.error = None;
        }
        if next == TransferStatus::Failed && self.error.is_none() {
            self.error = Some("Transfer failed".to_owned());
        }
        Ok(())
    }

    pub fn apply_progress(&mut self, transferred: u64, total: Option<u64>) {
        self.transferred = transferred;
        if total.is_some() {
            self.total = total;
        }
    }

    pub fn retry_ready(&mut self) -> Result<(), TransferStateError> {
        self.transition(TransferStatus::Queued)
    }
}

fn validate_id(id: &str) -> Result<(), TransferJobError> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(TransferJobError::InvalidId);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TransferJobError {
    #[error("transfer job identifier is invalid")]
    InvalidId,
    #[error("transfer job name is invalid")]
    InvalidName,
    #[error("transfer local path is empty")]
    EmptyPath,
    #[error("transfer provider is empty")]
    EmptyProvider,
    #[error("transfer account identifier is empty")]
    EmptyAccount,
    #[error("transfer endpoints are invalid for {operation:?}")]
    InvalidEndpoints { operation: TransferOperation },
}

#[cfg(test)]
mod tests {
    use super::{
        TransferJob, TransferJobError, TransferLocation, TransferOperation, TransferStateError,
        TransferStatus,
    };
    use dockdrive_providers::RemotePath;
    use std::path::PathBuf;

    fn provider(path: &str) -> TransferLocation {
        TransferLocation::Provider {
            provider: "local".to_owned(),
            account_id: "account-1".to_owned(),
            path: RemotePath::parse(path).unwrap(),
        }
    }

    #[test]
    fn status_strings_round_trip_and_preserve_error_alias() {
        for status in [
            TransferStatus::Queued,
            TransferStatus::Running,
            TransferStatus::Paused,
            TransferStatus::Completed,
            TransferStatus::Failed,
            TransferStatus::Cancelled,
            TransferStatus::Interrupted,
        ] {
            assert_eq!(TransferStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(TransferStatus::parse("error"), Some(TransferStatus::Failed));
        assert_eq!(
            TransferStatus::parse("failed"),
            Some(TransferStatus::Failed)
        );
        assert_eq!(TransferStatus::parse("unknown"), None);
    }

    #[test]
    fn state_machine_allows_only_defined_transitions() {
        use TransferStatus::*;
        let statuses = [
            Queued,
            Running,
            Paused,
            Completed,
            Failed,
            Cancelled,
            Interrupted,
        ];
        for from in statuses {
            for to in statuses {
                let allowed = match from {
                    Queued => matches!(to, Running | Cancelled),
                    Running => matches!(to, Paused | Completed | Failed | Cancelled | Interrupted),
                    Paused => matches!(to, Running | Cancelled | Interrupted),
                    Failed => matches!(to, Queued | Cancelled),
                    Interrupted => matches!(to, Queued | Cancelled),
                    Cancelled => matches!(to, Queued),
                    Completed => false,
                };
                assert_eq!(
                    from.can_transition_to(to),
                    allowed,
                    "unexpected transition {from:?} -> {to:?}"
                );
                if allowed {
                    assert_eq!(from.transition(to), Ok(to));
                } else {
                    assert_eq!(from.transition(to), Err(TransferStateError { from, to }));
                }
            }
        }
    }

    #[test]
    fn job_creation_validates_endpoints_for_each_operation() {
        let local_file = TransferLocation::LocalFile(PathBuf::from("C:\\tmp\\report.pdf"));
        let downloads = TransferLocation::Downloads {
            directory: PathBuf::from("C:\\Users\\me\\Downloads"),
            file_name: "report.pdf".to_owned(),
        };

        let upload = TransferJob::new(
            "job-1",
            "report.pdf",
            TransferOperation::Upload,
            local_file.clone(),
            provider("docs/report.pdf"),
        )
        .unwrap();
        assert_eq!(upload.status, TransferStatus::Queued);
        assert_eq!(upload.attempts, 0);

        let download = TransferJob::new(
            "job-2",
            "report.pdf",
            TransferOperation::Download,
            provider("docs/report.pdf"),
            downloads.clone(),
        )
        .unwrap();
        assert_eq!(download.operation, TransferOperation::Download);

        let copy = TransferJob::new(
            "job-3",
            "report.pdf",
            TransferOperation::Copy,
            provider("docs/report.pdf"),
            provider("backup/report.pdf"),
        )
        .unwrap();
        assert_eq!(copy.operation, TransferOperation::Copy);

        assert_eq!(
            TransferJob::new(
                "job-4",
                "report.pdf",
                TransferOperation::Upload,
                provider("docs/report.pdf"),
                provider("backup/report.pdf"),
            ),
            Err(TransferJobError::InvalidEndpoints {
                operation: TransferOperation::Upload
            })
        );
        assert_eq!(
            TransferJob::new(
                "job-5",
                "report.pdf",
                TransferOperation::Download,
                provider("docs/report.pdf"),
                local_file,
            )
            .map(|job| job.destination),
            Ok(TransferLocation::LocalFile(PathBuf::from(
                "C:\\tmp\\report.pdf"
            )))
        );
        assert!(TransferJob::new(
            "../bad",
            "report.pdf",
            TransferOperation::Copy,
            provider("docs/report.pdf"),
            provider("backup/report.pdf"),
        )
        .is_err());
        assert!(TransferJob::new(
            "job-6",
            "bad\nname",
            TransferOperation::Copy,
            provider("docs/report.pdf"),
            provider("backup/report.pdf"),
        )
        .is_err());
    }

    #[test]
    fn transitions_enforce_state_and_complete_bytes() {
        let mut job = TransferJob::new(
            "job-1",
            "report.pdf",
            TransferOperation::Copy,
            provider("docs/report.pdf"),
            provider("backup/report.pdf"),
        )
        .unwrap();
        assert!(job.retry_ready().is_err());
        job.transition(TransferStatus::Running).unwrap();
        job.apply_progress(10, Some(10));
        job.transition(TransferStatus::Completed).unwrap();
        assert_eq!(job.transferred, 10);
        assert!(job.transition(TransferStatus::Running).is_err());
    }
}
