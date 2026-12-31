//! Release download client ported from `http.js`, built on `ureq`.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::future::Future;
use std::sync::OnceLock;
use std::path::Path;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use thiserror::Error;

use crate::http_policy::{
    is_retryable_status, parse_content_range, proxy_url_from_env, should_bypass_proxy,
};
use crate::redirect::evaluate_redirect;
use crate::web_url::{hostname, parse_absolute};

const MAX_TEXT_BYTES: u64 = 10 * 1024 * 1024;
const DEFAULT_TIMEOUT_SECONDS: u64 = 30;
const DEFAULT_MAX_REDIRECTS: u32 = 10;
const DEFAULT_MAX_ATTEMPTS: u32 = 3;
const DEFAULT_BASE_DELAY_MS: u64 = 1000;

#[derive(Debug, Error)]
#[error("{message}")]
pub struct DownloadError {
    pub message: String,
    pub code: Option<&'static str>,
    pub retryable: bool,
    pub request_url: Option<String>,
    pub status_code: Option<u16>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

impl DownloadError {
    fn new(message: impl Into<String>, retryable: bool, request_url: Option<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            retryable,
            request_url,
            status_code: None,
            downloaded_bytes: None,
            total_bytes: None,
        }
    }

    fn http_status(message: impl Into<String>, status: u16, request_url: String) -> Self {
        Self {
            message: message.into(),
            code: None,
            retryable: is_retryable_status(status),
            request_url: Some(request_url),
            status_code: Some(status),
            downloaded_bytes: None,
            total_bytes: None,
        }
    }

    fn incomplete(
        message: impl Into<String>,
        request_url: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    ) -> Self {
        Self {
            message: message.into(),
            code: Some("EINCOMPLETE"),
            retryable: true,
            request_url: Some(request_url),
            status_code: None,
            downloaded_bytes: Some(downloaded_bytes),
            total_bytes,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub user_agent: String,
    pub timeout: Duration,
    pub max_redirects: u32,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            user_agent: format!("freebuff/{}", env!("CARGO_PKG_VERSION")),
            timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECONDS),
            max_redirects: DEFAULT_MAX_REDIRECTS,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub resumed_from: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadResult {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub resumed_from: u64,
    pub response_url: String,
}

#[derive(Debug, Clone)]
pub struct RetryInfo {
    pub attempt: u32,
    pub next_attempt: u32,
    pub delay: Duration,
    pub message: String,
}

fn file_size(path: &Path) -> io::Result<u64> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(metadata.len()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    }
}

fn remove_file_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn build_agent_ureq<E: Fn(&str) -> Option<String>>(
    config: &ClientConfig,
    target_url: &str,
    get_env: &E,
) -> Result<ureq::Agent, DownloadError> {
    let parsed = parse_absolute(target_url)
        .map_err(|_| DownloadError::new(format!("Unsupported URL: {target_url}"), false, None))?;
    let scheme = parsed.scheme().to_string();
    let host = hostname(&parsed);

    let no_proxy = get_env("NO_PROXY")
        .filter(|value| !value.is_empty())
        .or_else(|| get_env("no_proxy").filter(|value| !value.is_empty()));
    let bypass_proxy = should_bypass_proxy(no_proxy.as_deref(), &host);
    let proxy_url = if bypass_proxy {
        None
    } else {
        proxy_url_from_env(get_env, &scheme)
    };

    let builder = ureq::AgentBuilder::new()
        .redirects(0)
        .user_agent(&config.user_agent)
        .timeout_connect(config.timeout)
        .timeout_read(config.timeout)
        .timeout_write(config.timeout);

    let builder = match proxy_url {
        None => builder,
        Some(proxy_url) => {
            let proxy = parse_absolute(&proxy_url).map_err(|_| {
                DownloadError::new(
                    format!("Unsupported proxy protocol: {proxy_url}"),
                    false,
                    Some(target_url.to_string()),
                )
            })?;
            if proxy.scheme() != "http" && proxy.scheme() != "https" {
                return Err(DownloadError::new(
                    format!("Unsupported proxy protocol: {}:", proxy.scheme()),
                    false,
                    Some(target_url.to_string()),
                ));
            }
            let proxy = ureq::Proxy::new(&proxy_url).map_err(|error| {
                DownloadError::new(
                    format!("Proxy configuration failed: {error}"),
                    true,
                    Some(target_url.to_string()),
                )
            })?;
            builder.proxy(proxy)
        }
    };

    Ok(builder.build())
}

static DOWNLOAD_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

fn download_runtime() -> &'static tokio::runtime::Runtime {
    DOWNLOAD_RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("download tokio runtime")
    })
}

