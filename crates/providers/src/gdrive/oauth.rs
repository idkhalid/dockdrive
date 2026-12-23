use oauth2::{
    basic::BasicClient, AuthType, AuthUrl, ClientId, CsrfToken, PkceCodeChallenge, RedirectUrl,
    Scope, TokenUrl,
};
use serde::Deserialize;
use std::{
    io::{Read, Write},
    net::{IpAddr, SocketAddr, TcpListener},
    time::Duration,
};
use url::Url;

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOCATION_URL: &str = "https://oauth2.googleapis.com/revoke";
const CALLBACK_PATH: &str = "/oauth2/callback";
const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const DRIVE_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";
const DRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive";
const OPENID_SCOPE: &str = "openid";
const EMAIL_SCOPE: &str = "email";
const ALLOWED_SCOPES: &[&str] = &[
    DRIVE_FILE_SCOPE,
    DRIVE_READONLY_SCOPE,
    DRIVE_SCOPE,
    OPENID_SCOPE,
    EMAIL_SCOPE,
];

pub struct GoogleOAuthFlow {
    client_id: String,
    client_secret: Option<String>,
    scopes: Vec<String>,
    active: Option<GoogleOAuthTransaction>,
}

impl GoogleOAuthFlow {
    pub fn new(
        client_id: impl Into<String>,
        client_secret: Option<String>,
    ) -> Result<Self, OAuthError> {
        Self::with_scopes(
            client_id,
            client_secret,
            vec![
                DRIVE_FILE_SCOPE.to_owned(),
                OPENID_SCOPE.to_owned(),
                EMAIL_SCOPE.to_owned(),
            ],
        )
    }

    pub fn with_scopes(
        client_id: impl Into<String>,
        client_secret: Option<String>,
        scopes: Vec<String>,
    ) -> Result<Self, OAuthError> {
        let client_id = client_id.into();
        if client_id.is_empty() || client_id.len() > 256 {
            return Err(OAuthError::InvalidClientId);
        }

        Ok(Self {
            client_id,
            client_secret,
            scopes: normalize_scopes(scopes)?,
            active: None,
        })
    }

    pub fn begin(&mut self) -> Result<&GoogleOAuthTransaction, OAuthError> {
        if self.active.is_some() {
            return Err(OAuthError::TransactionActive);
        }

        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| OAuthError::LoopbackBind)?;
        let port = listener
            .local_addr()
            .map_err(|_| OAuthError::LoopbackBind)?
            .port();
        let redirect_url = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
        let client = BasicClient::new(
            ClientId::new(self.client_id.clone()),
            None,
            AuthUrl::new(AUTH_URL.to_owned()).expect("Google authorization URL is valid"),
            Some(TokenUrl::new(TOKEN_URL.to_owned()).expect("Google token URL is valid")),
        )
        .set_auth_type(AuthType::RequestBody)
        .set_redirect_uri(
            RedirectUrl::new(redirect_url.clone()).map_err(|_| OAuthError::LoopbackBind)?,
        );
        let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
        let mut request = client.authorize_url(CsrfToken::new_random);
        for scope in &self.scopes {
            request = request.add_scope(Scope::new(scope.clone()));
        }
        let (authorization_url, state) = request
            .add_extra_param("access_type", "offline")
            .add_extra_param("prompt", "consent")
            .set_pkce_challenge(pkce_challenge)
            .url();

        self.active = Some(GoogleOAuthTransaction {
            listener,
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.clone(),
            scopes: self.scopes.clone(),
            authorization_url,
            redirect_url,
            state: state.secret().to_owned(),
            pkce_verifier: pkce_verifier.secret().to_owned(),
        });
        Ok(self.active.as_ref().expect("active transaction was set"))
    }

    pub fn validate_callback(&mut self, callback_url: &str) -> Result<OAuthCallback, OAuthError> {
        let transaction = self.active.take().ok_or(OAuthError::NoActiveTransaction)?;
        transaction.validate_callback(callback_url)
    }

    pub fn exchange_callback(
        &mut self,
        callback_url: &str,
    ) -> Result<GoogleCredentials, OAuthError> {
        let transaction = self.active.take().ok_or(OAuthError::NoActiveTransaction)?;
        let callback = transaction.validate_callback(callback_url)?;
        transaction.exchange(callback)
    }

    pub fn receive_and_exchange(&mut self) -> Result<GoogleCredentials, OAuthError> {
        let callback_url = self
            .active
            .as_ref()
            .ok_or(OAuthError::NoActiveTransaction)?
            .receive_callback()?;
        self.exchange_callback(&callback_url)
    }
}

