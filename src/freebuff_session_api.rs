//! Freebuff session request helpers.
//!
//! Port of the pure helpers in `cli/src/utils/freebuff-session-api.ts`.

pub const SESSION_FETCH_TIMEOUT_MS: u64 = 20_000;
pub const FREEBUFF_SESSION_ADMISSION_PATH: &str = "/api/v1/freebuff/session/admission";
pub const FREEBUFF_SESSION_REUSE_PATH: &str = "/api/v1/freebuff/session/reuse";
pub const FREEBUFF_SESSION_UNSUPPORTED_MESSAGE: &str =
    "This server cannot safely start or resume your session yet. Reload or update Freebuff and try again shortly. No purchase was made.";
pub const FREEBUFF_SESSION_PATH: &str = "/api/v1/freebuff/session";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreebuffSessionMethod {
    Post,
    Get,
    Delete,
}

impl FreebuffSessionMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Post => "POST",
            Self::Get => "GET",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffSessionRequestError {
    pub message: String,
    pub status_code: u16,
    pub retry_after_ms: Option<u64>,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreebuffSessionFailureDisposition {
    Retry,
    Stop,
    Unknown,
}

/// Whether an error is a timeout, checked from the error name or message.
pub fn is_freebuff_session_timeout_error(name: &str, message: &str) -> bool {
    name == "TimeoutError" || {
        let lower = message.to_lowercase();
        lower.contains("timeout") || lower.contains("timed out")
    }
}

pub fn classify_freebuff_session_request_failure(
    method: FreebuffSessionMethod,
    error: Option<&FreebuffSessionRequestError>,
) -> FreebuffSessionFailureDisposition {
    if method == FreebuffSessionMethod::Post {
        let Some(error) = error else {
            return FreebuffSessionFailureDisposition::Unknown;
        };
        if [408, 429, 503].contains(&error.status_code) {
            return FreebuffSessionFailureDisposition::Retry;
        }
        return if (400..500).contains(&error.status_code) {
            FreebuffSessionFailureDisposition::Stop
        } else {
            FreebuffSessionFailureDisposition::Unknown
        };
    }
    let Some(error) = error else {
        return FreebuffSessionFailureDisposition::Retry;
    };
    if error.status_code == 408 || error.status_code == 429 || error.status_code >= 500 {
        FreebuffSessionFailureDisposition::Retry
    } else {
        FreebuffSessionFailureDisposition::Stop
    }
}

/// Parse a `Retry-After` header value (seconds or HTTP date).
pub fn parse_retry_after_ms(value: Option<&str>, now_ms: i64) -> Option<u64> {
    let value = value.filter(|value| !value.is_empty())?;
    if let Ok(seconds) = value.parse::<f64>()
        && seconds.is_finite()
        && seconds >= 0.0
    {
        let milliseconds = seconds * 1000.0;
        if milliseconds.is_finite() {
            return Some(milliseconds.ceil() as u64);
        }
        return None;
    }
    let parsed =
        time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc2822)
            .or_else(|_| {
                time::OffsetDateTime::parse(
                    value,
                    &time::format_description::well_known::Rfc3339,
                )
            })
            .ok()?;
    let date_ms = parsed.unix_timestamp() * 1000 + i64::from(parsed.millisecond());
    Some((date_ms - now_ms).max(0) as u64)
}

pub fn freebuff_api_base_url(env_url: Option<&str>) -> String {
    let url = env_url.filter(|url| !url.is_empty()).unwrap_or("https://codebuff.com");
    url.trim_end_matches('/').to_string()
}

pub fn freebuff_session_endpoint(base_url: &str, method: FreebuffSessionMethod) -> String {
    let base = base_url.trim_end_matches('/');
    if method == FreebuffSessionMethod::Post {
        format!("{base}{FREEBUFF_SESSION_ADMISSION_PATH}")
    } else {
        format!("{base}{FREEBUFF_SESSION_PATH}")
    }
}

pub fn freebuff_session_host(base_url: &str) -> String {
    let trimmed = base_url.trim_end_matches('/');
    if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    {
        let host = rest.split('/').next().unwrap_or(rest);
        if !host.is_empty() {
            return host.to_string();
        }
    }
    trimmed.to_string()
}

pub fn is_freebuff_session_network_error(name: &str, message: &str, cause: Option<&str>) -> bool {
    if is_freebuff_session_timeout_error(name, message) {
        return true;
    }
    let combined = format!("{message} {}", cause.unwrap_or("")).to_lowercase();
    [
        "fetch failed",
        "econnrefused",
        "econnreset",
        "enotfound",
        "ehostunreach",
        "enetunreach",
        "eai_again",
        "network",
    ]
    .iter()
    .any(|needle| combined.contains(needle))
}

pub fn freebuff_session_unreachable_message(host: &str) -> String {
    format!(
        "Couldn't get a response from {host}. If your browser can open freebuff.com, this network isn't routing to that host: try mobile data or another ISP, or use freebuff.com/web meanwhile."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_classification() {
        let error = FreebuffSessionRequestError {
            message: "x".into(),
            status_code: 429,
            retry_after_ms: None,
            error_code: None,
        };
        assert_eq!(
            classify_freebuff_session_request_failure(
                FreebuffSessionMethod::Post,
                Some(&error)
            ),
            FreebuffSessionFailureDisposition::Retry
        );
        let stop = FreebuffSessionRequestError {
            status_code: 409,
            ..error.clone()
        };
        assert_eq!(
            classify_freebuff_session_request_failure(
                FreebuffSessionMethod::Post,
                Some(&stop)
            ),
            FreebuffSessionFailureDisposition::Stop
        );
        assert_eq!(
            classify_freebuff_session_request_failure(FreebuffSessionMethod::Post, None),
            FreebuffSessionFailureDisposition::Unknown
        );
        assert_eq!(
            classify_freebuff_session_request_failure(FreebuffSessionMethod::Get, None),
            FreebuffSessionFailureDisposition::Retry
        );
    }

    #[test]
    fn retry_after_and_urls() {
        assert_eq!(parse_retry_after_ms(Some("2"), 0), Some(2000));
        assert_eq!(parse_retry_after_ms(Some("0.5"), 0), Some(500));
        assert_eq!(parse_retry_after_ms(Some("-1"), 0), None);
        assert_eq!(parse_retry_after_ms(None, 0), None);
        assert_eq!(
            freebuff_api_base_url(Some("https://example.test/")),
            "https://example.test"
        );
        assert_eq!(
            freebuff_session_host("https://codebuff.com"),
            "codebuff.com"
        );
        assert_eq!(
            freebuff_session_endpoint("https://codebuff.com", FreebuffSessionMethod::Post),
            "https://codebuff.com/api/v1/freebuff/session/admission"
        );
        assert!(is_freebuff_session_network_error("Error", "fetch failed", None));
        assert!(!is_freebuff_session_network_error("Error", "bad status", None));
    }
}