/// Run a download HTTP future from a sync caller. Callers must not hold a
/// Tokio runtime on the current thread.
fn block_on<F: Future>(future: F) -> F::Output {
    download_runtime().block_on(future)
}

fn build_client<E: Fn(&str) -> Option<String>>(
    config: &ClientConfig,
    target_url: &str,
    get_env: &E,
) -> Result<reqwest::Client, DownloadError> {
    let parsed = parse_absolute(target_url)
        .map_err(|_| DownloadError::new(format!("Unsupported URL: {target_url}"), false, None))?;
    let scheme = parsed.scheme().to_string();
    let host = hostname(&parsed);
    let no_proxy = get_env("NO_PROXY")
        .filter(|value| !value.is_empty())
        .or_else(|| get_env("no_proxy").filter(|value| !value.is_empty()));
    let bypass_proxy = should_bypass_proxy(no_proxy.as_deref(), &host);
    let proxy_url = if bypass_proxy {
        None
    } else {
        proxy_url_from_env(get_env, &scheme)
    };
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(&config.user_agent)
        .connect_timeout(config.timeout)
        .read_timeout(config.timeout);
    if let Some(proxy_url) = proxy_url {
        let proxy = parse_absolute(&proxy_url).map_err(|_| {
            DownloadError::new(
                format!("Unsupported proxy protocol: {proxy_url}"),
                false,
                Some(target_url.to_string()),
            )
        })?;
        if proxy.scheme() != "http" && proxy.scheme() != "https" {
            return Err(DownloadError::new(
                format!("Unsupported proxy protocol: {}:", proxy.scheme()),
                false,
                Some(target_url.to_string()),
            ));
        }
        let proxy = reqwest::Proxy::all(&proxy_url).map_err(|error| {
            DownloadError::new(
                format!("Proxy configuration failed: {error}"),
                true,
                Some(target_url.to_string()),
            )
        })?;
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(|error| {
        DownloadError::new(
            format!("Request failed: {error}"),
            true,
            Some(target_url.to_string()),
        )
    })
}

fn to_header_map(headers: &[(&str, &str)]) -> Result<HeaderMap, DownloadError> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|error| {
            DownloadError::new(format!("Invalid header name: {error}"), false, None)
        })?;
        let header_value = HeaderValue::from_str(value).map_err(|error| {
            DownloadError::new(format!("Invalid header value: {error}"), false, None)
        })?;
        map.insert(header_name, header_value);
    }
    Ok(map)
}

async fn get_with_env_async<E: Fn(&str) -> Option<String>>(
    url: &str,
    headers: &[(&str, &str)],
    config: &ClientConfig,
    get_env: &E,
) -> Result<(reqwest::Response, String), DownloadError> {
    let original_url = url.to_string();
    let mut current_url = original_url.clone();
    let mut redirect_count = 0u32;
    let header_map = to_header_map(headers)?;
    loop {
        let client = build_client(config, &current_url, get_env)?;
        let response = client
            .get(&current_url)
            .headers(header_map.clone())
            .send()
            .await
            .map_err(|error| {
                DownloadError::new(
                    format!("Request failed: {error}"),
                    true,
                    Some(current_url.clone()),
                )
            })?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
                .ok_or_else(|| {
                    DownloadError::new(
                        format!("Redirect {status} missing Location header."),
                        false,
                        Some(current_url.clone()),
                    )
                })?;
            if redirect_count >= config.max_redirects {
                return Err(DownloadError::new(
                    "Too many redirects.",
                    false,
                    Some(current_url),
                ));
            }
            match evaluate_redirect(&current_url, &location, Some(&original_url)) {
                Ok(next_url) => {
                    current_url = next_url;
                    redirect_count += 1;
                }
                Err(reason) => {
                    return Err(DownloadError {
                        message: reason,
                        code: Some("EREDIRECT_REFUSED"),
                        retryable: false,
                        request_url: Some(current_url),
                        status_code: None,
                        downloaded_bytes: None,
                        total_bytes: None,
                    });
                }
            }
            continue;
        }
        return Ok((response, current_url));
    }
}

