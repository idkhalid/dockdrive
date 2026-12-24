use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use url::Url;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";
const ABOUT_URL: &str = "https://www.googleapis.com/drive/v3/about";
const UPLOAD_URL: &str = "https://www.googleapis.com/upload/drive/v3/files";
pub(crate) const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const OCTET_STREAM: &str = "application/octet-stream";

#[derive(Clone)]
pub struct GoogleDriveClient {
    pub(crate) client_id: String,
    pub(crate) client_secret: Option<String>,
    pub(crate) refresh_token: String,
}

impl GoogleDriveClient {
    pub fn new(client_id: String, client_secret: Option<String>, refresh_token: String) -> Self {
        Self {
            client_id,
            client_secret,
            refresh_token,
        }
    }
    pub fn validate_access(access_token: &str) -> Result<(), GoogleDriveError> {
        list_files(access_token, "root", 1, None).map(|_| ())
    }
    pub fn list_folder(
        &self,
        folder_id: Option<&str>,
        page_token: Option<&str>,
    ) -> Result<FilePage, GoogleDriveError> {
        let folder_id = validate_drive_id(folder_id.unwrap_or("root"))?;
        list_files(&self.refresh_access_token()?, folder_id, 100, page_token)
    }

    pub fn file_size(&self, file_id: &str) -> Result<Option<u64>, GoogleDriveError> {
        let file_id = validate_drive_id(file_id)?;
        let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
        url.path_segments_mut()
            .map_err(|_| GoogleDriveError::InvalidId)?
            .push(file_id);
        url.query_pairs_mut().append_pair("fields", "size");
        let response = reqwest::blocking::Client::new()
            .get(url)
            .bearer_auth(self.refresh_access_token()?)
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        #[derive(Deserialize)]
        struct FileSize {
            size: Option<String>,
        }
        let payload = response
            .json::<FileSize>()
            .map_err(|_| GoogleDriveError::Request)?;
        Ok(payload.size.and_then(|size| size.parse::<u64>().ok()))
    }

    pub fn download_file<W: Write>(
        &self,
        file_id: &str,
        output: &mut W,
        on_progress: impl FnMut(u64, Option<u64>),
        control: impl FnMut() -> Result<(), GoogleDriveError>,
    ) -> Result<u64, GoogleDriveError> {
        self.download_file_range(file_id, output, 0, None, on_progress, control)
    }

