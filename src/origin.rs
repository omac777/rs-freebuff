//! Pure release-origin, version, and checksum checks ported from `launcher.js`.

use regex::Regex;
use std::sync::LazyLock;

use crate::web_url::{host_with_port, hostname, is_bare_origin, parse_absolute};

pub const DEFAULT_DOWNLOAD_ORIGIN: &str = "https://codebuff.com";

/// Registrable domains that serve release downloads. An https override must
/// name one of these or a subdomain of one.
pub const RELEASE_ORIGIN_DOMAINS: [&str; 2] = ["codebuff.com", "freebuff.com"];

static STRICT_RELEASE_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})(?:-(?:0|[1-9]\d{0,8}|\d*[A-Za-z-][0-9A-Za-z-]*)(?:\.(?:0|[1-9]\d{0,8}|\d*[A-Za-z-][0-9A-Za-z-]*))*)?$",
    )
    .expect("release version pattern is valid")
});

pub fn is_release_origin_host(hostname: &str) -> bool {
    let host = hostname.to_ascii_lowercase();
    RELEASE_ORIGIN_DOMAINS
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
}

fn is_local_hostname(hostname: &str) -> bool {
    matches!(
        hostname.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]"
    )
}

/// Decide where release archives are downloaded from.
///
/// `NEXT_PUBLIC_CODEBUFF_APP_URL` can be set by anyone with access to the
/// environment, so the override is accepted only for an https origin on
/// codebuff.com / freebuff.com, or for a bare origin on a loopback host.
/// Returns the chosen origin and an optional warning message.
pub fn resolve_download_origin(configured_origin: Option<&str>) -> (String, Option<String>) {
    let default_origin = || (DEFAULT_DOWNLOAD_ORIGIN.to_string(), None);

    let Some(raw) = configured_origin else {
        return default_origin();
    };
    if raw.trim().is_empty() {
        return default_origin();
    }

    let trimmed = raw.trim().trim_end_matches('/');
    let Ok(parsed) = parse_absolute(trimmed) else {
        return (
            DEFAULT_DOWNLOAD_ORIGIN.to_string(),
            Some(format!(
                "Ignoring NEXT_PUBLIC_CODEBUFF_APP_URL={raw}: not a valid URL. Downloading from {DEFAULT_DOWNLOAD_ORIGIN}."
            )),
        );
    };

    let scheme = parsed.scheme();
    let host = hostname(&parsed);
    let is_http = scheme == "http" || scheme == "https";
    let is_local = is_local_hostname(&host);
    // Only an origin: credentials or a query would ride along on every request.
    let is_bare = is_bare_origin(&parsed);

    if is_http && is_local && is_bare {
        return (trimmed.to_string(), None);
    }
    if scheme == "https" && is_release_origin_host(&host) && is_bare {
        return (trimmed.to_string(), None);
    }

    let host = host_with_port(&parsed);
    let warning = if scheme == "https" {
        format!(
            "Ignoring NEXT_PUBLIC_CODEBUFF_APP_URL={scheme}://{host}: release downloads come only from codebuff.com or freebuff.com (or localhost). Downloading from {DEFAULT_DOWNLOAD_ORIGIN}."
        )
    } else {
        format!(
            "Ignoring NEXT_PUBLIC_CODEBUFF_APP_URL={scheme}://{host}: release downloads must use https (http is allowed only for localhost). Downloading from {DEFAULT_DOWNLOAD_ORIGIN}."
        )
    };
    (DEFAULT_DOWNLOAD_ORIGIN.to_string(), Some(warning))
}

/// A release version the launcher will put into a download URL or a file
/// name: strict `MAJOR.MINOR.PATCH` with an optional dot-separated
/// alphanumeric prerelease, and nothing else.
pub fn is_strict_release_version(version: &str) -> bool {
    version.len() <= 64
        && version.is_ascii()
        && STRICT_RELEASE_VERSION.is_match(version)
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_origin_is_used_without_override() {
        assert_eq!(
            resolve_download_origin(None),
            ("https://codebuff.com".to_string(), None)
        );
        assert_eq!(
            resolve_download_origin(Some("   ")),
            ("https://codebuff.com".to_string(), None)
        );
    }

    #[test]
    fn https_release_host_override_is_accepted() {
        assert_eq!(
            resolve_download_origin(Some("https://freebuff.com/")),
            ("https://freebuff.com".to_string(), None)
        );
        assert_eq!(
            resolve_download_origin(Some("https://cdn.codebuff.com")),
            ("https://cdn.codebuff.com".to_string(), None)
        );
    }

    #[test]
    fn localhost_http_override_is_accepted() {
        assert_eq!(
            resolve_download_origin(Some("http://localhost:3000/")),
            ("http://localhost:3000".to_string(), None)
        );
        assert_eq!(
            resolve_download_origin(Some("http://[::1]:3000")),
            ("http://[::1]:3000".to_string(), None)
        );
    }

    #[test]
    fn foreign_host_override_is_ignored_with_warning() {
        let (origin, warning) = resolve_download_origin(Some("https://evil.example"));
        assert_eq!(origin, "https://codebuff.com");
        let warning = warning.expect("warning");
        assert!(warning.contains("release downloads come only from codebuff.com or freebuff.com"));
    }

    #[test]
    fn http_release_host_override_is_ignored_with_warning() {
        let (origin, warning) = resolve_download_origin(Some("http://freebuff.com"));
        assert_eq!(origin, "https://codebuff.com");
        let warning = warning.expect("warning");
        assert!(warning.contains("release downloads must use https"));
    }

    #[test]
    fn origin_with_credentials_or_query_is_ignored() {
        let (origin, warning) = resolve_download_origin(Some("https://user@freebuff.com"));
        assert_eq!(origin, "https://codebuff.com");
        assert!(warning.is_some());

        let (origin, warning) = resolve_download_origin(Some("https://freebuff.com?x=1"));
        assert_eq!(origin, "https://codebuff.com");
        assert!(warning.is_some());
    }

    #[test]
    fn invalid_override_is_ignored_with_warning() {
        let (origin, warning) = resolve_download_origin(Some("not a url"));
        assert_eq!(origin, "https://codebuff.com");
        let warning = warning.expect("warning");
        assert!(warning.contains("not a valid URL"));
    }

    #[test]
    fn strict_release_version_accepts_valid_versions() {
        for version in ["0.2.39", "1.0.0", "1.2.3-alpha.1", "1.2.3-0", "1.2.3-rc1.x-y"] {
            assert!(is_strict_release_version(version), "{version}");
        }
    }

    #[test]
    fn strict_release_version_rejects_unsafe_versions() {
        for version in [
            "",
            "v1.2.3",
            "1.2",
            "1.2.3.4",
            "01.2.3",
            "1.02.3",
            "1.2.3+meta",
            "1.2.3-",
            "1.2.3-01",
            "../1.2.3",
            "1.2.3/evil",
            "1.2.3 ",
        ] {
            assert!(!is_strict_release_version(version), "{version}");
        }
        assert!(!is_strict_release_version(&"1".repeat(65)));
    }

    #[test]
    fn sha256_hex_requires_64_hex_digits() {
        assert!(is_sha256_hex(&"a".repeat(64)));
        assert!(is_sha256_hex(&"A1".repeat(32)));
        assert!(!is_sha256_hex(&"a".repeat(63)));
        assert!(!is_sha256_hex(&"g".repeat(64)));
    }
}
