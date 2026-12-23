use serde::Deserialize;
use url::Url;

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";

pub struct GoogleDriveClient {
    client_id: String,
    client_secret: Option<String>,
    refresh_token: String,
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
        let folder_id = validate_folder_id(folder_id.unwrap_or("root"))?;
        list_files(&self.refresh_access_token()?, folder_id, 100, page_token)
    }

    fn refresh_access_token(&self) -> Result<String, GoogleDriveError> {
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

fn validate_folder_id(folder_id: &str) -> Result<&str, GoogleDriveError> {
    if folder_id.is_empty()
        || folder_id.len() > 256
        || !folder_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(GoogleDriveError::InvalidFolderId);
    }
    Ok(folder_id)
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
            "nextPageToken,files(id,name,mimeType,size,modifiedTime)",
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
            .map(|file| DriveFile {
                id: file.id,
                name: file.name,
                mime_type: file.mime_type,
                size: file.size.and_then(|size| size.parse().ok()),
                modified_time: file.modified_time,
            })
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
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePage {
    pub next_page_token: Option<String>,
    pub files: Vec<DriveFile>,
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
}
#[derive(Debug, thiserror::Error)]
pub enum GoogleDriveError {
    #[error("Google access token refresh failed")]
    TokenRefresh,
    #[error("Google Drive folder identifier is invalid")]
    InvalidFolderId,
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
    fn folder_ids_reject_query_injection_and_traversal() {
        assert!(validate_folder_id("root").is_ok());
        assert!(validate_folder_id("folder_123-abc").is_ok());
        for value in ["", "root' or name contains '", "../root", "a/b", "a\\b"] {
            assert!(matches!(
                validate_folder_id(value),
                Err(GoogleDriveError::InvalidFolderId)
            ));
        }
    }
}
