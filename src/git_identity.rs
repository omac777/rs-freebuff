//! Git identity metadata for `codebuff_metadata.git_identity`, ported from
//! `common/src/util/git-identity.ts` and `common/src/desktop-cloud/repo-key.ts`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};
use tokio::process::Command;

pub const SEND_GIT_IDENTITY: bool = true;
pub const MAX_GIT_IDENTITY_CHARS: usize = 1_000;
const GIT_IDENTITY_TIMEOUT_MS: u64 = 2_000;
const GIT_IDENTITY_TTL_MS: Duration = Duration::from_secs(60 * 60);
const GIT_IDENTITY_MAX_ROOTS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitIdentity {
    pub remote_host: Option<String>,
    pub remote_owner: Option<String>,
    pub email_domain: Option<String>,
}

impl GitIdentity {
    /// Build the JSON object sent in `git_identity` (unknown fields dropped).
    pub fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        if let Some(host) = &self.remote_host {
            object.insert("remote_host".to_string(), json!(host));
        }
        if let Some(owner) = &self.remote_owner {
            object.insert("remote_owner".to_string(), json!(owner));
        }
        if let Some(domain) = &self.email_domain {
            object.insert("email_domain".to_string(), json!(domain));
        }
        Value::Object(object)
    }
}

fn is_public_domain_name(name: &str) -> bool {
    if name.len() > 253 {
        return false;
    }
    let pattern = Regex::new(
        r"^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z][a-z0-9-]{0,61}[a-z0-9]$",
    )
    .expect("valid domain regex");
    if !pattern.is_match(name) {
        return false;
    }
    let tld = name.rsplit('.').next().unwrap_or("");
    if [
        "arpa",
        "example",
        "home",
        "internal",
        "invalid",
        "lan",
        "local",
        "localdomain",
        "localhost",
        "test",
    ]
    .contains(&tld)
    {
        return false;
    }
    let placeholder = Regex::new(r"(^|\.)example\.(com|net|org)$").expect("valid regex");
    !placeholder.is_match(name)
}

/// A git server host name, lowercased, or null when it is not a public one.
pub fn normalize_git_host(value: Option<&str>) -> Option<String> {
    let value = value?;
    let host = value.trim().to_lowercase();
    let alias = Regex::new(r"^(github\.com|gitlab\.com|bitbucket\.org)-[a-z0-9._-]+$")
        .expect("valid regex");
    let host = alias.replace(&host, "$1").into_owned();
    is_public_domain_name(&host).then_some(host)
}

/// A repository owner, lowercased, or null.
pub fn normalize_git_owner(value: Option<&str>) -> Option<String> {
    let owner = value?.trim().to_lowercase();
    let pattern = Regex::new(r"^[a-z0-9][a-z0-9._-]{0,99}$").expect("valid regex");
    pattern.is_match(&owner).then_some(owner)
}

/// An email domain, lowercased, with only what follows the last `@` kept.
pub fn normalize_email_domain(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.len() > 320 {
        return None;
    }
    let domain = match value.rfind('@') {
        Some(index) => &value[index + 1..],
        None => value,
    };
    let domain = domain.trim().to_lowercase();
    let domain = domain.strip_suffix('.').unwrap_or(&domain).to_string();
    if !is_public_domain_name(&domain) {
        return None;
    }
    if domain.split('.').any(|label| label == "noreply") {
        return None;
    }
    Some(domain)
}

