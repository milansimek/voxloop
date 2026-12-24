use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use std::time::{Duration, Instant};
use thiserror::Error;
use voxloop_core::{
    API_PREFIX, BrowserActionRequest, BrowserActionResponse, CreateMessageRequest,
    CreateMessageResponse, DeviceInfo, DispatchWaitResponse, MessageStatus, OpenUrlRequest,
    OpenUrlResponse, RegisterSessionRequest, ReplyRequest, ReplyResponse, RoutableSession,
    UploadAttachmentResponse, VoiceMessage, VoicesCatalogResponse, WaitResponse,
    WindowActionRequest, WindowActionResponse,
};

pub const MAX_WAIT_SLICE: Duration = Duration::from_secs(60);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const ATTACHMENT_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const ATTACHMENT_UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);
const WAIT_HTTP_GRACE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub struct DownloadedAttachment {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    pub filename: Option<String>,
}

#[derive(Debug, Error)]
pub enum ClientError {
    #[error("failed to initialize HTTP client: {0}")]
    Build(#[source] reqwest::Error),
    #[error("invalid bearer token header value")]
    InvalidToken,
    #[error("request to {url} failed: {source}")]
    Network {
        url: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("server returned HTTP {status} for {url}: {body}")]
    Http {
        url: String,
        status: StatusCode,
        body: String,
    },
    #[error("failed to parse JSON response from {url}: {source}")]
    Decode {
        url: String,
        #[source]
        source: reqwest::Error,
    },
}

#[derive(Debug, Clone)]
pub struct VoiceClient {
    base_url: String,
    http: Client,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MessagesListPayload {
    Array(Vec<VoiceMessage>),
    Wrapped { messages: Vec<VoiceMessage> },
}

impl VoiceClient {
    pub fn new(base_url: impl Into<String>, token: Option<&str>) -> Result<Self, ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(tok) = token {
            let trimmed = tok.trim();
            if !trimmed.is_empty() {
                let value = HeaderValue::from_str(&format!("Bearer {trimmed}"))
                    .map_err(|_| ClientError::InvalidToken)?;
                headers.insert(AUTHORIZATION, value);
            }
        }

