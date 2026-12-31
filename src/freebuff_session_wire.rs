//! Freebuff session HTTP requests.
//!
//! Port of `callFreebuffSession` and `requestFreebuffSession` from
//! `cli/src/utils/freebuff-session-api.ts`.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;

use crate::device_signing::{
    is_freebuff_device_key_unknown_error, FreebuffDeviceAccount, FreebuffDeviceRequest,
    FreebuffDeviceSigner,
};
use crate::freebuff_catalog_store::freebuff_catalog_handle_for;
use crate::freebuff_session_api::{
    freebuff_session_endpoint, is_freebuff_session_network_error, parse_retry_after_ms,
    FreebuffSessionMethod, FreebuffSessionRequestError, SESSION_FETCH_TIMEOUT_MS,
};
use crate::model_catalog::FreebuffModelCatalog;
use crate::terminal_safe_text::{sanitize_terminal_strings, sanitize_terminal_text};

pub const FREEBUFF_CATALOG_PROTOCOL_HEADER: &str = "x-freebuff-catalog-protocol";
pub const FREEBUFF_CATALOG_PROTOCOL_VERSION: &str = "1";
pub const FREEBUFF_CATALOG_FETCH_HEADER: &str = "x-freebuff-catalog-fetch";
pub const FREEBUFF_CATALOG_STALE_ERROR: &str = "freebuff_catalog_stale";
pub const FREEBUFF_CLIENT_VERSION_HEADER: &str = "x-freebuff-client-version";
pub const FREEBUFF_CLIENT_ENV_HEADER: &str = "x-freebuff-env";
pub const FREEBUFF_DESKTOP_ATTEMPT_HEADER: &str = "x-freebuff-desktop-attempt-id";
pub const FREEBUFF_PURCHASE_CONTINUITY_HEADER: &str = "x-freebuff-purchase-continuity";
pub const FREEBUFF_SESSION_RENEWAL_HEADER: &str = "x-freebuff-session-renewal-id";
pub const FREEBUFF_INSTANCE_HEADER: &str = "x-freebuff-instance-id";
pub const FREEBUFF_MODEL_HEADER: &str = "x-freebuff-model";
pub const FREEBUFF_WALLET_SPEND_LIMIT_HEADER: &str = "x-freebuff-wallet-spend-limit";
pub const FREEBUFF_INCLUDE_UNUSED_RATE_LIMITS_HEADER: &str =
    "x-freebuff-include-unused-rate-limits";
pub const FREEBUFF_COMPACT_SESSION_HEADER: &str = "x-freebuff-compact-session";
pub const FREEBUFF_MULTI_SESSION_HEADER: &str = "x-freebuff-multi-session";
pub const FREEBUFF_HEARTBEAT_HEADER: &str = "x-freebuff-heartbeat";
pub const FREEBUFF_TAKEOVER_INSTANCE_HEADER: &str = "x-freebuff-takeover-instance-id";
pub const FREEBUCKS_TIMEZONE_HEADER: &str = "x-fb-timezone";

#[derive(Debug, Clone, Default)]
pub struct FreebuffSessionCallOptions {
    pub instance_id: Option<String>,
    pub multi_session: Option<bool>,
    pub takeover_instance_id: Option<String>,
    pub model: Option<String>,
    pub compact: bool,
    pub renewal_id: Option<String>,
    pub client_version: Option<String>,
    pub client_env: Option<String>,
    pub timezone_zone: Option<String>,
    pub timezone_platform: Option<String>,
    pub timezone_env: BTreeMap<String, String>,
    pub account_id: Option<String>,
}

#[derive(Debug, Clone)]
pub enum FreebuffSessionCallError {
    Request(FreebuffSessionRequestError),
    Transport(String),
}

impl FreebuffSessionCallError {
    pub fn message(&self) -> &str {
        match self {
            Self::Request(error) => &error.message,
            Self::Transport(message) => message,
        }
    }
}

