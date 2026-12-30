//! Redirect policy ported from `http.js`.
//!
//! A release download on codebuff.com answers with a 302 to a GitHub release
//! asset, which GitHub serves from *.githubusercontent.com. Every other
//! redirect target is refused.

use crate::web_url::{hostname, parse_absolute, resolve};

const REDIRECT_ALLOWED_HOSTS: [&str; 5] = [
    "codebuff.com",
    "www.codebuff.com",
    "freebuff.com",
    "www.freebuff.com",
    "github.com",
];

const REDIRECT_ALLOWED_HOST_SUFFIXES: [&str; 1] = [".githubusercontent.com"];

pub fn is_redirect_host_allowed(hostname: &str, original_hostname: &str) -> bool {
    let host = hostname.to_ascii_lowercase();
    if host == original_hostname.to_ascii_lowercase() {
        return true;
    }
    if REDIRECT_ALLOWED_HOSTS.contains(&host.as_str()) {
        return true;
    }
    REDIRECT_ALLOWED_HOST_SUFFIXES
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

/// Decide whether a redirect may be followed.
///
/// Returns the resolved absolute URL on success, or the refusal reason.
pub fn evaluate_redirect(
    current_url: &str,
    location: &str,
    original_url: Option<&str>,
) -> Result<String, String> {
    let current = parse_absolute(current_url)
        .map_err(|_| format!("Redirect to an invalid URL: {current_url}"))?;

    let target = resolve(&current, location)
        .map_err(|_| format!("Redirect to an invalid URL: {location}"))?;

    let scheme = target.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!("Redirect to unsupported protocol: {scheme}:"));
    }

    let target_host = hostname(&target);
    if current.scheme() == "https" && scheme == "http" {
        return Err(format!(
            "Refusing redirect from https to insecure http host {target_host}"
        ));
    }

    let original_host = match original_url {
        Some(url) => {
            let parsed = parse_absolute(url)
                .map_err(|_| format!("Redirect to an invalid URL: {url}"))?;
            hostname(&parsed)
        }
        None => hostname(&current),
    };

    if !is_redirect_host_allowed(&target_host, &original_host) {
        return Err(format!(
            "Refusing redirect to unexpected host {target_host}"
        ));
    }

    Ok(target.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_to_github_release_asset_is_allowed() {
        let result = evaluate_redirect(
            "https://codebuff.com/api/releases/download/0.2.39/freebuff-linux-x64.tar.gz",
            "https://github.com/CodebuffAI/codebuff-community/releases/download/x/freebuff-linux-x64.tar.gz",
            None,
        );
        assert_eq!(
            result.as_deref(),
            Ok("https://github.com/CodebuffAI/codebuff-community/releases/download/x/freebuff-linux-x64.tar.gz")
        );
    }

    #[test]
    fn relative_redirect_is_resolved() {
        let result = evaluate_redirect(
            "https://codebuff.com/api/releases/download/v/file",
            "/api/other/file",
            None,
        );
        assert_eq!(result.as_deref(), Ok("https://codebuff.com/api/other/file"));
    }

    #[test]
    fn githubusercontent_host_is_allowed() {
        assert!(is_redirect_host_allowed(
            "release-assets.githubusercontent.com",
            "codebuff.com"
        ));
    }

    #[test]
    fn original_host_is_always_allowed() {
        assert!(is_redirect_host_allowed("localhost", "LOCALHOST"));
    }

    #[test]
    fn unknown_host_is_refused() {
        let result = evaluate_redirect(
            "https://codebuff.com/a",
            "https://evil.example/b",
            None,
        );
        assert_eq!(
            result,
            Err("Refusing redirect to unexpected host evil.example".to_string())
        );
    }

    #[test]
    fn https_to_http_is_refused() {
        let result = evaluate_redirect(
            "https://codebuff.com/a",
            "http://codebuff.com/b",
            None,
        );
        assert_eq!(
            result,
            Err("Refusing redirect from https to insecure http host codebuff.com".to_string())
        );
    }

    #[test]
    fn unsupported_protocol_is_refused() {
        let result = evaluate_redirect("https://codebuff.com/a", "ftp://codebuff.com/b", None);
        assert_eq!(
            result,
            Err("Redirect to unsupported protocol: ftp:".to_string())
        );
    }

    #[test]
    fn invalid_redirect_url_is_refused() {
        let result = evaluate_redirect("https://codebuff.com/a", "https://bad host/b", None);
        assert_eq!(
            result,
            Err("Redirect to an invalid URL: https://bad host/b".to_string())
        );
    }
}
