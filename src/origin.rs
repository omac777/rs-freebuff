//! Pure release-origin, version, and checksum checks ported from `launcher.js`.

use crate::url::Url;

pub const DEFAULT_DOWNLOAD_ORIGIN: &str = "https://codebuff.com";

/// Registrable domains that serve release downloads. An https override must
/// name one of these or a subdomain of one.
pub const RELEASE_ORIGIN_DOMAINS: [&str; 2] = ["codebuff.com", "freebuff.com"];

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
    let Ok(parsed) = Url::parse_absolute(trimmed) else {
        return (
            DEFAULT_DOWNLOAD_ORIGIN.to_string(),
            Some(format!(
                "Ignoring NEXT_PUBLIC_CODEBUFF_APP_URL={raw}: not a valid URL. Downloading from {DEFAULT_DOWNLOAD_ORIGIN}."
            )),
        );
    };

    let is_http = parsed.scheme == "http" || parsed.scheme == "https";
    let is_local = is_local_hostname(&parsed.host);
    // Only an origin: credentials or a query would ride along on every request.
    let is_bare_origin = parsed.is_bare_origin();

    if is_http && is_local && is_bare_origin {
        return (trimmed.to_string(), None);
    }
    if parsed.scheme == "https" && is_release_origin_host(&parsed.host) && is_bare_origin {
        return (trimmed.to_string(), None);
    }

    let host = parsed.host_with_port();
    let warning = if parsed.scheme == "https" {
        format!(
            "Ignoring NEXT_PUBLIC_CODEBUFF_APP_URL={}://{host}: release downloads come only from codebuff.com or freebuff.com (or localhost). Downloading from {DEFAULT_DOWNLOAD_ORIGIN}.",
            parsed.scheme
        )
    } else {
        format!(
            "Ignoring NEXT_PUBLIC_CODEBUFF_APP_URL={}://{host}: release downloads must use https (http is allowed only for localhost). Downloading from {DEFAULT_DOWNLOAD_ORIGIN}.",
            parsed.scheme
        )
    };
    (DEFAULT_DOWNLOAD_ORIGIN.to_string(), Some(warning))
}

/// A release version the launcher will put into a download URL or a file
/// name: strict `MAJOR.MINOR.PATCH` with an optional dot-separated
/// alphanumeric prerelease, and nothing else.
pub fn is_strict_release_version(version: &str) -> bool {
    if version.is_empty() || version.len() > 64 || !version.is_ascii() {
        return false;
    }

    let (core, prerelease) = match version.split_once('-') {
        Some((core, prerelease)) => (core, Some(prerelease)),
        None => (version, None),
    };

    let mut parts = core.split('.');
    for _ in 0..3 {
        let Some(part) = parts.next() else {
            return false;
        };
        if !is_numeric_identifier(part) {
            return false;
        }
    }
    if parts.next().is_some() {
        return false;
    }

    match prerelease {
        None => true,
        Some(value) => {
            !value.is_empty()
                && value.split('.').all(|identifier| {
                    !identifier.is_empty()
                        && identifier
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && (is_numeric_identifier(identifier)
                            || identifier.bytes().any(|b| b.is_ascii_alphabetic() || b == b'-'))
                })
        }
    }
}

fn is_numeric_identifier(value: &str) -> bool {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if value.len() > 1 && value.starts_with('0') {
        return false;
    }
    value.len() <= 9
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