impl From<FreebuffSessionRequestError> for FreebuffSessionCallError {
    fn from(error: FreebuffSessionRequestError) -> Self {
        Self::Request(error)
    }
}

pub type SessionRefreshAfterStale =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<FreebuffModelCatalog>> + Send>> + Send + Sync>;

fn url_origin(url: &str) -> String {
    let without_slash = url.trim_end_matches('/');
    let Some(scheme_end) = without_slash.find("://") else {
        return without_slash.to_string();
    };
    let prefix = &without_slash[..scheme_end + 3];
    let rest = &without_slash[scheme_end + 3..];
    let host = rest.split('/').next().unwrap_or(rest);
    format!("{prefix}{host}")
}

fn freebuff_cli_attempt_id(instance_id: Option<&str>) -> Option<String> {
    instance_id
        .and_then(|id| id.strip_prefix(crate::freebuff_session_identity::FREEBUFF_CLI_CLAIM_PREFIX))
        .map(str::to_string)
}

fn is_stale_response_status(status: &str, method: FreebuffSessionMethod) -> bool {
    if method != FreebuffSessionMethod::Post {
        return false;
    }
    matches!(
        status,
        "model_locked"
            | "model_unavailable"
            | "premium_slot_taken"
            | "purchase_claim_released"
            | "purchase_in_use"
            | "purchase_capacity"
    )
}

fn is_rate_limited_status(status: &str) -> bool {
    matches!(status, "rate_limited" | "spend_limited" | "ip_capped")
}

