//! Async HTTP transport built on `reqwest`, mirroring the original SDK
//! request and stream behavior for `/api/v1/chat/completions`.
//!
//! The synchronous transport in `agent_stream` stays available. This module
//! reuses the same request body builder, headers, SSE decoder, and turn
//! assembler, but sends and reads with async I/O and supports real cancellation
//! and idle timeouts.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use futures_util::StreamExt;
use reqwest::Response;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use tokio::sync::Notify;

use crate::agent_stream::{
    ACTING_USER_HEADER, AgentStreamConfig, AgentStreamError, AgentStreamEvent,
    ChatStreamAssembler, FunctionTool, SSE_GZIP_RECOVERY_HEADER, SSE_GZIP_RECOVERY_VALUE,
    TurnResult, build_chat_request,
};

const PROVIDER_USER_AGENT: &str = "ai-sdk/openai-compatible/0.0.0/codebuff";
/// Match `withGzipRequestBody`: smaller bodies go plain.
const MIN_GZIP_REQUEST_BODY_BYTES: usize = 1024;
const GZIP_REQUEST_LEVEL: u32 = 6;

/// Real async cancellation for streaming requests.
#[derive(Clone, Default)]
pub struct AsyncCancel {
    flag: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl AsyncCancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    /// Resolves once cancellation is requested.
    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AsyncHttpConfig {
    /// Gzip Codebuff request bodies over 1 KiB, with a plain fallback on a
    /// backend `Invalid JSON in request body` refusal.
    pub compress_request_bodies: bool,
    /// Abort a response stream when no chunk arrives for this long.
    pub idle_timeout: Option<Duration>,
    pub connect_timeout: Option<Duration>,
}

/// Reusable async HTTP client.
#[derive(Clone)]
pub struct AsyncHttpClient {
    client: reqwest::Client,
    config: AsyncHttpConfig,
}

impl AsyncHttpClient {
    pub fn new(config: AsyncHttpConfig) -> Result<Self, AgentStreamError> {
        let mut builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        if let Some(connect_timeout) = config.connect_timeout {
            builder = builder.connect_timeout(connect_timeout);
        }
        let client = builder
            .build()
            .map_err(|error| AgentStreamError::Transport(error.to_string()))?;
        Ok(Self { client, config })
    }

    fn headers(config: &AgentStreamConfig) -> Result<HeaderMap, AgentStreamError> {
        let mut headers = HeaderMap::new();
        let invalid = |error: reqwest::header::InvalidHeaderValue| {
            AgentStreamError::Transport(error.to_string())
        };
        headers.insert(
            reqwest::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", config.token)).map_err(invalid)?,
        );
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            reqwest::header::USER_AGENT,
            HeaderValue::from_static(PROVIDER_USER_AGENT),
        );
        headers.insert(
            HeaderName::from_static(SSE_GZIP_RECOVERY_HEADER),
            HeaderValue::from_static(SSE_GZIP_RECOVERY_VALUE),
        );
        if let Some(user_id) = &config.acting_user_id {
            headers.insert(
                HeaderName::from_static(ACTING_USER_HEADER),
                HeaderValue::from_str(user_id).map_err(invalid)?,
            );
        }
        Ok(headers)
    }