#[derive(Debug)]
pub struct GoogleOAuthTransaction {
    listener: TcpListener,
    client_id: String,
    client_secret: Option<String>,
    scopes: Vec<String>,
    authorization_url: Url,
    redirect_url: String,
    state: String,
    pkce_verifier: String,
}

impl GoogleOAuthTransaction {
    pub fn authorization_url(&self) -> &Url {
        &self.authorization_url
    }

    pub fn redirect_url(&self) -> &str {
        &self.redirect_url
    }

    pub fn local_addr(&self) -> Result<SocketAddr, OAuthError> {
        self.listener
            .local_addr()
            .map_err(|_| OAuthError::LoopbackBind)
    }

    pub fn pkce_verifier(&self) -> &str {
        &self.pkce_verifier
    }

    pub fn receive_callback(&self) -> Result<String, OAuthError> {
        self.listener
            .set_nonblocking(false)
            .map_err(|_| OAuthError::LoopbackReceive)?;
        let (mut stream, peer) = self
            .listener
            .accept()
            .map_err(|_| OAuthError::LoopbackReceive)?;
        if !matches!(peer.ip(), IpAddr::V4(address) if address.is_loopback()) {
            return Err(OAuthError::LoopbackReceive);
        }
        stream
            .set_read_timeout(Some(Duration::from_secs(300)))
            .map_err(|_| OAuthError::LoopbackReceive)?;
        let mut request = [0_u8; 4096];
        let bytes_read = stream
            .read(&mut request)
            .map_err(|_| OAuthError::LoopbackReceive)?;
        let request =
            std::str::from_utf8(&request[..bytes_read]).map_err(|_| OAuthError::InvalidCallback)?;
        let target = request
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("GET "))
            .and_then(|line| line.split_once(" HTTP/"))
            .map(|(target, _)| target)
            .ok_or(OAuthError::InvalidCallback)?;
        let callback_url = format!("http://127.0.0.1:{}{target}", self.local_addr()?.port());
        let response = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 50\r\nConnection: close\r\n\r\nAuthorization received. You can close this window.";
        stream
            .write_all(response)
            .map_err(|_| OAuthError::LoopbackReceive)?;
        Ok(callback_url)
    }

    fn validate_callback(&self, callback_url: &str) -> Result<OAuthCallback, OAuthError> {
        let callback = Url::parse(callback_url).map_err(|_| OAuthError::InvalidCallback)?;
        let expected = Url::parse(&self.redirect_url).map_err(|_| OAuthError::InvalidCallback)?;
        if callback.scheme() != expected.scheme()
            || callback.host_str() != expected.host_str()
            || callback.port_or_known_default() != expected.port_or_known_default()
            || callback.path() != CALLBACK_PATH
        {
            return Err(OAuthError::InvalidCallback);
        }

        let mut code = None;
        let mut state = None;
        let mut error = None;
        for (key, value) in callback.query_pairs() {
            let value = value.into_owned();
            match key.as_ref() {
                "code" => set_once(&mut code, value)?,
                "state" => set_once(&mut state, value)?,
                "error" => set_once(&mut error, value)?,
                _ => {}
            }
        }

        if state.as_deref() != Some(&self.state) {
            return Err(OAuthError::StateMismatch);
        }
        if let Some(error) = error {
            return Err(OAuthError::ProviderRejected(error));
        }
        code.map(|code| OAuthCallback { code })
            .ok_or(OAuthError::InvalidCallback)
    }

    fn exchange(self, callback: OAuthCallback) -> Result<GoogleCredentials, OAuthError> {
        let form = token_request_form(
            &self.client_id,
            self.client_secret.as_deref(),
            &callback.code,
            &self.redirect_url,
            &self.pkce_verifier,
        );
        let response = reqwest::blocking::Client::new()
            .post(TOKEN_URL)
            .form(&form)
            .send()
            .map_err(|_| OAuthError::TokenExchange)?;
        let status = response.status();
        let response_body = response.text().map_err(|_| OAuthError::TokenExchange)?;
        if !status.is_success() {
            let error =
                serde_json::from_str::<GoogleTokenError>(&response_body).unwrap_or_default();
            log_token_exchange_diagnostic(
                status.as_u16(),
                error.error.as_deref(),
                error.error_description.as_deref(),
                &self.client_id,
                &self.redirect_url,
                &self.scopes,
            );
            return Err(classify_token_exchange_error(
                error.error.as_deref(),
                error.error_description.as_deref(),
            ));
        }
        let token = serde_json::from_str::<GoogleTokenResponse>(&response_body)
            .map_err(|_| OAuthError::TokenExchange)?;
        let refresh_token = token.refresh_token.ok_or(OAuthError::MissingRefreshToken)?;
        let access_token = token.access_token;
        let profile = reqwest::blocking::Client::new()
            .get("https://www.googleapis.com/oauth2/v3/userinfo")
            .bearer_auth(&access_token)
            .send()
            .map_err(|_| OAuthError::ProfileLookup)?
            .error_for_status()
            .map_err(|_| OAuthError::ProfileLookup)?
            .json::<GoogleProfile>()
            .map_err(|_| OAuthError::ProfileLookup)?;
        if profile.sub.is_empty() || profile.email.is_empty() {
            return Err(OAuthError::ProfileLookup);
        }
        Ok(GoogleCredentials {
            provider_account_id: profile.sub,
            email: profile.email,
            refresh_token,
            access_token,
        })
    }
}

