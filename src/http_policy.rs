//! Pure HTTP helper policy ported from `http.js`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentRange {
    pub start: Option<u64>,
    pub end: Option<u64>,
    pub total: u64,
}

/// Parse a `Content-Range` header value.
pub fn parse_content_range(value: &str) -> Option<ContentRange> {
    let lowered = value.to_ascii_lowercase();
    let rest = lowered.strip_prefix("bytes ")?;

    if let Some(total) = rest.strip_prefix("*/") {
        return Some(ContentRange {
            start: None,
            end: None,
            total: parse_digits(total)?,
        });
    }

    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = parse_digits(start)?;
    let end = parse_digits(end)?;
    let total = parse_digits(total)?;

    if start > end || end >= total {
        return None;
    }

    Some(ContentRange {
        start: Some(start),
        end: Some(end),
        total,
    })
}

fn parse_digits(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

pub fn is_retryable_status(status_code: u16) -> bool {
    matches!(status_code, 408 | 425 | 429) || status_code >= 500
}

/// Pick the proxy URL for a target scheme from environment values.
pub fn proxy_url_from_env(
    get: impl Fn(&str) -> Option<String>,
    scheme: &str,
) -> Option<String> {
    let keys: &[&str] = if scheme == "http" || scheme == "http:" {
        &["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"]
    } else {
        &["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
    };

    keys.iter()
        .find_map(|key| get(key).filter(|value| !value.is_empty()))
}

/// Decide whether a host is exempt from the proxy, using `NO_PROXY`.
pub fn should_bypass_proxy(no_proxy: Option<&str>, hostname: &str) -> bool {
    let Some(no_proxy) = no_proxy else {
        return false;
    };
    if no_proxy.is_empty() {
        return false;
    }

    let host = hostname.to_ascii_lowercase();
    no_proxy.split(',').any(|entry| {
        let lowered = entry.trim().to_ascii_lowercase();
        let domain = strip_port(&lowered);
        if domain == "*" {
            return true;
        }
        if let Some(suffix) = domain.strip_prefix('.') {
            host.ends_with(domain) || host == suffix
        } else {
            host == domain || host.ends_with(&format!(".{domain}"))
        }
    })
}

fn strip_port(domain: &str) -> &str {
    match domain.rsplit_once(':') {
        Some((head, port))
            if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            head
        }
        _ => domain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_content_range_is_parsed() {
        assert_eq!(
            parse_content_range("bytes 10-19/100"),
            Some(ContentRange {
                start: Some(10),
                end: Some(19),
                total: 100,
            })
        );
    }

    #[test]
    fn unsatisfied_content_range_is_parsed() {
        assert_eq!(
            parse_content_range("bytes */100"),
            Some(ContentRange {
                start: None,
                end: None,
                total: 100,
            })
        );
    }

    #[test]
    fn invalid_content_range_is_rejected() {
        assert_eq!(parse_content_range("bytes 20-10/100"), None);
        assert_eq!(parse_content_range("bytes 0-100/100"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
        assert_eq!(parse_content_range("bytes 1-2"), None);
    }

    #[test]
    fn retryable_statuses_match_transient_errors() {
        for status in [408, 425, 429, 500, 503] {
            assert!(is_retryable_status(status), "{status}");
        }
        for status in [200, 400, 404, 416, 501] {
            assert!(!is_retryable_status(status), "{status}");
        }
    }

    #[test]
    fn proxy_prefers_protocol_specific_variable() {
        let env = |key: &str| match key {
            "HTTP_PROXY" => Some("http://http-proxy".to_string()),
            "HTTPS_PROXY" => Some("http://https-proxy".to_string()),
            _ => None,
        };
        assert_eq!(
            proxy_url_from_env(env, "http").as_deref(),
            Some("http://http-proxy")
        );
        assert_eq!(
            proxy_url_from_env(env, "https").as_deref(),
            Some("http://https-proxy")
        );
    }

    #[test]
    fn proxy_skips_empty_values() {
        let env = |key: &str| match key {
            "HTTPS_PROXY" => Some(String::new()),
            "https_proxy" => Some("http://proxy".to_string()),
            _ => None,
        };
        assert_eq!(
            proxy_url_from_env(env, "https").as_deref(),
            Some("http://proxy")
        );
    }

    #[test]
    fn no_proxy_wildcard_bypasses_everything() {
        assert!(should_bypass_proxy(Some("*"), "example.com"));
    }

    #[test]
    fn no_proxy_matches_domain_and_subdomains() {
        assert!(should_bypass_proxy(Some("example.com"), "example.com"));
        assert!(should_bypass_proxy(Some("example.com:8080"), "api.example.com"));
        assert!(should_bypass_proxy(Some(".example.com"), "api.example.com"));
        assert!(should_bypass_proxy(Some(".example.com"), "example.com"));
        assert!(!should_bypass_proxy(Some("example.com"), "notexample.com"));
    }

    #[test]
    fn empty_no_proxy_does_not_bypass() {
        assert!(!should_bypass_proxy(None, "codebuff.com"));
        assert!(!should_bypass_proxy(Some(""), "codebuff.com"));
    }
}
