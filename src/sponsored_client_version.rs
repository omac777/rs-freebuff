//! Which build of which client accepted a sponsored proposal.
//! Ported from `common/src/ads/sponsored-client-version.ts`.

use std::sync::LazyLock;

use regex::Regex;

/// Closed, bounded form: `desktop/<version>` or `cli/<version>`.
pub static SPONSORED_CLIENT_VERSION_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(desktop|cli)/[0-9A-Za-z][0-9A-Za-z.+-]{0,31}$").expect("client version pattern")
});

const USER_AGENT_PREFIXES: &[(&str, &str)] = &[
    ("Freebuff-Desktop/", "desktop"),
    ("Freebuff-CLI/", "cli"),
];

/// `Freebuff-Desktop/0.0.151 (…)` -> `desktop/0.0.151`, else `None`.
pub fn sponsored_client_version_from_user_agent(user_agent: Option<&str>) -> Option<String> {
    let user_agent = user_agent?.trim();
    for (prefix, client) in USER_AGENT_PREFIXES {
        let Some(rest) = user_agent.strip_prefix(prefix) else {
            continue;
        };
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let value = format!("{client}/{}", &rest[..end]);
        return SPONSORED_CLIENT_VERSION_PATTERN
            .is_match(&value)
            .then_some(value);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desktop_and_cli_user_agents() {
        assert_eq!(
            sponsored_client_version_from_user_agent(Some("Freebuff-Desktop/0.0.151 (x)")).as_deref(),
            Some("desktop/0.0.151")
        );
        assert_eq!(
            sponsored_client_version_from_user_agent(Some("Freebuff-CLI/1.2.3")).as_deref(),
            Some("cli/1.2.3")
        );
        assert_eq!(
            sponsored_client_version_from_user_agent(Some("Freebuff-CLI/ 1.2.3")),
            None
        );
    }
}