#[derive(Deserialize)]
struct GoogleProfile {
    sub: String,
    email: String,
}

#[derive(Default, Deserialize)]
struct GoogleTokenError {
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct GoogleTokenResponse {
    access_token: String,
    refresh_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleCredentials {
    pub provider_account_id: String,
    pub email: String,
    pub refresh_token: String,
    pub access_token: String,
}

pub fn revoke_refresh_token(refresh_token: &str) -> Result<(), OAuthError> {
    reqwest::blocking::Client::new()
        .post(REVOCATION_URL)
        .form(&[("token", refresh_token)])
        .send()
        .map_err(|_| OAuthError::Revocation)?
        .error_for_status()
        .map_err(|_| OAuthError::Revocation)?;
    Ok(())
}

fn normalize_scopes(scopes: Vec<String>) -> Result<Vec<String>, OAuthError> {
    let mut normalized = Vec::new();
    for scope in scopes {
        let scope = scope.trim();
        if scope.is_empty() {
            continue;
        }
        if !ALLOWED_SCOPES.contains(&scope) {
            return Err(OAuthError::InvalidScope);
        }
        if !normalized.iter().any(|existing| existing == scope) {
            normalized.push(scope.to_owned());
        }
    }
    if normalized.is_empty() {
        return Err(OAuthError::InvalidScope);
    }
    for required in [OPENID_SCOPE, EMAIL_SCOPE] {
        if !normalized.iter().any(|scope| scope == required) {
            normalized.push(required.to_owned());
        }
    }
    Ok(normalized)
}

fn set_once(slot: &mut Option<String>, value: String) -> Result<(), OAuthError> {
    if slot.replace(value).is_some() {
        return Err(OAuthError::InvalidCallback);
    }
    Ok(())
}

fn token_request_form<'a>(
    client_id: &'a str,
    client_secret: Option<&'a str>,
    code: &'a str,
    redirect_uri: &'a str,
    code_verifier: &'a str,
) -> Vec<(&'static str, &'a str)> {
    let mut form = vec![
        ("client_id", client_id),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
        ("code_verifier", code_verifier),
    ];
    if let Some(client_secret) = client_secret.filter(|secret| !secret.is_empty()) {
        form.push(("client_secret", client_secret));
    }
    form
}

fn classify_token_exchange_error(error: Option<&str>, description: Option<&str>) -> OAuthError {
    if error == Some("invalid_request")
        && description
            .unwrap_or_default()
            .to_ascii_lowercase()
            .contains("client_secret is missing")
    {
        return OAuthError::ClientSecretMissing;
    }
    OAuthError::TokenExchangeRejected
}

fn log_token_exchange_diagnostic(
    status: u16,
    error: Option<&str>,
    description: Option<&str>,
    client_id: &str,
    redirect_uri: &str,
    scopes: &[String],
) {
    let project_prefix = client_id.split('-').next().unwrap_or("unknown");
    let scopes = scopes
        .iter()
        .map(|scope| scope.rsplit('/').next().unwrap_or(scope))
        .collect::<Vec<_>>()
        .join(",");
    eprintln!(
        "oauth_diagnostic stage=token_exchange http_status={status} oauth_error={} oauth_error_description={} client_project_prefix={project_prefix} client_flow=public_desktop_request_body scopes={scopes} redirect_uri={redirect_uri} pkce_method=S256 client_id_present=true code_present=true redirect_uri_present=true code_verifier_present=true grant_type=authorization_code",
        error.unwrap_or("unavailable"),
        description.unwrap_or("unavailable"),
    );
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthCallback {
    pub code: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum OAuthError {
    #[error("Google OAuth client ID is invalid")]
    InvalidClientId,
    #[error("Google OAuth scope configuration is invalid")]
    InvalidScope,
    #[error("an OAuth transaction is already active")]
    TransactionActive,
    #[error("no OAuth transaction is active")]
    NoActiveTransaction,
    #[error("loopback callback listener could not be created")]
    LoopbackBind,
    #[error("loopback callback could not be received")]
    LoopbackReceive,
    #[error("OAuth callback URL is invalid")]
    InvalidCallback,
    #[error("OAuth callback state did not match")]
    StateMismatch,
    #[error("Google rejected authorization: {0}")]
    ProviderRejected(String),
    #[error("Google token exchange failed")]
    TokenExchange,
    #[error("Google rejected the authorization code; start the connection again")]
    AuthorizationCodeRejected,
    #[error("Google rejected the OAuth client or requested scopes")]
    TokenExchangeRejected,
    #[error("Google OAuth client requires DOCKDRIVE_GOOGLE_CLIENT_SECRET to be configured")]
    ClientSecretMissing,
    #[error("Google did not return a refresh token")]
    MissingRefreshToken,
    #[error("Google account profile could not be retrieved")]
    ProfileLookup,
    #[error("Google token revocation failed")]
    Revocation,
}

#[cfg(test)]
mod tests {
    use super::{GoogleOAuthFlow, OAuthError};

    const CLIENT_ID: &str = "test-client.apps.googleusercontent.com";

    #[test]
    fn authorization_uses_pkce_state_and_least_privilege_scope() {
        let mut flow = GoogleOAuthFlow::new(CLIENT_ID, None).unwrap();
        let transaction = flow.begin().unwrap();
        let query = transaction.authorization_url().query().unwrap();

        assert!(query.contains("code_challenge="));
        assert!(query.contains("code_challenge_method=S256"));
        assert!(query.contains("scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fdrive.file"));
        assert!(!transaction.pkce_verifier().is_empty());
        assert_eq!(
            transaction.local_addr().unwrap().ip().to_string(),
            "127.0.0.1"
        );
    }

    #[test]
    fn configured_scope_is_used_and_identity_scopes_are_kept() {
        let mut flow = GoogleOAuthFlow::with_scopes(
            CLIENT_ID,
            None,
            vec!["https://www.googleapis.com/auth/drive.readonly".to_owned()],
        )
        .unwrap();
        let transaction = flow.begin().unwrap();
        let scope = transaction
            .authorization_url()
            .query_pairs()
            .find(|(key, _)| key == "scope")
            .unwrap()
            .1
            .into_owned();

        assert!(scope.contains("https://www.googleapis.com/auth/drive.readonly"));
        assert!(scope.contains("openid"));
        assert!(scope.contains("email"));
        assert!(!scope.contains("auth/drive.file"));
    }

    #[test]
    fn unknown_or_empty_scope_configuration_is_rejected() {
        assert!(matches!(
            GoogleOAuthFlow::with_scopes(
                CLIENT_ID,
                None,
                vec!["https://www.googleapis.com/auth/gmail.readonly".to_owned()],
            ),
            Err(OAuthError::InvalidScope)
        ));
        assert!(matches!(
            GoogleOAuthFlow::with_scopes(CLIENT_ID, None, Vec::new()),
            Err(OAuthError::InvalidScope)
        ));
    }

    #[test]
    fn missing_client_secret_error_is_mapped_explicitly() {
        assert_eq!(
            super::classify_token_exchange_error(
                Some("invalid_request"),
                Some("client_secret is missing."),
            ),
            OAuthError::ClientSecretMissing
        );
        assert_eq!(
            super::classify_token_exchange_error(Some("invalid_client"), Some("bad client")),
            OAuthError::TokenExchangeRejected
        );
    }

    #[test]
    fn only_one_transaction_can_be_active() {
        let mut flow = GoogleOAuthFlow::new(CLIENT_ID, None).unwrap();
        flow.begin().unwrap();
        assert_eq!(flow.begin().unwrap_err(), OAuthError::TransactionActive);
    }

    #[test]
    fn callback_requires_matching_state_and_expected_redirect() {
        let mut flow = GoogleOAuthFlow::new(CLIENT_ID, None).unwrap();
        let redirect_url = flow.begin().unwrap().redirect_url().to_owned();
        let callback = format!("{redirect_url}?code=authorization-code&state=wrong-state");

        assert_eq!(
            flow.validate_callback(&callback),
            Err(OAuthError::StateMismatch)
        );
    }

    #[test]
    fn callback_accepts_one_matching_authorization_code() {
        let mut flow = GoogleOAuthFlow::new(CLIENT_ID, None).unwrap();
        let transaction = flow.begin().unwrap();
        let redirect_url = transaction.redirect_url().to_owned();
        let state = transaction
            .authorization_url()
            .query_pairs()
            .find(|(key, _)| key == "state")
            .unwrap()
            .1
            .into_owned();
        let callback = format!("{redirect_url}?code=authorization-code&state={state}");

        assert_eq!(
            flow.validate_callback(&callback).unwrap().code,
            "authorization-code"
        );
        assert_eq!(
            flow.validate_callback(&callback),
            Err(OAuthError::NoActiveTransaction)
        );
    }

    #[test]
    fn loopback_listener_accepts_only_the_expected_callback_path() {
        use std::{io::Write, net::TcpStream};

        let mut flow = GoogleOAuthFlow::new(CLIENT_ID, None).unwrap();
        let transaction = flow.begin().unwrap();
        let address = transaction.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            stream
                .write_all(b"GET /oauth2/callback?code=test&state=test HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
                .unwrap();
        });

        let callback = transaction.receive_callback().unwrap();
        handle.join().unwrap();
        assert!(callback.starts_with("http://127.0.0.1:"));
        assert!(callback.contains("/oauth2/callback?code=test&state=test"));
    }

    #[test]
    fn desktop_pkce_token_request_does_not_synthesize_a_client_secret() {
        let form = super::token_request_form(
            "desktop-client",
            None,
            "code",
            "http://127.0.0.1:1234/oauth2/callback",
            "verifier",
        );
        assert_eq!(form.len(), 5);
        assert!(form.iter().all(|(key, _)| *key != "client_secret"));
        assert_eq!(
            form.iter().find(|(key, _)| *key == "grant_type").unwrap().1,
            "authorization_code"
        );
        assert_eq!(
            form.iter()
                .find(|(key, _)| *key == "code_verifier")
                .unwrap()
                .1,
            "verifier"
        );
    }

    #[test]
    fn configured_client_secret_is_sent_only_to_the_token_endpoint() {
        let form = super::token_request_form(
            "desktop-client",
            Some("configured-secret"),
            "code",
            "http://127.0.0.1:1234/oauth2/callback",
            "verifier",
        );
        assert_eq!(
            form.iter()
                .find(|(key, _)| *key == "client_secret")
                .unwrap()
                .1,
            "configured-secret"
        );
    }
}
