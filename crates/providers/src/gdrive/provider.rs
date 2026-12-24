use super::api::{DriveFile, GoogleDriveClient, GoogleDriveError, FOLDER_MIME};
use crate::{
    ByteRange, Checksum, Entry, ProviderCapabilities, ProviderError, ReadStream, RemotePath,
    StorageProvider, WriteStream,
};
use async_trait::async_trait;
use serde::Deserialize;
use std::{
    io::{self, Read},
    pin::Pin,
    task::{Context, Poll},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";

fn map_error(error: GoogleDriveError) -> ProviderError {
    match error {
        GoogleDriveError::InvalidId | GoogleDriveError::InvalidName => ProviderError::InvalidPath,
        _ => ProviderError::OperationFailed,
    }
}

fn entry_from_drive(file: DriveFile) -> Entry {
    let is_directory = file.mime_type == FOLDER_MIME;
    Entry {
        remote_id: file.id,
        name: file.name,
        is_directory,
        size: if is_directory { None } else { file.size },
        modified_at: file
            .modified_time
            .as_deref()
            .and_then(parse_rfc3339_seconds),
    }
}

async fn blocking<T: Send + 'static>(
    client: GoogleDriveClient,
    operation: impl FnOnce(GoogleDriveClient) -> Result<T, ProviderError> + Send + 'static,
) -> Result<T, ProviderError> {
    tokio::task::spawn_blocking(move || operation(client))
        .await
        .map_err(|_| ProviderError::OperationFailed)?
}

fn parse_rfc3339_seconds(value: &str) -> Option<u64> {
    let bytes = value.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year = value.get(0..4)?.parse::<i64>().ok()?;
    let month = value.get(5..7)?.parse::<u32>().ok()?;
    let day = value.get(8..10)?.parse::<u32>().ok()?;
    let hour = value.get(11..13)?.parse::<u64>().ok()?;
    let minute = value.get(14..16)?.parse::<u64>().ok()?;
    let second = value.get(17..19)?.parse::<u64>().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(i64::try_from(hour * 3600 + minute * 60 + second.min(59)).ok()?)?;
    u64::try_from(seconds).ok()
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = (year - era * 400) as u64;
    let month_prime = u64::from(if month > 2 { month - 3 } else { month + 9 });
    let day_of_year = (153 * month_prime + 2) / 5 + u64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era as i64 - 719_468
}

fn escape_query(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FoundFile {
    id: String,
    name: String,
    mime_type: String,
    size: Option<String>,
    modified_time: Option<String>,
    md5_checksum: Option<String>,
}

impl FoundFile {
    fn into_drive_file(self) -> DriveFile {
        DriveFile {
            id: self.id,
            name: self.name,
            mime_type: self.mime_type,
            size: self.size.and_then(|value| value.parse().ok()),
            modified_time: self.modified_time,
            md5_checksum: self.md5_checksum,
        }
    }
}

fn find_child(
    access_token: &str,
    parent_id: &str,
    name: &str,
) -> Result<Option<DriveFile>, ProviderError> {
    let mut url = reqwest::Url::parse(FILES_URL).map_err(|_| ProviderError::OperationFailed)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair(
            "q",
            &format!(
                "'{}' in parents and name = '{}' and trashed = false",
                parent_id,
                escape_query(name)
            ),
        );
        query.append_pair("pageSize", "1");
        query.append_pair(
            "fields",
            "files(id,name,mimeType,size,modifiedTime,md5Checksum)",
        );
    }
    let response = reqwest::blocking::Client::new()
        .get(url)
        .bearer_auth(access_token)
        .send()
        .map_err(|_| ProviderError::OperationFailed)?;
    if !response.status().is_success() {
        return Err(ProviderError::OperationFailed);
    }
    #[derive(Deserialize)]
    struct Response {
        files: Vec<FoundFile>,
    }
    let payload = response
        .json::<Response>()
        .map_err(|_| ProviderError::OperationFailed)?;
    Ok(payload
        .files
        .into_iter()
        .next()
        .map(FoundFile::into_drive_file))
}