        let http = Client::builder()
            .default_headers(headers)
            .user_agent(concat!("voxloop/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(ClientError::Build)?;

        let base_url = base_url.into().trim_end_matches('/').to_string();
        Ok(Self { base_url, http })
    }

    fn endpoint(&self, suffix: &str) -> String {
        format!("{}{API_PREFIX}{suffix}", self.base_url)
    }

    pub async fn create_message(
        &self,
        req: &CreateMessageRequest,
    ) -> Result<CreateMessageResponse, ClientError> {
        let url = self.endpoint("/messages");
        let resp = self
            .http
            .post(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .json(req)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<CreateMessageResponse>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn wait_for_reply(
        &self,
        id: &str,
        total_timeout: Duration,
    ) -> Result<WaitResponse, ClientError> {
        self.wait_for_reply_with_slice(id, total_timeout, MAX_WAIT_SLICE)
            .await
    }

    pub async fn wait_for_reply_with_slice(
        &self,
        id: &str,
        total_timeout: Duration,
        max_slice: Duration,
    ) -> Result<WaitResponse, ClientError> {
        let deadline = Instant::now() + total_timeout;
        let max_slice = max_slice.max(Duration::from_millis(10));
        let mut backoff = Duration::from_secs(1);

        loop {
            let now = Instant::now();
            let remaining = deadline.saturating_duration_since(now);
            let slice = remaining.min(max_slice);
            let slice_param = format_slice_param(slice);
            let url = self.endpoint(&format!("/messages/{id}/wait?timeout={slice_param}"));
            let req_started = Instant::now();

            match self
                .http
                .get(&url)
                .timeout(slice + WAIT_HTTP_GRACE)
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        backoff = Duration::from_secs(1);
                        let wait_resp = resp
                            .json::<WaitResponse>()
                            .await
                            .map_err(|source| ClientError::Decode { url, source })?;

                        if !wait_resp.timed_out || wait_resp.status != MessageStatus::Waiting {
                            return Ok(wait_resp);
                        }

                        let left = deadline.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Ok(wait_resp);
                        }

                        // Avoid busy-spinning if the server returned timed_out immediately.
                        if req_started.elapsed() < Duration::from_millis(50) {
                            tokio::time::sleep(left.min(Duration::from_millis(50))).await;
                        }
                    } else if is_transient_status(status) {
                        let left = deadline.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Ok(timeout_response(id));
                        }
                        tokio::time::sleep(backoff.min(left)).await;
                        backoff = (backoff * 2).min(Duration::from_secs(5));
                    } else {
                        let body = resp.text().await.unwrap_or_default();
                        return Err(ClientError::Http { url, status, body });
                    }
                }
                Err(source) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(ClientError::Network { url, source });
                    }
                    tokio::time::sleep(backoff.min(left)).await;
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                }
            }
        }
    }

    pub async fn reply_message(
        &self,
        id: &str,
        req: &ReplyRequest,
    ) -> Result<ReplyResponse, ClientError> {
        let url = self.endpoint(&format!("/messages/{id}/reply"));
        let resp = self
            .http
            .post(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .json(req)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<ReplyResponse>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn dismiss_message(
        &self,
        id: &str,
    ) -> Result<Option<serde_json::Value>, ClientError> {
        let url = self.endpoint(&format!("/messages/{id}/dismiss"));
        let resp = self
            .http
            .post(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        let body = resp.text().await.unwrap_or_default();
        if body.trim().is_empty() {
            return Ok(None);
        }
        Ok(serde_json::from_str(&body).ok())
    }

    pub async fn list_messages(&self, include_all: bool) -> Result<Vec<VoiceMessage>, ClientError> {
        let url = if include_all {
            self.endpoint("/messages")
        } else {
            self.endpoint("/messages?status=waiting")
        };

        let resp = self
            .http
            .get(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        let payload = resp
            .json::<MessagesListPayload>()
            .await
            .map_err(|source| ClientError::Decode { url, source })?;

        let mut messages = match payload {
            MessagesListPayload::Array(v) => v,
            MessagesListPayload::Wrapped { messages } => messages,
        };

        if !include_all {
            messages.retain(|m| m.status == MessageStatus::Waiting);
        }
        Ok(messages)
    }

    pub async fn register_session(
        &self,
        req: &RegisterSessionRequest,
    ) -> Result<RoutableSession, ClientError> {
        let url = self.endpoint("/sessions/register");
        let resp = self
            .http
            .post(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .json(req)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<RoutableSession>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn list_sessions(&self) -> Result<Vec<RoutableSession>, ClientError> {
        let url = self.endpoint("/sessions");
        let resp = self
            .http
            .get(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<Vec<RoutableSession>>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn wait_for_dispatch(
        &self,
        peer: &str,
        total_timeout: Duration,
    ) -> Result<DispatchWaitResponse, ClientError> {
        self.wait_for_dispatch_with_slice(peer, total_timeout, MAX_WAIT_SLICE)
            .await
    }

    pub async fn wait_for_dispatch_with_slice(
        &self,
        peer: &str,
        total_timeout: Duration,
        max_slice: Duration,
    ) -> Result<DispatchWaitResponse, ClientError> {
        let deadline = Instant::now() + total_timeout;
        let max_slice = max_slice.max(Duration::from_millis(10));
        let mut backoff = Duration::from_secs(1);

        loop {
            let now = Instant::now();
            let remaining = deadline.saturating_duration_since(now);
            let slice = remaining.min(max_slice);
            let slice_param = format_slice_param(slice);
            let url = self.endpoint(&format!("/sessions/{peer}/wait?timeout={slice_param}"));
            let req_started = Instant::now();

            match self
                .http
                .get(&url)
                .timeout(slice + WAIT_HTTP_GRACE)
                .send()
                .await
            {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        backoff = Duration::from_secs(1);
                        let wait_resp = resp
                            .json::<DispatchWaitResponse>()
                            .await
                            .map_err(|source| ClientError::Decode { url, source })?;

                        if !wait_resp.dispatches.is_empty() || !wait_resp.timed_out {
                            return Ok(wait_resp);
                        }

                        let left = deadline.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Ok(wait_resp);
                        }

                        if req_started.elapsed() < Duration::from_millis(50) {
                            tokio::time::sleep(left.min(Duration::from_millis(50))).await;
                        }
                    } else if is_transient_status(status) {
                        let left = deadline.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Ok(dispatch_timeout_response(peer));
                        }
                        tokio::time::sleep(backoff.min(left)).await;
                        backoff = (backoff * 2).min(Duration::from_secs(5));
                    } else {
                        let body = resp.text().await.unwrap_or_default();
                        return Err(ClientError::Http { url, status, body });
                    }
                }
                Err(source) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(ClientError::Network { url, source });
                    }
                    tokio::time::sleep(backoff.min(left)).await;
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                }
            }
        }
    }

    pub async fn list_voices(&self) -> Result<VoicesCatalogResponse, ClientError> {
        let url = self.endpoint("/voices?agent_filtered=true");
        let resp = self
            .http
            .get(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<VoicesCatalogResponse>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn open_url(&self, req: &OpenUrlRequest) -> Result<OpenUrlResponse, ClientError> {
        let url = self.endpoint("/open");
        let resp = self
            .http
            .post(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .json(req)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<OpenUrlResponse>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn browser_action(
        &self,
        req: &BrowserActionRequest,
    ) -> Result<BrowserActionResponse, ClientError> {
        let url = self.endpoint("/browser/action");
        let resp = self
            .http
            .post(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .json(req)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<BrowserActionResponse>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn window_action(
        &self,
        req: &WindowActionRequest,
    ) -> Result<WindowActionResponse, ClientError> {
        let url = self.endpoint("/desktop/window");
        let resp = self
            .http
            .post(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .json(req)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<WindowActionResponse>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn list_devices(&self) -> Result<Vec<DeviceInfo>, ClientError> {
        let url = self.endpoint("/devices");
        let resp = self
            .http
            .get(&url)
            .timeout(DEFAULT_REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<Vec<DeviceInfo>>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn upload_attachment(
        &self,
        filename: &str,
        bytes: Vec<u8>,
        mime_hint: Option<&str>,
    ) -> Result<UploadAttachmentResponse, ClientError> {
        let url = self.endpoint("/attachments");
        let mut part = reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string());
        if let Some(mime) = mime_hint {
            part = part.mime_str(mime).map_err(ClientError::Build)?;
        }
        let form = reqwest::multipart::Form::new().part("file", part);

        let resp = self
            .http
            .post(&url)
            .timeout(ATTACHMENT_UPLOAD_TIMEOUT)
            .multipart(form)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        resp.json::<UploadAttachmentResponse>()
            .await
            .map_err(|source| ClientError::Decode { url, source })
    }

    pub async fn download_attachment(&self, id: &str) -> Result<DownloadedAttachment, ClientError> {
        let url = self.endpoint(&format!("/attachments/{id}"));
        let resp = self
            .http
            .get(&url)
            .timeout(ATTACHMENT_DOWNLOAD_TIMEOUT)
            .send()
            .await
            .map_err(|source| ClientError::Network {
                url: url.clone(),
                source,
            })?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(ClientError::Http { url, status, body });
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        let filename = resp
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_disposition_filename);

        let bytes = resp
            .bytes()
            .await
            .map_err(|source| ClientError::Network { url, source })?;

        Ok(DownloadedAttachment {
            bytes: bytes.to_vec(),
            content_type,
            filename,
        })
    }
}

fn parse_content_disposition_filename(header_val: &str) -> Option<String> {
    for part in header_val.split(';').skip(1) {
        let trimmed = part.trim();
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("filename") {
            let unquoted = val.trim().trim_matches('"').trim();
            if !unquoted.is_empty() {
                return Some(unquoted.to_string());
            }
        }
    }
    None
}

fn format_slice_param(d: Duration) -> String {
    let secs = d.as_secs();
    if secs >= 1 {
        format!("{secs}s")
    } else {
        let ms = d.as_millis().max(1);
        format!("{ms}ms")
    }
}

fn is_transient_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS
    )
}

fn timeout_response(id: &str) -> WaitResponse {
    WaitResponse {
        id: id.to_string(),
        status: MessageStatus::Waiting,
        reply: None,
        via: None,
        reply_attachments: Vec::new(),
        replied_at: None,
        timed_out: true,
    }
}

fn dispatch_timeout_response(peer: &str) -> DispatchWaitResponse {
    DispatchWaitResponse {
        peer: peer.to_string(),
        dispatches: Vec::new(),
        timed_out: true,
        assigned_voice: None,
        voice_label: None,
        voice_style_hint: None,
    }
}
