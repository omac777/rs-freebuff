//! Organic PostHog link detection.
//! Ported from `common/src/ads/organic-links.ts`.

use url::Url;

const POSTHOG_LINK_HOSTS: &[&str] = &[
    "posthog.com",
    "www.posthog.com",
    "app.posthog.com",
    "us.posthog.com",
    "eu.posthog.com",
];

pub const ORGANIC_LINK_MAX_URL_LENGTH: usize = 2048;

pub const ORGANIC_LINK_SURFACES: &[&str] = &["web", "desktop"];

/// Never replace an existing sponsored click or turn an arbitrary URL into a
/// redirect.
pub fn is_organic_posthog_url(value: &str) -> bool {
    if value.is_empty() || value.encode_utf16().count() > ORGANIC_LINK_MAX_URL_LENGTH {
        return false;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    if url.port().is_some() {
        return false;
    }
    if url.query_pairs().any(|(key, _)| key == "bfcid") {
        return false;
    }
    match url.host_str() {
        Some(host) => POSTHOG_LINK_HOSTS.contains(&host),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clean_posthog_links_are_organic() {
        assert!(is_organic_posthog_url(
            "https://app.posthog.com/project/1"
        ));
        assert!(!is_organic_posthog_url("https://posthog.com/?bfcid=x"));
        assert!(!is_organic_posthog_url("http://evil.com/posthog.com"));
        assert!(!is_organic_posthog_url("https://posthog.com:8443/"));
        assert!(!is_organic_posthog_url("https://user@posthog.com/"));
        assert!(!is_organic_posthog_url("ftp://posthog.com/"));
        assert!(!is_organic_posthog_url(""));
    }
}