/// The hosted repository part of a remote URL as `host/path`, lowercased.
/// SSH and HTTPS spellings agree. A path or `file://` remote has no key.
pub fn repo_key_from_remote(remote_url: Option<&str>) -> Option<String> {
    let trimmed = remote_url?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let scheme_re = Regex::new(r"^([a-zA-Z][a-zA-Z0-9+.-]*):\/\/").expect("valid regex");
    let (host, path) = if let Some(captures) = scheme_re.captures(trimmed) {
        let scheme = captures
            .get(1)
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default();
        if !["ssh", "git", "http", "https", "git+ssh", "ssh+git"].contains(&scheme.as_str()) {
            return None;
        }
        let rest = &trimmed[captures.get(0).map(|m| m.end()).unwrap_or(0)..];
        let credentials = Regex::new(r"^[^/@]*@").expect("valid regex");
        let rest = credentials.replace(rest, "");
        let match_re = Regex::new(r"^([^/:]+)(?::\d+)?/(.*)$").expect("valid regex");
        let parts = match_re.captures(&rest)?;
        (
            parts.get(1)?.as_str().to_string(),
            parts.get(2)?.as_str().to_string(),
        )
    } else {
        let scp_re = Regex::new(r"^[^/@]+@([^/:]+):(.*)$").expect("valid regex");
        let parts = scp_re.captures(trimmed)?;
        (
            parts.get(1)?.as_str().to_string(),
            parts.get(2)?.as_str().to_string(),
        )
    };
    let host_re = Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9.-]*$").expect("valid regex");
    if !host_re.is_match(&host) {
        return None;
    }
    let strip_query = Regex::new(r"[?#].*$").expect("valid regex");
    let path = strip_query.replace(&path, "").into_owned();
    let path = path.trim_end_matches('/');
    let strip_git = Regex::new(r"(?i)\.git$").expect("valid regex");
    let path = strip_git.replace(path, "").into_owned();
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() < 2 || parts.iter().any(|part| *part == "." || *part == "..") {
        return None;
    }
    Some(format!("{host}/{}", parts.join("/")).to_lowercase())
}

/// The host and owner of a git remote URL, or null.
pub fn git_remote_host_and_owner(remote_url: Option<&str>) -> Option<(String, String)> {
    let key = repo_key_from_remote(remote_url)?;
    let mut segments: Vec<&str> = key.split('/').collect();
    if segments.is_empty() {
        return None;
    }
    let raw_host = segments.remove(0);
    let host = normalize_git_host(Some(raw_host))?;
    let azure = Regex::new(r"^(ssh\.dev\.azure\.com|vs-ssh\.visualstudio\.com)$").expect("valid regex");
    if azure.is_match(&host) && segments.first() == Some(&"v3") {
        segments.remove(0);
    }
    if segments.len() < 2 {
        return None;
    }
    let owner = normalize_git_owner(Some(segments[0]))?;
    Some((host, owner))
}

/// What the SDK sends for a checkout, or None when there is nothing.
pub fn build_git_identity(remote_url: Option<&str>, email: Option<&str>) -> Option<GitIdentity> {
    let remote = git_remote_host_and_owner(remote_url);
    let email_domain = email
        .filter(|value| value.trim().rfind('@').is_some_and(|index| index > 0))
        .and_then(|value| normalize_email_domain(Some(value)));
    if remote.is_none() && email_domain.is_none() {
        return None;
    }
    let (remote_host, remote_owner) = match remote {
        Some((host, owner)) => (Some(host), Some(owner)),
        None => (None, None),
    };
    Some(GitIdentity {
        remote_host,
        remote_owner,
        email_domain,
    })
}

/// Parse the JSON string sent in `codebuff_metadata.git_identity` back through
/// the same normalisers, dropping anything else.
pub fn parse_git_identity(raw: &str) -> Option<GitIdentity> {
    if raw.chars().count() > MAX_GIT_IDENTITY_CHARS {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let owner = normalize_git_owner(parsed.get("remote_owner").and_then(Value::as_str));
    let host = owner
        .as_ref()
        .and_then(|_| normalize_git_host(parsed.get("remote_host").and_then(Value::as_str)));
    let email_domain = normalize_email_domain(parsed.get("email_domain").and_then(Value::as_str));
    if owner.is_none() && email_domain.is_none() {
        return None;
    }
    Some(GitIdentity {
        remote_host: host,
        remote_owner: owner,
        email_domain,
    })
}

struct CacheEntry {
    at: Instant,
    identity: Option<GitIdentity>,
}

fn cache() -> &'static Mutex<BTreeMap<PathBuf, CacheEntry>> {
    static CACHE: OnceLock<Mutex<BTreeMap<PathBuf, CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

async fn read_git_value(cwd: &Path, args: &[&str]) -> (Option<String>, bool) {
    let output = Command::new("git").args(args).current_dir(cwd).output();
    match tokio::time::timeout(Duration::from_millis(GIT_IDENTITY_TIMEOUT_MS), output).await {
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            if output.status.success() {
                (Some(stdout), true)
            } else {
                // A nonzero exit is git's answer (no remote, no email).
                (None, true)
            }
        }
        _ => (None, false),
    }
}