    pub fn download_file_range<W: Write>(
        &self,
        file_id: &str,
        output: &mut W,
        start: u64,
        expected_total: Option<u64>,
        mut on_progress: impl FnMut(u64, Option<u64>),
        mut control: impl FnMut() -> Result<(), GoogleDriveError>,
    ) -> Result<u64, GoogleDriveError> {
        let file_id = validate_drive_id(file_id)?;
        if start > 0 && expected_total.is_some_and(|total| start >= total) {
            return Err(GoogleDriveError::Integrity);
        }
        let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
        url.path_segments_mut()
            .map_err(|_| GoogleDriveError::InvalidId)?
            .push(file_id);
        url.query_pairs_mut().append_pair("alt", "media");
        let mut request = reqwest::blocking::Client::new()
            .get(url)
            .bearer_auth(self.refresh_access_token()?);
        if start > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={start}-"));
        }
        let mut response = request.send().map_err(|_| GoogleDriveError::Request)?;
        let status = response.status();
        let response_length = response.content_length();
        let total = if start > 0 {
            if status.as_u16() != 206 {
                return Err(if status.as_u16() == 200 {
                    GoogleDriveError::Integrity
                } else {
                    GoogleDriveError::Request
                });
            }
            let content_range = response
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_content_range)
                .ok_or(GoogleDriveError::Integrity)?;
            if content_range.0 != start {
                return Err(GoogleDriveError::Integrity);
            }
            if expected_total.is_some_and(|expected| content_range.2 != Some(expected)) {
                return Err(GoogleDriveError::Integrity);
            }
            content_range.2.or(expected_total)
        } else {
            if !status.is_success() {
                return Err(GoogleDriveError::Request);
            }
            if expected_total
                .is_some_and(|expected| response_length.is_some_and(|length| length != expected))
            {
                return Err(GoogleDriveError::Integrity);
            }
            response_length.or(expected_total)
        };

        let mut buffer = [0_u8; 64 * 1024];
        let mut transferred = 0_u64;
        loop {
            control()?;
            let read = response
                .read(&mut buffer)
                .map_err(|_| GoogleDriveError::Request)?;
            if read == 0 {
                break;
            }
            output
                .write_all(&buffer[..read])
                .map_err(|_| GoogleDriveError::Request)?;
            transferred += read as u64;
            on_progress(start + transferred, total);
        }
        if expected_total.is_some_and(|expected| start.saturating_add(transferred) != expected) {
            return Err(GoogleDriveError::Integrity);
        }
        if start == 0 && response_length.is_some_and(|length| length != transferred) {
            return Err(GoogleDriveError::Integrity);
        }
        Ok(transferred)
    }

    pub fn read_file_limited(
        &self,
        file_id: &str,
        limit: u64,
    ) -> Result<Vec<u8>, GoogleDriveError> {
        let file_id = validate_drive_id(file_id)?;
        let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
        url.path_segments_mut()
            .map_err(|_| GoogleDriveError::InvalidId)?
            .push(file_id);
        url.query_pairs_mut().append_pair("alt", "media");
        let mut response = reqwest::blocking::Client::new()
            .get(url)
            .bearer_auth(self.refresh_access_token()?)
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        if response
            .content_length()
            .is_some_and(|content_length| content_length > limit)
        {
            return Err(GoogleDriveError::TooLarge);
        }

        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = response
                .read(&mut buffer)
                .map_err(|_| GoogleDriveError::Request)?;
            if read == 0 {
                break;
            }
            if bytes.len() as u64 + read as u64 > limit {
                return Err(GoogleDriveError::TooLarge);
            }
            bytes.extend_from_slice(&buffer[..read]);
        }
        Ok(bytes)
    }

    pub fn storage_quota(&self) -> Result<StorageQuota, GoogleDriveError> {
        let mut url = Url::parse(ABOUT_URL).expect("Google Drive about URL is valid");
        url.query_pairs_mut()
            .append_pair("fields", "storageQuota(limit,usage)");
        let response = reqwest::blocking::Client::new()
            .get(url)
            .bearer_auth(self.refresh_access_token()?)
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        let payload = response
            .json::<AboutResponse>()
            .map_err(|_| GoogleDriveError::Request)?;
        Ok(StorageQuota {
            limit: payload
                .storage_quota
                .limit
                .and_then(|value| value.parse().ok()),
            usage: payload
                .storage_quota
                .usage
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
        })
    }

    pub fn create_folder(
        &self,
        parent_id: Option<&str>,
        name: &str,
    ) -> Result<DriveFile, GoogleDriveError> {
        let parent_id = validate_drive_id(parent_id.unwrap_or("root"))?;
        let name = validate_name(name)?;
        let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
        url.query_pairs_mut()
            .append_pair("fields", "id,name,mimeType,size,modifiedTime,md5Checksum");
        let metadata = FileMetadata {
            name: &name,
            mime_type: FOLDER_MIME,
            parents: vec![parent_id],
        };
        let response = reqwest::blocking::Client::new()
            .post(url)
            .bearer_auth(self.refresh_access_token()?)
            .json(&metadata)
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        response
            .json::<FileResponse>()
            .map_err(|_| GoogleDriveError::Request)
            .map(FileResponse::into_drive_file)
    }

    pub fn upload_file(
        &self,
        parent_id: Option<&str>,
        file_path: &Path,
        file_name: &str,
        size: u64,
        on_progress: impl FnMut(u64) + Send + 'static,
        before_read: impl FnMut() -> Result<(), ()> + Send + 'static,
    ) -> Result<DriveFile, GoogleDriveError> {
        let session = self.create_upload_session(parent_id, file_name, size)?;
        self.upload_to_session(
            &session,
            file_path,
            file_name,
            size,
            0,
            on_progress,
            before_read,
        )
    }

    pub fn create_upload_session(
        &self,
        parent_id: Option<&str>,
        file_name: &str,
        size: u64,
    ) -> Result<String, GoogleDriveError> {
        let parent_id = validate_drive_id(parent_id.unwrap_or("root"))?;
        let name = validate_name(file_name)?;
        let mut url = Url::parse(UPLOAD_URL).expect("Google Drive upload URL is valid");
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("uploadType", "resumable");
            query.append_pair("fields", "id,name,mimeType,size,modifiedTime,md5Checksum");
        }
        let metadata = FileMetadata {
            name: &name,
            mime_type: OCTET_STREAM,
            parents: vec![parent_id],
        };
        let session = reqwest::blocking::Client::new()
            .post(url)
            .bearer_auth(self.refresh_access_token()?)
            .header("X-Upload-Content-Type", OCTET_STREAM)
            .header("X-Upload-Content-Length", size.to_string())
            .json(&metadata)
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !session.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        let location = session
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(GoogleDriveError::UploadSession)?
            .to_owned();
        validate_upload_session_url(&location)?;
        Ok(location)
    }

    pub fn query_upload(
        &self,
        session_url: &str,
        total_size: u64,
    ) -> Result<UploadCheck, GoogleDriveError> {
        let url = validate_upload_session_url(session_url)?;
        let response = reqwest::blocking::Client::new()
            .put(url)
            .header(
                reqwest::header::CONTENT_RANGE,
                format!("bytes */{total_size}"),
            )
            .header(reqwest::header::CONTENT_LENGTH, "0")
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        let status = response.status().as_u16();
        if status == 308 {
            let offset = response
                .headers()
                .get(reqwest::header::RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(parse_upload_range)
                .map(|last| last.saturating_add(1))
                .unwrap_or(0);
            if offset > total_size {
                return Err(GoogleDriveError::Integrity);
            }
            return Ok(UploadCheck::Incomplete { offset });
        }
        if status == 200 || status == 201 {
            let file = response
                .json::<FileResponse>()
                .map_err(|_| GoogleDriveError::Request)?
                .into_drive_file();
            if file
                .size
                .is_some_and(|remote_size| remote_size != total_size)
            {
                return Err(GoogleDriveError::Integrity);
            }
            return Ok(UploadCheck::Complete(file));
        }
        if status == 404 || status == 410 {
            return Ok(UploadCheck::Expired);
        }
        Err(GoogleDriveError::Request)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upload_to_session(
        &self,
        session_url: &str,
        file_path: &Path,
        file_name: &str,
        size: u64,
        start: u64,
        on_progress: impl FnMut(u64) + Send + 'static,
        before_read: impl FnMut() -> Result<(), ()> + Send + 'static,
    ) -> Result<DriveFile, GoogleDriveError> {
        validate_name(file_name)?;
        if start > size {
            return Err(GoogleDriveError::Integrity);
        }
        if start == size && size > 0 {
            return Err(GoogleDriveError::UploadSession);
        }
        let url = validate_upload_session_url(session_url)?;
        let metadata = std::fs::metadata(file_path).map_err(|_| GoogleDriveError::Request)?;
        if metadata.len() != size {
            return Err(GoogleDriveError::Integrity);
        }
        let mut file = File::open(file_path).map_err(|_| GoogleDriveError::Request)?;
        file.seek(SeekFrom::Start(start))
            .map_err(|_| GoogleDriveError::Request)?;
        let remaining = size - start;
        let reader = ProgressReader {
            inner: file,
            transferred: start,
            on_progress: Box::new(on_progress),
            before_read: Box::new(before_read),
        };
        let mut request = reqwest::blocking::Client::new()
            .put(url)
            .header(reqwest::header::CONTENT_TYPE, OCTET_STREAM);
        if size > 0 {
            request = request.header(
                reqwest::header::CONTENT_RANGE,
                format!("bytes {start}-{}/{}", size - 1, size),
            );
        }
        let response = request
            .body(reqwest::blocking::Body::sized(reader, remaining))
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(if response.status().as_u16() == 308 {
                GoogleDriveError::UploadSession
            } else {
                GoogleDriveError::Request
            });
        }
        let file = response
            .json::<FileResponse>()
            .map_err(|_| GoogleDriveError::Request)?;
        if file
            .size
            .as_deref()
            .and_then(|value| value.parse::<u64>().ok())
            .is_some_and(|remote_size| remote_size != size)
        {
            return Err(GoogleDriveError::Integrity);
        }
        Ok(file.into_drive_file())
    }

    pub fn copy_file(
        &self,
        file_id: &str,
        parent_id: Option<&str>,
        name: &str,
    ) -> Result<DriveFile, GoogleDriveError> {
        let file_id = validate_drive_id(file_id)?;
        let parent_id = validate_drive_id(parent_id.unwrap_or("root"))?;
        let name = validate_name(name)?;
        let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
        url.path_segments_mut()
            .map_err(|_| GoogleDriveError::InvalidId)?
            .push(file_id)
            .push("copy");
        url.query_pairs_mut()
            .append_pair("fields", "id,name,mimeType,size,modifiedTime,md5Checksum");
        let response = reqwest::blocking::Client::new()
            .post(url)
            .bearer_auth(self.refresh_access_token()?)
            .json(&serde_json::json!({ "name": name, "parents": [parent_id] }))
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        response
            .json::<FileResponse>()
            .map_err(|_| GoogleDriveError::Request)
            .map(FileResponse::into_drive_file)
    }

    pub fn rename_file(&self, file_id: &str, name: &str) -> Result<DriveFile, GoogleDriveError> {
        let file_id = validate_drive_id(file_id)?;
        let name = validate_name(name)?;
        let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
        url.path_segments_mut()
            .map_err(|_| GoogleDriveError::InvalidId)?
            .push(file_id);
        url.query_pairs_mut()
            .append_pair("fields", "id,name,mimeType,size,modifiedTime,md5Checksum");
        let response = reqwest::blocking::Client::new()
            .patch(url)
            .bearer_auth(self.refresh_access_token()?)
            .json(&serde_json::json!({ "name": name }))
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        response
            .json::<FileResponse>()
            .map_err(|_| GoogleDriveError::Request)
            .map(FileResponse::into_drive_file)
    }

    pub fn trash_file(&self, file_id: &str) -> Result<(), GoogleDriveError> {
        let file_id = validate_drive_id(file_id)?;
        let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
        url.path_segments_mut()
            .map_err(|_| GoogleDriveError::InvalidId)?
            .push(file_id);
        let response = reqwest::blocking::Client::new()
            .patch(url)
            .bearer_auth(self.refresh_access_token()?)
            .json(&serde_json::json!({ "trashed": true }))
            .send()
            .map_err(|_| GoogleDriveError::Request)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::Request);
        }
        Ok(())
    }

    pub(crate) fn refresh_access_token(&self) -> Result<String, GoogleDriveError> {
        let mut form = vec![
            ("client_id", self.client_id.as_str()),
            ("refresh_token", self.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ];
        if let Some(secret) = self
            .client_secret
            .as_deref()
            .filter(|secret| !secret.is_empty())
        {
            form.push(("client_secret", secret));
        }
        let response = reqwest::blocking::Client::new()
            .post(TOKEN_URL)
            .form(&form)
            .send()
            .map_err(|_| GoogleDriveError::TokenRefresh)?;
        if !response.status().is_success() {
            return Err(GoogleDriveError::TokenRefresh);
        }
        response
            .json::<RefreshResponse>()
            .map_err(|_| GoogleDriveError::TokenRefresh)
            .map(|token| token.access_token)
    }
}

