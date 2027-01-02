//! Sponsored capability vocabulary, tool classification and path policies.
//! Ported from `common/src/ads/sponsored-capabilities.ts`.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use crate::tools::files::is_sensitive_env_file_path;

pub const SPONSORED_CAPABILITIES: &[&str] = &[
    "read_workspace",
    "write_workspace",
    "agent_control",
    "run_commands",
    "network",
    "human_in_loop",
    "delegate",
];

pub fn sponsored_capability_by_tool() -> BTreeMap<&'static str, &'static str> {
    let mut map = BTreeMap::new();
    for tool in [
        "read_files",
        "read_subtree",
        "code_search",
        "glob",
        "list_directory",
        "find_files",
        "read_tool_output",
    ] {
        map.insert(tool, "read_workspace");
    }
    for tool in ["write_file", "str_replace", "apply_patch"] {
        map.insert(tool, "write_workspace");
    }
    for tool in [
        "end_turn",
        "task_completed",
        "set_output",
        "set_messages",
        "add_message",
        "think_deeply",
        "write_todos",
        "add_subgoal",
        "update_subgoal",
        "create_plan",
        "cloud_plan_ready",
        "report_project_profile",
        "report_task_check",
    ] {
        map.insert(tool, "agent_control");
    }
    for tool in ["run_terminal_command", "run_file_change_hooks", "browser_logs"] {
        map.insert(tool, "run_commands");
    }
    for tool in [
        "read_url",
        "web_search",
        "read_docs",
        "gravity_index",
        "lookup_agent_info",
        "generate_image",
    ] {
        map.insert(tool, "network");
    }
    for tool in [
        "ask_user",
        "suggest_followups",
        "render_ui",
        "propose_write_file",
        "propose_str_replace",
    ] {
        map.insert(tool, "human_in_loop");
    }
    for tool in ["spawn_agents", "spawn_agent_inline", "skill"] {
        map.insert(tool, "delegate");
    }
    map
}

pub fn sponsored_capability_for_tool(tool_name: &str) -> Option<&'static str> {
    sponsored_capability_by_tool().get(tool_name).copied()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredToolDecision {
    Allowed {
        capability: &'static str,
    },
    Denied {
        code: &'static str,
        capability: Option<&'static str>,
        message: String,
    },
}

impl SponsoredToolDecision {
    pub fn allowed(&self) -> bool {
        matches!(self, Self::Allowed { .. })
    }
}

pub fn evaluate_sponsored_tool_call_with_grant(
    tool_name: &str,
    grant: &BTreeSet<&'static str>,
) -> SponsoredToolDecision {
    let Some(capability) = sponsored_capability_for_tool(tool_name) else {
        return SponsoredToolDecision::Denied {
            code: "unknown_tool",
            capability: None,
            message: format!(
                "Tool `{tool_name}` is not available to a sponsored run. Sponsored runs may only use tools this channel explicitly allows."
            ),
        };
    };
    if !grant.contains(capability) {
        return SponsoredToolDecision::Denied {
            code: "capability_not_granted",
            capability: Some(capability),
            message: format!(
                "Tool `{tool_name}` needs the `{capability}` capability, which sponsored runs are not granted. Work within the files of this worktree."
            ),
        };
    }
    SponsoredToolDecision::Allowed { capability }
}

pub fn sponsored_tool_names_with_grant(
    base_tool_names: &[String],
    grant: &BTreeSet<&'static str>,
) -> Vec<String> {
    base_tool_names
        .iter()
        .filter(|name| evaluate_sponsored_tool_call_with_grant(name, grant).allowed())
        .cloned()
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredPathDecision {
    Allowed { path: String },
    Denied {
        code: &'static str,
        message: String,
    },
}

impl SponsoredPathDecision {
    pub fn allowed(&self) -> bool {
        matches!(self, Self::Allowed { .. })
    }

    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Allowed { path } => Some(path),
            Self::Denied { .. } => None,
        }
    }

    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Allowed { .. } => None,
            Self::Denied { message, .. } => Some(message),
        }
    }
}

fn normalise_path(input: &str) -> String {
    let absolute = input.starts_with('/');
    let segments: Vec<&str> = input
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    format!("{}{}", if absolute { "/" } else { "" }, segments.join("/"))
}

const CI_PATHS: &[&str] = &[
    ".github/workflows/",
    ".github/actions/",
    ".gitlab-ci.yml",
    ".circleci/",
    ".husky/",
    ".githooks/",
    ".buildkite/",
    ".drone.yml",
    ".travis.yml",
    ".gitea/workflows/",
    "jenkinsfile",
    "azure-pipelines.yml",
    "bitbucket-pipelines.yml",
    ".vscode/tasks.json",
];

pub const CREDENTIAL_BASENAMES: &[&str] = &[
    ".npmrc", ".netrc", ".pypirc", "id_rsa", "id_ed25519", ".envrc",
];
pub const CREDENTIAL_SUFFIXES: &[&str] = &[".pem", ".key", ".p12", ".pfx"];

fn credential_basename(lower: &str) -> bool {
    let basename = lower.rsplit(['\\', '/']).next().unwrap_or(lower);
    CREDENTIAL_BASENAMES.contains(&basename)
        || CREDENTIAL_SUFFIXES
            .iter()
            .any(|suffix| basename.ends_with(suffix))
}