async fn read_text_limited(
    mut response: reqwest::Response,
    url: &str,
) -> Result<String, DownloadError> {
    let mut bytes: Vec<u8> = Vec::new();
    loop {
        let chunk = response.chunk().await.map_err(|error| {
            DownloadError::new(
                format!("Failed to read response: {error}"),
                true,
                Some(url.to_string()),
            )
        })?;
        let Some(chunk) = chunk else {
            break;
        };
        let remaining = (MAX_TEXT_BYTES as usize).saturating_sub(bytes.len());
        if remaining == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Async fetch a small text response.
pub async fn get_text_async<E: Fn(&str) -> Option<String>>(
    url: &str,
    config: &ClientConfig,
    get_env: &E,
) -> Result<(u16, String), DownloadError> {
    let (response, response_url) = get_with_env_async(url, &[], config, get_env).await?;
    let status = response.status().as_u16();
    let text = read_text_limited(response, &response_url).await?;
    Ok((status, text))
}

/// Async POST a JSON body and read a small text response.
pub async fn post_json_async<E: Fn(&str) -> Option<String>>(
    url: &str,
    body: &serde_json::Value,
    config: &ClientConfig,
    get_env: &E,
) -> Result<(u16, String), DownloadError> {
    let client = build_client(config, url, get_env)?;
    let response = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(|error| {
            DownloadError::new(format!("Request failed: {error}"), true, Some(url.to_string()))
        })?;
    let status = response.status().as_u16();
    let text = read_text_limited(response, url).await?;
    Ok((status, text))
}

/// Async authenticated JSON request without redirects.
pub async fn api_json_request_async<E: Fn(&str) -> Option<String>>(
    method: &str,
    url: &str,
    body: Option<&serde_json::Value>,
    token: &str,
    config: &ClientConfig,
    get_env: &E,
) -> Result<(u16, String), DownloadError> {
    let client = build_client(config, url, get_env)?;
    let method_value = match method {
        "GET" => reqwest::Method::GET,
        "PUT" => reqwest::Method::PUT,
        "POST" => reqwest::Method::POST,
        _ => {
            return Err(DownloadError::new(
                format!("Unsupported method: {method}"),
                false,
                Some(url.to_string()),
            ));
        }
    };
    let mut request = client
        .request(method_value, url)
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json");
    if let Some(body) = body {
        request = request.body(body.to_string());
    }
    let response = request.send().await.map_err(|error| {
        DownloadError::new(format!("Request failed: {error}"), true, Some(url.to_string()))
    })?;
    let status = response.status().as_u16();
    let text = read_text_limited(response, url).await?;
    Ok((status, text))
}

/// Async POST JSON to the Codebuff web API with both auth headers.
pub async fn web_api_post_async(
    url: &str,
    body: &serde_json::Value,
    api_key: &str,
    timeout: Duration,
    user_agent: &str,
    get_env: &dyn Fn(&str) -> Option<String>,
) -> Result<(u16, String), DownloadError> {
    let config = ClientConfig {
        user_agent: user_agent.to_string(),
        timeout,
        ..ClientConfig::default()
    };
    let env = |key: &str| get_env(key);
    let client = build_client(&config, url, &env)?;
    let response = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {api_key}"))
        .header("x-codebuff-api-key", api_key)
        .body(body.to_string())
        .send()
        .await
        .map_err(|error| {
            DownloadError::new(format!("Request failed: {error}"), true, Some(url.to_string()))
        })?;
    let status = response.status().as_u16();
    let text = read_text_limited(response, url).await?;
    Ok((status, text))
}

/// Fetch a small text response (registry metadata) with the same redirect
/// and proxy policy as downloads.
/// Send an authenticated JSON request without following redirects. Used by
/// the account setup-import endpoints. A 3xx response is returned as its
/// status so callers treat it as a failure, matching `redirect: 'error'`.
/// POST a JSON body to the Codebuff web API. Sends both auth headers and
/// never follows redirects, matching `/api/v1/*` calls.
/// Fetch a small text response (registry metadata) with the same redirect
/// and proxy policy as downloads.
pub fn get_text<E: Fn(&str) -> Option<String>>(
    url: &str,
    config: &ClientConfig,
    get_env: &E,
) -> Result<(u16, String), DownloadError> {
    block_on(get_text_async(url, config, get_env))
}

/// POST a JSON body and read a small text response (login endpoints).
pub fn post_json<E: Fn(&str) -> Option<String>>(
    url: &str,
    body: &serde_json::Value,
    config: &ClientConfig,
    get_env: &E,
) -> Result<(u16, String), DownloadError> {
    block_on(post_json_async(url, body, config, get_env))
}

/// Send an authenticated JSON request without following redirects.
pub fn api_json_request<E: Fn(&str) -> Option<String>>(
    method: &str,
    url: &str,
    body: Option<&serde_json::Value>,
    token: &str,
    config: &ClientConfig,
    get_env: &E,
) -> Result<(u16, String), DownloadError> {
    block_on(api_json_request_async(method, url, body, token, config, get_env))
}

/// POST a JSON body to the Codebuff web API. Sends both auth headers and
/// never follows redirects, matching `/api/v1/*` calls.
pub fn web_api_post(
    url: &str,
    body: &serde_json::Value,
    api_key: &str,
    timeout: Duration,
    user_agent: &str,
    get_env: &dyn Fn(&str) -> Option<String>,
) -> Result<(u16, String), DownloadError> {
    block_on(web_api_post_async(
        url, body, api_key, timeout, user_agent, get_env,
    ))
}

/// One streaming API response: status plus an unbuffered body reader.
pub struct ApiStreamResponse {
    pub status: u16,
    pub reader: Box<dyn Read>,
}

/// POST JSON and leave the response body unread so the caller can consume an
/// SSE stream incrementally. Redirects are not followed.
pub fn api_stream_request<E: Fn(&str) -> Option<String>>(
    url: &str,
    body: &serde_json::Value,
    token: &str,
    user_agent: &str,
    headers: &[(&str, &str)],
    config: &ClientConfig,
    get_env: &E,
) -> Result<ApiStreamResponse, DownloadError> {
    let agent = build_agent_ureq(config, url, get_env)?;
    let mut request = agent
        .post(url)
        .set("authorization", &format!("Bearer {token}"))
        .set("content-type", "application/json")
        .set("user-agent", user_agent);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    let result = request.send_string(&body.to_string());
    let response = match result {
        Ok(response) => response,
        Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(error)) => {
            return Err(DownloadError::new(
                format!("Request failed: {error}"),
                true,
                Some(url.to_string()),
            ));
        }
    };
    let status = response.status();
    Ok(ApiStreamResponse {
        status,
        reader: Box::new(response.into_reader()),
    })
}

/// Download `url` into `destination`, resuming a saved partial file when the
/// server supports Range requests. Async version built on `reqwest`.
pub async fn download_file_async<E, F>(
    url: &str,
    destination: &Path,
    config: &ClientConfig,
    headers: &[(&str, &str)],
    get_env: &E,
    mut on_progress: F,
) -> Result<DownloadResult, DownloadError>
where
    E: Fn(&str) -> Option<String>,
    F: FnMut(Progress),
{
    let mut resumed_from = file_size(destination).map_err(|error| {
        DownloadError::new(
            format!("Failed to read download file: {error}"),
            false,
            Some(url.to_string()),
        )
    })?;

    let mut request_headers: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
    if resumed_from > 0 {
        request_headers.push(("Range".to_string(), format!("bytes={resumed_from}-")));
    }
    let header_refs: Vec<(&str, &str)> = request_headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();

    let (mut response, response_url) =
        get_with_env_async(url, &header_refs, config, get_env).await?;
    let status = response.status().as_u16();
    let content_range = response
        .headers()
        .get("content-range")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_content_range);

    if status == 416 && content_range.map(|range| range.total) == Some(resumed_from) {
        return Ok(DownloadResult {
            downloaded_bytes: resumed_from,
            total_bytes: Some(resumed_from),
            resumed_from,
            response_url,
        });
    }

    if status == 416 {
        remove_file_if_present(destination).map_err(|error| {
            DownloadError::new(
                format!("Failed to remove partial download: {error}"),
                false,
                Some(response_url.clone()),
            )
        })?;
        return Err(DownloadError {
            message: "Saved partial download is no longer valid".to_string(),
            code: None,
            retryable: true,
            request_url: Some(response_url),
            status_code: Some(status),
            downloaded_bytes: None,
            total_bytes: None,
        });
    }

    let mut append = false;
    let total_bytes: Option<u64>;
    let mut expected_response_bytes: Option<u64> = None;

    match status {
        206 => {
            let Some(range) = content_range else {
                remove_file_if_present(destination).ok();
                return Err(DownloadError {
                    message: format!("Download resume mismatch: expected byte {resumed_from}"),
                    code: None,
                    retryable: true,
                    request_url: Some(response_url),
                    status_code: Some(status),
                    downloaded_bytes: None,
                    total_bytes: None,
                });
            };
            if range.start != Some(resumed_from) {
                remove_file_if_present(destination).ok();
                return Err(DownloadError {
                    message: format!("Download resume mismatch: expected byte {resumed_from}"),
                    code: None,
                    retryable: true,
                    request_url: Some(response_url),
                    status_code: Some(status),
                    downloaded_bytes: None,
                    total_bytes: None,
                });
            }
            total_bytes = Some(range.total);
            expected_response_bytes = match (range.start, range.end) {
                (Some(start), Some(end)) => Some(end - start + 1),
                _ => None,
            };
            append = true;
        }
        200 => {
            resumed_from = 0;
            total_bytes = response
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok());
        }
        other => {
            return Err(DownloadError::http_status(
                format!("Download failed: HTTP {other}"),
                other,
                response_url,
            ));
        }
    }

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(destination)
        .map_err(|error| {
            DownloadError::new(
                format!("Failed to open download file: {error}"),
                false,
                Some(response_url.clone()),
            )
        })?;

    let mut downloaded_bytes = resumed_from;

    loop {
        let chunk = match response.chunk().await {
            Ok(chunk) => chunk,
            Err(error) => {
                let size = file_size(destination).unwrap_or(0);
                return Err(DownloadError {
                    message: format!("Download failed: {error}"),
                    code: None,
                    retryable: true,
                    request_url: Some(response_url),
                    status_code: None,
                    downloaded_bytes: Some(size),
                    total_bytes,
                });
            }
        };
        let Some(chunk) = chunk else {
            break;
        };
        if let Err(error) = file.write_all(&chunk) {
            return Err(DownloadError::new(
                format!("Failed to write download file: {error}"),
                false,
                Some(response_url),
            ));
        }
        downloaded_bytes += chunk.len() as u64;
        on_progress(Progress {
            downloaded_bytes,
            total_bytes,
            resumed_from,
        });
    }

    file.flush().map_err(|error| {
        DownloadError::new(
            format!("Failed to write download file: {error}"),
            false,
            Some(response_url.clone()),
        )
    })?;
    drop(file);

    let downloaded_bytes = file_size(destination).map_err(|error| {
        DownloadError::new(
            format!("Failed to read download file: {error}"),
            false,
            Some(response_url.clone()),
        )
    })?;

    let response_bytes = downloaded_bytes - resumed_from;
    if let Some(expected) = expected_response_bytes
        && response_bytes != expected
    {
        if response_bytes > expected {
            remove_file_if_present(destination).ok();
        }
        return Err(DownloadError::incomplete(
            format!(
                "Download incomplete: response contained {response_bytes} of {expected} bytes"
            ),
            response_url,
            file_size(destination).unwrap_or(0),
            total_bytes,
        ));
    }
    if let Some(total) = total_bytes
        && downloaded_bytes != total
    {
        return Err(DownloadError::incomplete(
            format!("Download incomplete: received {downloaded_bytes} of {total} bytes"),
            response_url,
            downloaded_bytes,
            total_bytes,
        ));
    }

    Ok(DownloadResult {
        downloaded_bytes,
        total_bytes,
        resumed_from,
        response_url,
    })
}