struct ProgressReader<R> {
    inner: R,
    transferred: u64,
    on_progress: Box<dyn FnMut(u64) + Send>,
    before_read: Box<dyn FnMut() -> Result<(), ()> + Send>,
}

impl<R: Read> Read for ProgressReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if (self.before_read)().is_err() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "transfer cancelled",
            ));
        }
        let read = self.inner.read(buffer)?;
        if read > 0 {
            self.transferred += read as u64;
            (self.on_progress)(self.transferred);
        }
        Ok(read)
    }
}

#[derive(Debug)]
pub enum UploadCheck {
    Incomplete { offset: u64 },
    Complete(DriveFile),
    Expired,
}

fn parse_content_range(value: &str) -> Option<(u64, u64, Option<u64>)> {
    let value = value.strip_prefix("bytes ")?;
    let (range, total) = value.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = start.parse::<u64>().ok()?;
    let end = end.parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    let total = if total == "*" {
        None
    } else {
        Some(total.parse::<u64>().ok()?)
    };
    Some((start, end, total))
}

fn parse_upload_range(value: &str) -> Option<u64> {
    let value = value.strip_prefix("bytes=")?;
    let (start, end) = value.split_once('-')?;
    if start.parse::<u64>().ok()? != 0 {
        return None;
    }
    end.parse::<u64>().ok()
}