fn resolve_path(
    client: &GoogleDriveClient,
    path: &RemotePath,
) -> Result<Option<DriveFile>, ProviderError> {
    if path.is_root() {
        return Ok(None);
    }
    let access_token = client.refresh_access_token().map_err(map_error)?;
    let mut parent_id = "root".to_owned();
    let mut current: Option<DriveFile> = None;
    for segment in path.as_str().split('/') {
        let Some(file) = find_child(&access_token, &parent_id, segment)? else {
            return Err(ProviderError::NotFound);
        };
        parent_id = file.id.clone();
        current = Some(file);
    }
    Ok(current)
}

fn resolve_parent(
    client: &GoogleDriveClient,
    path: &RemotePath,
) -> Result<(String, String), ProviderError> {
    if path.is_root() {
        return Err(ProviderError::InvalidPath);
    }
    let (parent_path, name) = match path.as_str().rsplit_once('/') {
        Some((parent, name)) => (RemotePath::parse(parent)?, name),
        None => (RemotePath::root(), path.as_str()),
    };
    let parent_id = match resolve_path(client, &parent_path)? {
        Some(parent) if parent.mime_type == FOLDER_MIME => parent.id,
        Some(_) => return Err(ProviderError::InvalidPath),
        None => "root".to_owned(),
    };
    Ok((parent_id, name.to_owned()))
}

fn open_stream(
    client: GoogleDriveClient,
    file_id: String,
    range: Option<ByteRange>,
) -> Result<ReadStream, ProviderError> {
    let (sender, receiver) = tokio::sync::mpsc::channel(4);
    std::thread::spawn(move || {
        let result = (|| -> Result<(), ProviderError> {
            let access_token = client.refresh_access_token().map_err(map_error)?;
            let mut url =
                reqwest::Url::parse(FILES_URL).map_err(|_| ProviderError::OperationFailed)?;
            url.path_segments_mut()
                .map_err(|_| ProviderError::OperationFailed)?
                .push(&file_id);
            url.query_pairs_mut().append_pair("alt", "media");
            let mut request = reqwest::blocking::Client::new()
                .get(url)
                .bearer_auth(access_token);
            if let Some(range) = range {
                let header = match range.end {
                    Some(end) => format!("bytes={}-{}", range.start, end),
                    None => format!("bytes={}-", range.start),
                };
                request = request.header(reqwest::header::RANGE, header);
            }
            let mut response = request.send().map_err(|_| ProviderError::OperationFailed)?;
            if range.is_some() && response.status().as_u16() != 206 {
                return Err(ProviderError::OperationFailed);
            }
            if !response.status().is_success() {
                return Err(ProviderError::OperationFailed);
            }
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let read = response
                    .read(&mut buffer)
                    .map_err(|_| ProviderError::OperationFailed)?;
                if read == 0 {
                    break;
                }
                if sender.blocking_send(Ok(buffer[..read].to_vec())).is_err() {
                    break;
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            let _ = sender.blocking_send(Err(error));
        }
    });
    Ok(Box::pin(ChannelReader {
        receiver,
        current: Vec::new(),
        offset: 0,
        failed: None,
    }))
}

struct ChannelReader {
    receiver: tokio::sync::mpsc::Receiver<Result<Vec<u8>, ProviderError>>,
    current: Vec<u8>,
    offset: usize,
    failed: Option<String>,
}

impl tokio::io::AsyncRead for ChannelReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(message) = this.failed.take() {
            return Poll::Ready(Err(io::Error::other(message)));
        }
        loop {
            if this.offset < this.current.len() {
                let available = &this.current[this.offset..];
                let length = available.len().min(buffer.remaining());
                buffer.put_slice(&available[..length]);
                this.offset += length;
                if this.offset == this.current.len() {
                    this.current.clear();
                    this.offset = 0;
                }
                return Poll::Ready(Ok(()));
            }
            match this.receiver.poll_recv(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Ready(Some(Ok(chunk))) => {
                    this.current = chunk;
                    this.offset = 0;
                }
                Poll::Ready(Some(Err(error))) => {
                    let message = error.to_string();
                    this.failed = Some(message.clone());
                    return Poll::Ready(Err(io::Error::other(message)));
                }
            }
        }
    }
}