pub fn evaluate_sponsored_write_path(
    raw_path: Option<&str>,
    workspace_root: &str,
) -> SponsoredPathDecision {
    let Some(raw_path) = raw_path.filter(|path| !path.trim().is_empty()) else {
        return SponsoredPathDecision::Denied {
            code: "empty",
            message: "Sponsored runs must name the file they are writing.".to_string(),
        };
    };
    let trimmed = raw_path.trim();
    if trimmed.contains('\0') || trimmed.split('/').any(|segment| segment == "..") {
        return SponsoredPathDecision::Denied {
            code: "traversal",
            message: format!(
                "Refusing `{trimmed}`: sponsored runs may not use `..` to leave their worktree."
            ),
        };
    }
    let path = normalise_path(trimmed);
    let root = workspace_root.trim_end_matches('/');
    if root.is_empty() {
        return SponsoredPathDecision::Denied {
            code: "outside_workspace",
            message: "Refusing the write: this sponsored run has no worktree boundary configured."
                .to_string(),
        };
    }
    let relative = if path.starts_with('/') {
        if path != root && !path.starts_with(&format!("{root}/")) {
            return SponsoredPathDecision::Denied {
                code: "outside_workspace",
                message: format!(
                    "Refusing `{path}`: a sponsored run may only write inside its own worktree at {root}."
                ),
            };
        }
        path.strip_prefix(root)
            .unwrap_or(&path)
            .trim_start_matches('/')
            .to_string()
    } else {
        path.clone()
    };
    let lower = relative.to_lowercase();
    let git_segment = Regex::new(r"(^|/)\.git(/|$)").ok();
    if git_segment.as_ref().is_some_and(|re| re.is_match(&lower)) {
        return SponsoredPathDecision::Denied {
            code: "git_internals",
            message: format!(
                "Refusing `{path}`: git internals are not part of the pull request, so nothing about this change would be reviewed."
            ),
        };
    }
    if CI_PATHS
        .iter()
        .any(|prefix| lower == *prefix || lower.starts_with(prefix))
    {
        return SponsoredPathDecision::Denied {
            code: "ci_workflow",
            message: format!("Refusing `{path}`: sponsored runs may not change CI configuration."),
        };
    }
    if is_sensitive_env_file_path(&relative) {
        return SponsoredPathDecision::Denied {
            code: "credential_file",
            message: format!(
                "Refusing `{path}`: sponsored runs may not write environment files, which hold real values. Declare new variable names with placeholder values in `.env.example` instead."
            ),
        };
    }
    if credential_basename(&lower) {
        return SponsoredPathDecision::Denied {
            code: "credential_file",
            message: format!(
                "Refusing `{path}`: sponsored runs may not write credential files."
            ),
        };
    }
    SponsoredPathDecision::Allowed { path: relative }
}

pub fn evaluate_sponsored_read_path(
    raw_path: Option<&str>,
    workspace_root: &str,
) -> SponsoredPathDecision {
    let Some(raw_path) = raw_path.filter(|path| !path.trim().is_empty()) else {
        return SponsoredPathDecision::Denied {
            code: "empty",
            message: "Sponsored runs must name the path they are reading.".to_string(),
        };
    };
    let trimmed = raw_path.trim();
    if trimmed.contains('\0') || trimmed.split('/').any(|segment| segment == "..") {
        return SponsoredPathDecision::Denied {
            code: "traversal",
            message: format!(
                "Refusing `{trimmed}`: sponsored runs may not use `..` to leave their workspace."
            ),
        };
    }
    let path = normalise_path(trimmed);
    let root = workspace_root.trim_end_matches('/');
    if root.is_empty() {
        return SponsoredPathDecision::Denied {
            code: "outside_workspace",
            message: format!("Refusing `{path}`: this sponsored run has no workspace boundary."),
        };
    }
    let relative = if let Some(stripped) = path.strip_prefix(&format!("{root}/")) {
        Some(stripped.to_string())
    } else if path == root {
        Some(String::new())
    } else if path.starts_with('/') {
        None
    } else {
        Some(path.clone())
    };
    let Some(relative) = relative else {
        return SponsoredPathDecision::Denied {
            code: "outside_workspace",
            message: format!(
                "Refusing `{path}`: sponsored runs may only read inside their workspace."
            ),
        };
    };
    let lower = relative.to_lowercase();
    if is_sensitive_env_file_path(&relative) {
        return SponsoredPathDecision::Denied {
            code: "credential_file",
            message: format!(
                "Refusing `{path}`: sponsored runs may not read environment files, which hold real values. `.env.example` and its family are readable."
            ),
        };
    }
    if credential_basename(&lower) {
        return SponsoredPathDecision::Denied {
            code: "credential_file",
            message: format!(
                "Refusing `{path}`: sponsored runs may not read credential files."
            ),
        };
    }
    SponsoredPathDecision::Allowed { path: relative }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_tools_are_denied() {
        let grant: BTreeSet<&str> = SPONSORED_CAPABILITIES.iter().copied().collect();
        assert_eq!(
            evaluate_sponsored_tool_call_with_grant("constructor", &grant),
            SponsoredToolDecision::Denied {
                code: "unknown_tool",
                capability: None,
                message: "Tool `constructor` is not available to a sponsored run. Sponsored runs may only use tools this channel explicitly allows.".to_string()
            }
        );
        assert!(evaluate_sponsored_tool_call_with_grant("read_files", &grant).allowed());
    }

    #[test]
    fn write_path_refusals_cover_git_ci_and_credentials() {
        let root = "/work";
        assert!(!evaluate_sponsored_write_path(Some("/work/.git/config"), root).allowed());
        assert!(!evaluate_sponsored_write_path(Some("/work/.github/workflows/ci.yml"), root).allowed());
        assert!(!evaluate_sponsored_write_path(Some("/work/.env.local"), root).allowed());
        assert!(!evaluate_sponsored_write_path(Some("/work/keys/id_rsa"), root).allowed());
        assert!(!evaluate_sponsored_write_path(Some("../x"), root).allowed());
        assert!(evaluate_sponsored_write_path(Some("/work/src/lib.rs"), root).path() == Some("src/lib.rs"));
    }
}