/// Sync wrapper around [`download_file_async`] for existing callers.
pub fn download_file<E, F>(
    url: &str,
    destination: &Path,
    config: &ClientConfig,
    headers: &[(&str, &str)],
    get_env: &E,
    on_progress: F,
) -> Result<DownloadResult, DownloadError>
where
    E: Fn(&str) -> Option<String>,
    F: FnMut(Progress),
{
    block_on(download_file_async(
        url,
        destination,
        config,
        headers,
        get_env,
        on_progress,
    ))
}

pub fn with_retries<T>(
    max_attempts: u32,
    base_delay: Duration,
    mut operation: impl FnMut(u32) -> Result<T, DownloadError>,
    mut on_retry: impl FnMut(&RetryInfo),
) -> Result<T, DownloadError> {
    let max_attempts = max_attempts.max(1);
    let mut attempt = 1u32;

    loop {
        match operation(attempt) {
            Ok(value) => return Ok(value),
            Err(error) => {
                if attempt >= max_attempts || !error.retryable {
                    return Err(error);
                }

                let factor = 1u32 << (attempt - 1).min(31);
                let delay = base_delay.saturating_mul(factor);
                on_retry(&RetryInfo {
                    attempt,
                    next_attempt: attempt + 1,
                    delay,
                    message: error.message.clone(),
                });
                std::thread::sleep(delay);
                attempt += 1;
            }
        }
    }
}