fn temp_file_path() -> std::path::PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "dockdrive-gdrive-{}-{nonce}.part",
        std::process::id()
    ))
}

#[async_trait]
impl StorageProvider for GoogleDriveClient {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            range_reads: true,
            atomic_rename: false,
            server_side_copy: false,
            checksums: true,
        }
    }

    async fn list(&self, path: &RemotePath) -> Result<Vec<Entry>, ProviderError> {
        let client = self.clone();
        let path = path.clone();
        blocking(client, move |client| {
            let folder_id = if path.is_root() {
                None
            } else {
                let file = resolve_path(&client, &path)?.ok_or(ProviderError::NotFound)?;
                if file.mime_type != FOLDER_MIME {
                    return Err(ProviderError::OperationFailed);
                }
                Some(file.id)
            };
            let mut entries = Vec::new();
            let mut page_token: Option<String> = None;
            loop {
                let page = client
                    .list_folder(folder_id.as_deref(), page_token.as_deref())
                    .map_err(map_error)?;
                entries.extend(page.files.into_iter().map(entry_from_drive));
                page_token = page.next_page_token;
                if page_token.is_none() {
                    break;
                }
            }
            Ok(entries)
        })
        .await
    }

    async fn stat(&self, path: &RemotePath) -> Result<Entry, ProviderError> {
        let client = self.clone();
        let path = path.clone();
        blocking(client, move |client| {
            if path.is_root() {
                return Ok(Entry {
                    remote_id: "root".to_owned(),
                    name: "/".to_owned(),
                    is_directory: true,
                    size: None,
                    modified_at: None,
                });
            }
            resolve_path(&client, &path)?
                .map(entry_from_drive)
                .ok_or(ProviderError::NotFound)
        })
        .await
    }

    async fn read(&self, path: &RemotePath) -> Result<ReadStream, ProviderError> {
        let client = self.clone();
        let path = path.clone();
        let file_id = blocking(client.clone(), move |client| {
            resolve_path(&client, &path)?
                .map(|file| file.id)
                .ok_or(ProviderError::OperationFailed)
        })
        .await?;
        open_stream(client, file_id, None)
    }

    async fn read_range(
        &self,
        path: &RemotePath,
        range: ByteRange,
    ) -> Result<ReadStream, ProviderError> {
        let client = self.clone();
        let path = path.clone();
        let file_id = blocking(client.clone(), move |client| {
            resolve_path(&client, &path)?
                .map(|file| file.id)
                .ok_or(ProviderError::OperationFailed)
        })
        .await?;
        open_stream(client, file_id, Some(range))
    }

    async fn write(
        &self,
        path: &RemotePath,
        mut input: WriteStream,
    ) -> Result<Entry, ProviderError> {
        let client = self.clone();
        let path = path.clone();
        let temp_path = temp_file_path();
        let result: Result<Entry, ProviderError> = async {
            let mut file = tokio::fs::File::create(&temp_path)
                .await
                .map_err(|_| ProviderError::OperationFailed)?;
            let mut buffer = [0_u8; 64 * 1024];
            loop {
                let read = input
                    .read(&mut buffer)
                    .await
                    .map_err(|_| ProviderError::OperationFailed)?;
                if read == 0 {
                    break;
                }
                file.write_all(&buffer[..read])
                    .await
                    .map_err(|_| ProviderError::OperationFailed)?;
            }
            file.sync_all()
                .await
                .map_err(|_| ProviderError::OperationFailed)?;
            drop(file);
            let upload_path = temp_path.clone();
            let file = blocking(client, move |client| {
                let (parent_id, name) = resolve_parent(&client, &path)?;
                let size = std::fs::metadata(&upload_path)
                    .map_err(|_| ProviderError::OperationFailed)?
                    .len();
                client
                    .upload_file(
                        Some(&parent_id),
                        &upload_path,
                        &name,
                        size,
                        |_| {},
                        || Ok(()),
                    )
                    .map_err(map_error)
            })
            .await?;
            Ok(entry_from_drive(file))
        }
        .await;
        let _ = tokio::fs::remove_file(&temp_path).await;
        result
    }

    async fn create_dir(&self, path: &RemotePath) -> Result<(), ProviderError> {
        let client = self.clone();
        let path = path.clone();
        blocking(client, move |client| {
            let (parent_id, name) = resolve_parent(&client, &path)?;
            client
                .create_folder(Some(&parent_id), &name)
                .map(|_| ())
                .map_err(map_error)
        })
        .await
    }

    async fn delete(&self, path: &RemotePath) -> Result<(), ProviderError> {
        let client = self.clone();
        let path = path.clone();
        blocking(client, move |client| {
            let file = resolve_path(&client, &path)?.ok_or(ProviderError::NotFound)?;
            client.trash_file(&file.id).map_err(map_error)
        })
        .await
    }

    async fn rename(&self, from: &RemotePath, to: &RemotePath) -> Result<(), ProviderError> {
        let client = self.clone();
        let from = from.clone();
        let to = to.clone();
        blocking(client, move |client| {
            let source = resolve_path(&client, &from)?.ok_or(ProviderError::NotFound)?;
            let (to_parent, to_name) = resolve_parent(&client, &to)?;
            let (from_parent, _) = resolve_parent(&client, &from)?;
            if from_parent != to_parent {
                return Err(ProviderError::Unsupported);
            }
            client
                .rename_file(&source.id, &to_name)
                .map(|_| ())
                .map_err(map_error)
        })
        .await
    }

    async fn checksum(&self, path: &RemotePath) -> Result<Option<Checksum>, ProviderError> {
        if path.is_root() {
            return Ok(None);
        }
        let client = self.clone();
        let path = path.clone();
        blocking(client, move |client| {
            let file = resolve_path(&client, &path)?.ok_or(ProviderError::NotFound)?;
            if file.mime_type == FOLDER_MIME {
                return Ok(None);
            }
            Ok(file.md5_checksum.map(|value| Checksum::new("md5", value)))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::{escape_query, parse_rfc3339_seconds, GoogleDriveClient};
    use crate::{ProviderError, RemotePath, StorageProvider};

    fn client() -> GoogleDriveClient {
        GoogleDriveClient::new("client".to_owned(), None, "refresh".to_owned())
    }

    #[test]
    fn capabilities_are_explicit() {
        let capabilities = client().capabilities();
        assert!(capabilities.range_reads);
        assert!(!capabilities.atomic_rename);
        assert!(!capabilities.server_side_copy);
        assert!(capabilities.checksums);
    }

    #[test]
    fn drive_query_names_are_escaped() {
        assert_eq!(escape_query("a'b\\c"), "a\\'b\\\\c");
    }

    #[test]
    fn parses_drive_modified_timestamps() {
        assert_eq!(parse_rfc3339_seconds("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339_seconds("2024-01-02T03:04:05.123Z"),
            Some(1_704_164_645)
        );
        assert_eq!(parse_rfc3339_seconds("2024-13-02T03:04:05Z"), None);
        assert_eq!(parse_rfc3339_seconds("not-a-date"), None);
    }

    #[tokio::test]
    async fn root_stat_is_synthetic_and_root_delete_is_rejected() {
        let client = client();
        let stat = client.stat(&RemotePath::root()).await.unwrap();
        assert!(stat.is_directory);
        assert_eq!(stat.remote_id, "root");
        assert_eq!(
            client.delete(&RemotePath::root()).await.unwrap_err(),
            ProviderError::NotFound
        );
    }
}