/// Read and cache the bounded git identity for a checkout (`origin` remote and
/// `user.email` only). Never fails: missing git or values give `None`.
pub async fn get_git_identity(cwd: &Path) -> Option<GitIdentity> {
    let now = Instant::now();
    if let Some(identity) = cache().lock().ok().and_then(|cache| {
        cache.get(cwd).and_then(|entry| {
            (now >= entry.at && now.duration_since(entry.at) < GIT_IDENTITY_TTL_MS)
                .then(|| entry.identity.clone())
        })
    }) {
        return identity;
    }

    let (remote, remote_complete) = read_git_value(cwd, &["remote", "get-url", "origin"]).await;
    let (email, email_complete) = read_git_value(cwd, &["config", "user.email"]).await;
    let identity = build_git_identity(
        remote.as_deref().map(str::trim),
        email.as_deref().map(str::trim),
    );
    if remote_complete && email_complete
        && let Ok(mut cache) = cache().lock()
    {
        if cache.len() >= GIT_IDENTITY_MAX_ROOTS {
            cache.clear();
        }
        cache.insert(
            cwd.to_path_buf(),
            CacheEntry {
                at: now,
                identity: identity.clone(),
            },
        );
    }
    identity
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_spellings_agree_and_keep_only_host_and_owner() {
        let expected = Some(("github.com".to_string(), "acme".to_string()));
        for remote in [
            "https://github.com/Acme/api.git",
            "https://jane:ghp_secret@github.com/acme/api",
            "ssh://git@github.com:22/acme/api.git",
            "git@github.com:acme/api.git\n",
            "git@github.com-work:acme/api.git",
        ] {
            assert_eq!(git_remote_host_and_owner(Some(remote)), expected, "{remote}");
        }
        assert_eq!(
            git_remote_host_and_owner(Some(
                "https://gitlab.acme.com:8443/platform/tools/api.git"
            )),
            Some(("gitlab.acme.com".to_string(), "platform".to_string()))
        );
        assert_eq!(
            git_remote_host_and_owner(Some("git@ssh.dev.azure.com:v3/acme/Billing/api")),
            Some(("ssh.dev.azure.com".to_string(), "acme".to_string()))
        );
        for remote in [
            "",
            "/home/jane/code/api",
            "file:///home/jane/code/api",
            "git@work:acme/api.git",
            "https://10.0.0.5/acme/api.git",
            "https://nas.local/jane/api.git",
            "https://github.com/acme",
            "git@ssh.dev.azure.com:v3/api",
        ] {
            assert_eq!(git_remote_host_and_owner(Some(remote)), None, "{remote}");
        }
    }

    #[test]
    fn email_keeps_domain_and_drops_local_part_and_placeholder_addresses() {
        let identity = build_git_identity(None, Some("Jane.Doe@Acme.com\n")).unwrap();
        assert_eq!(identity.email_domain.as_deref(), Some("acme.com"));
        for email in [
            "",
            "jane",
            "@acme.com",
            "12345+jane@users.noreply.github.com",
            "jane@Janes-MacBook-Pro.local",
            "you@example.com",
        ] {
            assert_eq!(build_git_identity(None, Some(email)), None, "{email}");
        }
    }

    #[test]
    fn wire_value_round_trips_and_drops_unknown_fields() {
        let sent = build_git_identity(
            Some("git@github.com:Acme/billing-api.git"),
            Some("jane.doe@acme.com"),
        )
        .unwrap();
        assert_eq!(sent.remote_host.as_deref(), Some("github.com"));
        assert_eq!(sent.remote_owner.as_deref(), Some("acme"));
        assert_eq!(sent.email_domain.as_deref(), Some("acme.com"));
        let wire = sent.to_json().to_string();
        assert!(!wire.contains("jane"));
        assert!(!wire.contains("billing-api"));
        assert_eq!(parse_git_identity(&wire), Some(sent));
        assert_eq!(build_git_identity(None, None), None);
        let parsed = parse_git_identity(
            &json!({
                "remote_host": "work",
                "remote_owner": "Acme",
                "email_domain": "jane.doe@Acme.com",
                "repo": "billing-api",
                "path": "/home/jane/code"
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(parsed.remote_host, None);
        assert_eq!(parsed.remote_owner.as_deref(), Some("acme"));
        assert_eq!(parsed.email_domain.as_deref(), Some("acme.com"));
        for raw in ["", "{not json", "null", "42", "[]", "{}"] {
            assert_eq!(parse_git_identity(raw), None, "{raw}");
        }
        let padded = json!({"remote_owner": "acme", "pad": "a".repeat(1000)}).to_string();
        assert_eq!(parse_git_identity(&padded), None);
    }
}