pub fn default_max_attempts() -> u32 {
    DEFAULT_MAX_ATTEMPTS
}

pub fn default_base_delay() -> Duration {
    Duration::from_millis(DEFAULT_BASE_DELAY_MS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn missing_path() -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "freebuff-download-test-{}-{nanos}.part",
            std::process::id()
        ))
    }

    #[test]
    fn missing_file_has_zero_size() {
        assert_eq!(file_size(&missing_path()).expect("stat missing file"), 0);
    }

    #[test]
    fn removing_missing_file_is_ok() {
        assert!(remove_file_if_present(&missing_path()).is_ok());
    }

    #[test]
    fn retryable_flag_follows_status_code() {
        let retryable = DownloadError::http_status("busy", 503, "https://x".to_string());
        assert!(retryable.retryable);
        let not_retryable = DownloadError::http_status("gone", 404, "https://x".to_string());
        assert!(!not_retryable.retryable);
    }

    #[test]
    fn unsupported_proxy_protocol_is_rejected() {
        let config = ClientConfig::default();
        let env = |name: &str| match name {
            "HTTPS_PROXY" => Some("ftp://proxy.example".to_string()),
            _ => None,
        };
        let error = build_client(&config, "https://codebuff.com/file", &env)
            .expect_err("unsupported proxy must fail");
        assert_eq!(error.message, "Unsupported proxy protocol: ftp:");
    }

    #[test]
    fn bypassed_proxy_is_ignored() {
        let config = ClientConfig::default();
        let env = |name: &str| match name {
            "HTTPS_PROXY" => Some("ftp://proxy.example".to_string()),
            "NO_PROXY" => Some("codebuff.com".to_string()),
            _ => None,
        };
        assert!(build_client(&config, "https://codebuff.com/file", &env).is_ok());
    }

    #[test]
    fn retries_until_success() {
        let mut attempts = Vec::new();
        let result = with_retries(
            3,
            Duration::ZERO,
            |attempt| {
                attempts.push(attempt);
                if attempt < 3 {
                    Err(DownloadError::new("transient", true, None))
                } else {
                    Ok("done")
                }
            },
            |_info| {},
        );
        assert_eq!(result.expect("retry succeeds"), "done");
        assert_eq!(attempts, vec![1, 2, 3]);
    }

    #[test]
    fn non_retryable_error_stops_immediately() {
        let mut calls = 0;
        let result = with_retries::<()>(
            3,
            Duration::ZERO,
            |_attempt| {
                calls += 1;
                Err(DownloadError::new("permanent", false, None))
            },
            |_info| {},
        );
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}
