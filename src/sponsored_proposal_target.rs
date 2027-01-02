//! Repository and workspace keys for sponsored proposals.
//! Ported from `common/src/ads/sponsored-proposal-target.ts` and
//! `cli/src/utils/sponsored-proposal-target.ts`.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;

pub fn normalize_repo_full_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('/');
    let cleaned = trimmed
        .strip_suffix(".git")
        .or_else(|| trimmed.strip_suffix(".GIT"))
        .unwrap_or(trimmed);
    let pattern = Regex::new(r"^[A-Za-z0-9._-]{1,100}/[A-Za-z0-9._-]{1,100}$").ok()?;
    if !pattern.is_match(cleaned) {
        return None;
    }
    if cleaned.split('/').any(|segment| !segment.is_empty() && segment.chars().all(|c| c == '.')) {
        return None;
    }
    Some(cleaned.to_lowercase())
}

pub fn repo_full_name_from_remote(remote_url: Option<&str>) -> Option<String> {
    let trimmed = remote_url?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let scheme = Regex::new(r"^[a-zA-Z][a-zA-Z0-9+.-]*://").ok()?;
    let scp_like = Regex::new(r"^[^/]+@[^/:]+:").ok()?;
    let has_scheme = scheme.is_match(trimmed);
    if !has_scheme && !scp_like.is_match(trimmed) {
        return None;
    }
    let without_scheme = scheme.replace(trimmed, "");
    if without_scheme.contains("://") || without_scheme.starts_with('/') {
        return None;
    }
    let credentials = Regex::new(r"^[^/@]*@").ok()?;
    let without_credentials = credentials.replace(&without_scheme, "");
    let host = Regex::new(r"^[^/:]+")
        .ok()?
        .find(&without_credentials)?
        .as_str();
    if !host.chars().any(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let path = Regex::new(r"^[^/:]+[/:]")
        .ok()?
        .replace(&without_credentials, "");
    let cleaned = Regex::new(r"(?i)\.git$")
        .ok()?
        .replace(path.as_ref(), "")
        .trim_matches('/')
        .to_string();
    let parts: Vec<&str> = cleaned.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    normalize_repo_full_name(&format!(
        "{}/{}",
        parts[parts.len() - 2],
        parts[parts.len() - 1]
    ))
}

pub fn sponsored_workspace_id(root: &str) -> Option<String> {
    let raw = fs::read_to_string(Path::new(root).join(".freebuff").join("project-id")).ok()?;
    let value = raw.trim().to_lowercase();
    let pattern = Regex::new(
        r"^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$",
    )
    .ok()?;
    if pattern.is_match(&value) {
        Some(value)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SponsoredLocalTarget {
    Repo {
        #[serde(rename = "repoFullName")]
        repo_full_name: String,
    },
    Workspace {
        #[serde(rename = "workspaceId")]
        workspace_id: String,
    },
}

impl SponsoredLocalTarget {
    pub fn key(&self) -> String {
        match self {
            Self::Repo { repo_full_name } => repo_full_name.clone(),
            Self::Workspace { workspace_id } => format!("workspace:{workspace_id}"),
        }
    }
}

fn read_origin_remote(cwd: &str) -> Option<String> {
    let output = Command::new("git")
        .args(["remote", "get-url", "origin"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let _ = Duration::from_secs(5);
        Some(text)
    } else {
        None
    }
}

pub fn sponsored_proposal_local_target(root: Option<&str>) -> Option<SponsoredLocalTarget> {
    let root = root?;
    if let Some(workspace_id) = sponsored_workspace_id(root) {
        return Some(SponsoredLocalTarget::Workspace { workspace_id });
    }
    let remote = read_origin_remote(root);
    repo_full_name_from_remote(remote.as_deref())
        .map(|repo_full_name| SponsoredLocalTarget::Repo { repo_full_name })
}

pub fn sponsored_proposal_target(root: Option<&str>) -> Option<String> {
    sponsored_proposal_local_target(root).map(|target| target.key())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_forms_normalize() {
        assert_eq!(repo_full_name_from_remote(Some("git@github.com:Owner/Repo.git")).as_deref(), Some("owner/repo"));
        assert_eq!(repo_full_name_from_remote(Some("https://github.com/Owner/Repo/")).as_deref(), Some("owner/repo"));
        assert_eq!(repo_full_name_from_remote(Some("file:///home/u/thing")), None);
        assert_eq!(repo_full_name_from_remote(Some("/home/u/thing")), None);
        assert_eq!(repo_full_name_from_remote(Some("https://github.com/../..")), None);
    }
}