fn truncate_chars(value: &str, max: usize) -> &str {
    match value.char_indices().nth(max) {
        Some((index, _)) => &value[..index],
        None => value,
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn call_freebuff_session(
    client: &reqwest::Client,
    base_url: &str,
    method: FreebuffSessionMethod,
    token: &str,
    opts: &FreebuffSessionCallOptions,
    catalog: Option<&FreebuffModelCatalog>,
    signer: Option<&Arc<FreebuffDeviceSigner>>,
    refresh_after_stale: Option<&SessionRefreshAfterStale>,
    now_ms: i64,
) -> Result<Value, FreebuffSessionCallError> {
    match request_freebuff_session(
        client,
        base_url,
        method,
        token,
        opts,
        catalog,
        signer,
        now_ms,
    )
    .await
    {
        Ok(value) => Ok(value),
        Err(FreebuffSessionCallError::Request(error)) => {
            let stale = error.error_code.as_deref() == Some(FREEBUFF_CATALOG_STALE_ERROR);
            let Some(refresh) = refresh_after_stale else {
                return Err(FreebuffSessionCallError::Request(error));
            };
            if catalog.is_none() || !stale {
                return Err(FreebuffSessionCallError::Request(error));
            }
            let Some(next_catalog) = refresh().await else {
                return Err(FreebuffSessionCallError::Request(error));
            };
            request_freebuff_session(
                client,
                base_url,
                method,
                token,
                opts,
                Some(&next_catalog),
                signer,
                now_ms,
            )
            .await
        }
        Err(error) => Err(error),
    }
}

#[allow(clippy::too_many_arguments)]
async fn request_freebuff_session(
    client: &reqwest::Client,
    base_url: &str,
    method: FreebuffSessionMethod,
    token: &str,
    opts: &FreebuffSessionCallOptions,
    catalog: Option<&FreebuffModelCatalog>,
    signer: Option<&Arc<FreebuffDeviceSigner>>,
    now_ms: i64,
) -> Result<Value, FreebuffSessionCallError> {
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    headers.insert("Authorization".to_string(), format!("Bearer {token}"));
    if let Some(env) = &opts.client_env {
        headers.insert(FREEBUFF_CLIENT_ENV_HEADER.to_string(), env.clone());
    }
    let timezone_runtime = crate::freebucks_timezone::FreebucksTimeZoneRuntime {
        zone: opts.timezone_zone.clone(),
        platform: opts.timezone_platform.clone(),
        env: opts.timezone_env.clone(),
    };
    headers.extend(crate::freebucks_timezone::freebucks_time_zone_headers(
        &timezone_runtime,
    ));
    if let Some(version) = &opts.client_version {
        headers.insert(FREEBUFF_CLIENT_VERSION_HEADER.to_string(), version.clone());
    }
    let attempt_id = freebuff_cli_attempt_id(opts.instance_id.as_deref());
    let multi_session = opts.multi_session.unwrap_or(attempt_id.is_some());
    if multi_session {
        headers.insert(FREEBUFF_MULTI_SESSION_HEADER.to_string(), "1".to_string());
        headers.insert(FREEBUFF_PURCHASE_CONTINUITY_HEADER.to_string(), "1".to_string());
        if let Some(attempt_id) = &attempt_id
            && method != FreebuffSessionMethod::Get
        {
            headers.insert(FREEBUFF_DESKTOP_ATTEMPT_HEADER.to_string(), attempt_id.clone());
        }
        if method == FreebuffSessionMethod::Get
            && let Some(instance_id) = &opts.instance_id
        {
            headers.insert(FREEBUFF_HEARTBEAT_HEADER.to_string(), "1".to_string());
            if !opts.compact {
                headers.insert(
                    FREEBUFF_INCLUDE_UNUSED_RATE_LIMITS_HEADER.to_string(),
                    "1".to_string(),
                );
            }
            let _ = instance_id;
        }
    }
    if let Some(catalog) = catalog {
        headers.insert(
            FREEBUFF_CATALOG_PROTOCOL_HEADER.to_string(),
            FREEBUFF_CATALOG_PROTOCOL_VERSION.to_string(),
        );
        if let Some(fetch_id) = &catalog.fetch_id {
            headers.insert(FREEBUFF_CATALOG_FETCH_HEADER.to_string(), fetch_id.clone());
        }
    }
    if (multi_session || method != FreebuffSessionMethod::Post)
        && let Some(instance_id) = &opts.instance_id
    {
        headers.insert(FREEBUFF_INSTANCE_HEADER.to_string(), instance_id.clone());
    }
    if method == FreebuffSessionMethod::Get && opts.compact {
        headers.insert(FREEBUFF_COMPACT_SESSION_HEADER.to_string(), "1".to_string());
    }
    if method == FreebuffSessionMethod::Post {
        if let Some(takeover) = &opts.takeover_instance_id {
            headers.insert(FREEBUFF_TAKEOVER_INSTANCE_HEADER.to_string(), takeover.clone());
        }
        if let Some(renewal_id) = &opts.renewal_id
            && multi_session
        {
            headers.insert(FREEBUFF_SESSION_RENEWAL_HEADER.to_string(), renewal_id.clone());
        }
        if let Some(model) = &opts.model {
            let value = match catalog {
                Some(catalog) => {
                    freebuff_catalog_handle_for(Some(catalog), model, now_ms as f64)
                        .unwrap_or_else(|| model.clone())
                }
                None => model.clone(),
            };
            headers.insert(FREEBUFF_MODEL_HEADER.to_string(), value);
        }
        headers.insert(
            FREEBUFF_WALLET_SPEND_LIMIT_HEADER.to_string(),
            "session".to_string(),
        );
    }

    let mut endpoint = freebuff_session_endpoint(base_url, method);
    if method == FreebuffSessionMethod::Delete && attempt_id.is_some() {
        endpoint.push_str("/attempt");
    }
    if catalog.is_some()
        && let Some(signer) = signer
    {
        let account = FreebuffDeviceAccount {
            token: token.to_string(),
            account_id: opts.account_id.clone(),
            api_host: url_origin(base_url),
        };
        let request = FreebuffDeviceRequest {
            method: method.as_str().to_string(),
            url: endpoint.clone(),
            body: None,
            fetch_id: catalog.and_then(|catalog| catalog.fetch_id.clone()),
        };
        let device_headers = signer.headers(account, request, true).await;
        headers.extend(device_headers);
    }

    let request_method = match method {
        FreebuffSessionMethod::Post => reqwest::Method::POST,
        FreebuffSessionMethod::Get => reqwest::Method::GET,
        FreebuffSessionMethod::Delete => reqwest::Method::DELETE,
    };
    let mut request = client.request(request_method, &endpoint);
    for (name, value) in &headers {
        request = request.header(name, value);
    }
    let response = request
        .timeout(std::time::Duration::from_millis(SESSION_FETCH_TIMEOUT_MS))
        .send()
        .await
        .map_err(|error| {
            let message = error.to_string();
            let _ = is_freebuff_session_network_error(error_type_name(&error), &message, None);
            FreebuffSessionCallError::Transport(message)
        })?;

    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| parse_retry_after_ms(Some(value), now_ms));
    let text = response.text().await.unwrap_or_default();
    let body = serde_json::from_str::<Value>(&text).ok();

    if method == FreebuffSessionMethod::Post && (status == 404 || status == 405) {
        return Err(FreebuffSessionRequestError {
            message: crate::freebuff_session_api::FREEBUFF_SESSION_UNSUPPORTED_MESSAGE.to_string(),
            status_code: status,
            retry_after_ms: None,
            error_code: Some("session_admission_unsupported".to_string()),
        }
        .into());
    }
    if status == 404 {
        return Ok(serde_json::json!({ "status": "none" }));
    }
    let body_status = body
        .as_ref()
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str);
    if status == 403
        && let Some(body) = body.clone()
        && matches!(body_status, Some("country_blocked" | "banned"))
    {
        return Ok(sanitize_terminal_strings(body));
    }
    if status == 409
        && method == FreebuffSessionMethod::Post
        && let Some(body) = body.clone()
        && body_status.is_some_and(|status| is_stale_response_status(status, method))
    {
        return Ok(sanitize_terminal_strings(body));
    }
    if status == 429
        && method == FreebuffSessionMethod::Post
        && let Some(body) = body.clone()
        && body_status.is_some_and(is_rate_limited_status)
    {
        return Ok(sanitize_terminal_strings(body));
    }
    if !(200..300).contains(&status) {
        let error_code = body
            .as_ref()
            .and_then(|value| value.get("error"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if catalog.is_some()
            && let Some(signer) = signer
            && is_freebuff_device_key_unknown_error(error_code.as_deref())
        {
            let account = FreebuffDeviceAccount {
                token: token.to_string(),
                account_id: opts.account_id.clone(),
                api_host: url_origin(base_url),
            };
            signer.forget_registration(&account).await;
        }
        return Err(FreebuffSessionRequestError {
            message: format!(
                "freebuff session {} failed: {status} {}",
                method.as_str(),
                sanitize_terminal_text(truncate_chars(&text, 200))
            ),
            status_code: status,
            retry_after_ms: retry_after,
            error_code,
        }
        .into());
    }
    match body {
        Some(body) => Ok(sanitize_terminal_strings(body)),
        None => Err(FreebuffSessionRequestError {
            message: format!(
                "freebuff session {} returned invalid JSON: {}",
                method.as_str(),
                sanitize_terminal_text(truncate_chars(&text, 200))
            ),
            status_code: status,
            retry_after_ms: retry_after,
            error_code: None,
        }
        .into()),
    }
}

fn error_type_name(_error: &reqwest::Error) -> &'static str {
    "Error"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_and_status_helpers() {
        assert_eq!(
            url_origin("https://codebuff.com/api/v1/freebuff/session"),
            "https://codebuff.com"
        );
        assert!(is_stale_response_status(
            "model_locked",
            FreebuffSessionMethod::Post
        ));
        assert!(!is_stale_response_status(
            "model_locked",
            FreebuffSessionMethod::Get
        ));
        assert!(is_rate_limited_status("spend_limited"));
        assert_eq!(truncate_chars("abcdef", 3), "abc");
        assert_eq!(truncate_chars("ab", 3), "ab");
    }
}