fn validate_upload_session_url(value: &str) -> Result<Url, GoogleDriveError> {
    let url = Url::parse(value).map_err(|_| GoogleDriveError::UploadSession)?;
    if url.scheme() != "https"
        || url.host_str() != Some("www.googleapis.com")
        || !url.path().starts_with("/upload/drive/")
    {
        return Err(GoogleDriveError::UploadSession);
    }
    Ok(url)
}

fn validate_drive_id(value: &str) -> Result<&str, GoogleDriveError> {
    if value.is_empty()
        || value.len() > 256
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(GoogleDriveError::InvalidId);
    }
    Ok(value)
}

fn validate_name(name: &str) -> Result<String, GoogleDriveError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > 255
        || matches!(trimmed, "." | "..")
        || trimmed
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\'))
    {
        return Err(GoogleDriveError::InvalidName);
    }
    Ok(trimmed.to_owned())
}

fn list_files(
    access_token: &str,
    folder_id: &str,
    page_size: u8,
    page_token: Option<&str>,
) -> Result<FilePage, GoogleDriveError> {
    let mut url = Url::parse(FILES_URL).expect("Google Drive files URL is valid");
    {
        let mut query = url.query_pairs_mut();
        query.append_pair(
            "q",
            &format!("'{folder_id}' in parents and trashed = false"),
        );
        query.append_pair("pageSize", &page_size.to_string());
        query.append_pair(
            "fields",
            "nextPageToken,files(id,name,mimeType,size,modifiedTime,md5Checksum)",
        );
        if let Some(page_token) = page_token {
            query.append_pair("pageToken", page_token);
        }
    }
    let response = reqwest::blocking::Client::new()
        .get(url)
        .bearer_auth(access_token)
        .send()
        .map_err(|_| GoogleDriveError::Request)?;
    if !response.status().is_success() {
        return Err(GoogleDriveError::Request);
    }
    let payload = response
        .json::<FilePageResponse>()
        .map_err(|_| GoogleDriveError::Request)?;
    Ok(FilePage {
        next_page_token: payload.next_page_token,
        files: payload
            .files
            .into_iter()
            .map(FileResponse::into_drive_file)
            .collect(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveFile {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub size: Option<u64>,
    pub modified_time: Option<String>,
    pub md5_checksum: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePage {
    pub next_page_token: Option<String>,
    pub files: Vec<DriveFile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageQuota {
    pub limit: Option<u64>,
    pub usage: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AboutResponse {
    storage_quota: StorageQuotaResponse,
}

#[derive(Deserialize)]
struct StorageQuotaResponse {
    limit: Option<String>,
    usage: Option<String>,
}
#[derive(Deserialize)]
struct RefreshResponse {
    access_token: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilePageResponse {
    next_page_token: Option<String>,
    files: Vec<FileResponse>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileResponse {
    id: String,
    name: String,
    mime_type: String,
    size: Option<String>,
    modified_time: Option<String>,
    md5_checksum: Option<String>,
}

impl FileResponse {
    fn into_drive_file(self) -> DriveFile {
        DriveFile {
            id: self.id,
            name: self.name,
            mime_type: self.mime_type,
            size: self.size.and_then(|size| size.parse().ok()),
            modified_time: self.modified_time,
            md5_checksum: self.md5_checksum,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileMetadata<'a> {
    name: &'a str,
    mime_type: &'a str,
    parents: Vec<&'a str>,
}
#[derive(Debug, thiserror::Error)]
pub enum GoogleDriveError {
    #[error("Google access token refresh failed")]
    TokenRefresh,
    #[error("Google Drive identifier is invalid")]
    InvalidId,
    #[error("Google Drive name is invalid")]
    InvalidName,
    #[error("Google Drive upload session was not created")]
    UploadSession,
    #[error("Google Drive file is too large to preview")]
    TooLarge,
    #[error("Google Drive transfer was cancelled")]
    Cancelled,
    #[error("Google Drive transfer integrity check failed")]
    Integrity,
    #[error("Google Drive request failed")]
    Request,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_response_preserves_metadata_without_content() {
        let response: FilePageResponse = serde_json::from_str(r#"{"files":[{"id":"file-id","name":"report.pdf","mimeType":"application/pdf","size":"42","modifiedTime":"2026-12-22T00:00:00Z"}]}"#).unwrap();
        assert_eq!(response.files[0].id, "file-id");
        assert_eq!(response.files[0].size.as_deref(), Some("42"));
    }

    #[test]
    fn drive_ids_reject_query_injection_and_traversal() {
        assert!(validate_drive_id("root").is_ok());
        assert!(validate_drive_id("folder_123-abc").is_ok());
        for value in ["", "root' or name contains '", "../root", "a/b", "a\\b"] {
            assert!(matches!(
                validate_drive_id(value),
                Err(GoogleDriveError::InvalidId)
            ));
        }
    }

    #[test]
    fn download_rejects_invalid_file_id_before_network_access() {
        let client = GoogleDriveClient::new("client".to_owned(), None, "refresh".to_owned());
        let mut output = Vec::new();
        assert!(matches!(
            client.download_file("../secret", &mut output, |_, _| {}, || Ok(())),
            Err(GoogleDriveError::InvalidId)
        ));
        assert!(output.is_empty());
        assert!(matches!(
            client.file_size("../secret"),
            Err(GoogleDriveError::InvalidId)
        ));
    }

    #[test]
    fn parses_download_and_upload_range_headers() {
        assert_eq!(
            parse_content_range("bytes 10-19/100"),
            Some((10, 19, Some(100)))
        );
        assert_eq!(parse_content_range("bytes 0-0/1"), Some((0, 0, Some(1))));
        assert_eq!(parse_content_range("bytes 10-19/*"), Some((10, 19, None)));
        assert_eq!(parse_content_range("bytes 19-10/100"), None);
        assert_eq!(parse_upload_range("bytes=0-63"), Some(63));
        assert_eq!(parse_upload_range("bytes=10-63"), None);
        assert_eq!(parse_upload_range("bytes=0-"), None);
    }

    #[test]
    fn upload_session_urls_must_be_google_https() {
        assert!(validate_upload_session_url(
            "https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&upload_id=abc"
        )
        .is_ok());
        for url in [
            "http://www.googleapis.com/upload/drive/v3/files?upload_id=abc",
            "https://evil.example/upload/drive/v3/files?upload_id=abc",
            "https://www.googleapis.com/other/path",
            "not a url",
        ] {
            assert!(
                matches!(
                    validate_upload_session_url(url),
                    Err(GoogleDriveError::UploadSession)
                ),
                "url should be rejected: {url}"
            );
        }
    }

    #[test]
    fn upload_session_entrypoints_validate_before_network_access() {
        let client = GoogleDriveClient::new("client".to_owned(), None, "refresh".to_owned());
        assert!(matches!(
            client.create_upload_session(Some("../bad"), "ok.txt", 4),
            Err(GoogleDriveError::InvalidId)
        ));
        assert!(matches!(
            client.create_upload_session(None, "  ", 4),
            Err(GoogleDriveError::InvalidName)
        ));
        assert!(matches!(
            client.query_upload("https://evil.example/upload/drive/x", 4),
            Err(GoogleDriveError::UploadSession)
        ));
        assert!(matches!(
            client.upload_to_session(
                "https://evil.example/upload/drive/x",
                Path::new("missing.bin"),
                "file.bin",
                4,
                0,
                |_| {},
                || Ok(()),
            ),
            Err(GoogleDriveError::UploadSession)
        ));
        assert!(matches!(
            client.download_file_range("../bad", &mut Vec::new(), 2, Some(4), |_, _| {}, || Ok(())),
            Err(GoogleDriveError::InvalidId)
        ));
    }

    #[test]
    fn copy_validates_inputs_before_network_access() {
        let client = GoogleDriveClient::new("client".to_owned(), None, "refresh".to_owned());
        assert!(matches!(
            client.copy_file("../secret", None, "copy.txt"),
            Err(GoogleDriveError::InvalidId)
        ));
        assert!(matches!(
            client.copy_file("file-id", None, "bad/name"),
            Err(GoogleDriveError::InvalidName)
        ));
    }

    #[test]
    fn rename_and_trash_validate_inputs_before_network_access() {
        let client = GoogleDriveClient::new("client".to_owned(), None, "refresh".to_owned());
        assert!(matches!(
            client.rename_file("../bad", "ok"),
            Err(GoogleDriveError::InvalidId)
        ));
        assert!(matches!(
            client.rename_file("file_1", "  "),
            Err(GoogleDriveError::InvalidName)
        ));
        assert!(matches!(
            client.trash_file("bad'id"),
            Err(GoogleDriveError::InvalidId)
        ));
        assert!(matches!(
            client.read_file_limited("../bad", 1024),
            Err(GoogleDriveError::InvalidId)
        ));
    }

    #[test]
    fn storage_quota_parses_limit_and_usage_strings() {
        let response: AboutResponse = serde_json::from_str(
            r#"{"storageQuota":{"limit":"15000000000","usage":"12400000000"}}"#,
        )
        .unwrap();
        assert_eq!(response.storage_quota.limit.as_deref(), Some("15000000000"));
        assert_eq!(response.storage_quota.usage.as_deref(), Some("12400000000"));

        let unlimited: AboutResponse =
            serde_json::from_str(r#"{"storageQuota":{"usage":"42"}}"#).unwrap();
        assert!(unlimited.storage_quota.limit.is_none());
        assert_eq!(unlimited.storage_quota.usage.as_deref(), Some("42"));
    }

    #[test]
    fn create_and_upload_validate_inputs_before_network_access() {
        let client = GoogleDriveClient::new("client".to_owned(), None, "refresh".to_owned());
        for name in ["", "   ", "../evil", "a/b", "a\\b", "bad\0name"] {
            assert!(matches!(
                client.create_folder(None, name),
                Err(GoogleDriveError::InvalidName)
            ));
            assert!(matches!(
                client.upload_file(None, Path::new("missing"), name, 1, |_| {}, || Ok(())),
                Err(GoogleDriveError::InvalidName)
            ));
        }
        assert!(matches!(
            client.create_folder(Some("bad'id"), "folder"),
            Err(GoogleDriveError::InvalidId)
        ));
    }
}