    async fn send(
        &self,
        url: &str,
        body: &Value,
        headers: &HeaderMap,
    ) -> Result<Response, AgentStreamError> {
        let body_text = serde_json::to_string(body)
            .map_err(|error| AgentStreamError::Transport(error.to_string()))?;
        let plain_bytes = body_text.as_bytes().to_vec();
        let gzip_bytes = if self.config.compress_request_bodies
            && plain_bytes.len() >= MIN_GZIP_REQUEST_BODY_BYTES
        {
            Some(gzip_bytes(&plain_bytes)?)
        } else {
            None
        };
        let response = if let Some(compressed) = &gzip_bytes {
            let mut request = self.client.post(url).headers(headers.clone()).body(compressed.clone());
            request = request.header(reqwest::header::CONTENT_ENCODING, "gzip");
            let response = request
                .send()
                .await
                .map_err(|error| AgentStreamError::Transport(error.to_string()))?;
            if response.status().as_u16() == 400 {
                let status = response.status();
                let text = response.text().await.unwrap_or_default();
                let unsupported = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("message")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .is_some_and(|message| message == "Invalid JSON in request body");
                if !unsupported {
                    return http_error(status.as_u16(), text);
                }
                self.client
                    .post(url)
                    .headers(headers.clone())
                    .body(plain_bytes)
                    .send()
                    .await
                    .map_err(|error| AgentStreamError::Transport(error.to_string()))?
            } else {
                response
            }
        } else {
            self.client
                .post(url)
                .headers(headers.clone())
                .body(plain_bytes)
                .send()
                .await
                .map_err(|error| AgentStreamError::Transport(error.to_string()))?
        };
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let text = response.text().await.unwrap_or_default();
            return http_error(status, text);
        }
        Ok(response)
    }

    /// Stream one chat-completions turn asynchronously.
    pub async fn stream_agent_turn(
        &self,
        config: &AgentStreamConfig,
        messages: &[Value],
        tools: &[FunctionTool],
        cancel: Option<&AsyncCancel>,
        on_event: &mut dyn FnMut(AgentStreamEvent),
    ) -> Result<TurnResult, AgentStreamError> {
        let body = build_chat_request(config, messages, tools);
        self.stream_agent_body(config, &body, cancel, on_event).await
    }

    /// Stream a chat-completions turn with an explicit body (for example a
    /// request built with extra template fields).
    pub async fn stream_agent_body(
        &self,
        config: &AgentStreamConfig,
        body: &Value,
        cancel: Option<&AsyncCancel>,
        on_event: &mut dyn FnMut(AgentStreamEvent),
    ) -> Result<TurnResult, AgentStreamError> {
        if cancel.is_some_and(AsyncCancel::is_cancelled) {
            return Err(AgentStreamError::Transport("Request aborted".to_string()));
        }
        let headers = Self::headers(config)?;
        let url = config.chat_completions_url();
        let response = if let Some(cancel) = cancel {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(AgentStreamError::Transport("Request aborted".to_string())),
                response = self.send(&url, body, &headers) => response?,
            }
        } else {
            self.send(&url, body, &headers).await?
        };
        let mut assembler = ChatStreamAssembler::new();
        let mut stream = response.bytes_stream();
        loop {
            let next = if let Some(cancel) = cancel {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(AgentStreamError::Transport("Request aborted".to_string())),
                    next = next_chunk(&mut stream, self.config.idle_timeout) => next,
                }
            } else {
                next_chunk(&mut stream, self.config.idle_timeout).await
            };
            match next? {
                None => break,
                Some(bytes) => {
                    if assembler.push_bytes(&bytes, on_event)? {
                        return Ok(assembler.finish(on_event));
                    }
                }
            }
        }
        Ok(assembler.finish(on_event))
    }
}

fn http_error<T>(status: u16, body: String) -> Result<T, AgentStreamError> {
    Err(AgentStreamError::Http { status, body })
}

async fn next_chunk<S>(
    stream: &mut S,
    idle_timeout: Option<Duration>,
) -> Result<Option<bytes::Bytes>, AgentStreamError>
where
    S: futures_util::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Unpin,
{
    let awaited = match idle_timeout {
        Some(timeout) => tokio::time::timeout(timeout, stream.next())
            .await
            .map_err(|_| AgentStreamError::Transport("Response stream idle timeout".to_string()))?,
        None => stream.next().await,
    };
    awaited
        .transpose()
        .map_err(|error| AgentStreamError::Io(error.to_string()))
}

fn gzip_bytes(bytes: &[u8]) -> Result<Vec<u8>, AgentStreamError> {
    use std::io::Write;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(GZIP_REQUEST_LEVEL));
    encoder
        .write_all(bytes)
        .map_err(|error| AgentStreamError::Io(error.to_string()))?;
    encoder
        .finish()
        .map_err(|error| AgentStreamError::Io(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_stream::FunctionTool;
    use serde_json::json;

    #[test]
    fn cancel_flag_and_notification_work() {
        let cancel = AsyncCancel::new();
        assert!(!cancel.is_cancelled());
        cancel.cancel();
        assert!(cancel.is_cancelled());
    }

    #[test]
    fn gzip_round_trips_through_flate2() {
        use std::io::Read;
        let original = b"hello hello hello hello hello hello hello";
        let compressed = gzip_bytes(original).expect("gzip");
        assert!(compressed.len() > 10);
        let mut decoder = flate2::read::GzDecoder::new(&compressed[..]);
        let mut restored = Vec::new();
        decoder.read_to_end(&mut restored).expect("gunzip");
        assert_eq!(restored, original);
    }

    #[test]
    fn request_body_matches_sync_builder() {
        let config = AgentStreamConfig::new("https://codebuff.com", "token");
        let body = build_chat_request(
            &config,
            &[json!({"role": "user", "content": "hi"})],
            &[FunctionTool::new("read_files", "Read files", json!({"type": "object"}))],
        );
        assert_eq!(body["stream"], true);
        assert_eq!(body["model"], "deepseek/deepseek-v4-flash");
        assert_eq!(body["codebuff_metadata"]["run_id"], config.run_id);
    }
}
