//! Agent ID parsing and remote template publisher trust, ported from
//! `common/src/util/agent-id-parsing.ts`, `common/src/util/agent-name-normalization.ts`,
//! and `sdk/src/agent-publisher-trust.ts`.

use regex::Regex;

pub const DEFAULT_ORG_PREFIX: &str = "codebuff/";
pub const TRUSTED_AGENT_PUBLISHERS_ENV_VAR: &str = "CODEBUFF_TRUSTED_AGENT_PUBLISHERS";
pub const ALWAYS_TRUSTED_AGENT_PUBLISHERS: [&str; 1] = ["codebuff"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAgentId {
    pub publisher_id: Option<String>,
    pub agent_id: Option<String>,
    pub version: Option<String>,
    pub given_agent_id: String,
}

fn split_name_version(value: &str) -> (String, Option<String>) {
    let version_match = Regex::new(r"^(.+)@(.+)$").expect("valid regex");
    match version_match.captures(value) {
        Some(captures) => (
            captures.get(1).map_or("", |m| m.as_str()).to_string(),
            Some(captures.get(2).map_or("", |m| m.as_str()).to_string()),
        ),
        None => (value.to_string(), None),
    }
}

fn empty_parsed(full: &str) -> ParsedAgentId {
    ParsedAgentId {
        publisher_id: None,
        agent_id: None,
        version: None,
        given_agent_id: full.to_string(),
    }
}

/// Parse `publisher/agentId[@version]` or `agentId[@version]`.
pub fn parse_agent_id(full_agent_id: &str) -> ParsedAgentId {
    let parts: Vec<&str> = full_agent_id.split('/').collect();
    if parts.len() == 2 {
        let (publisher_id, agent_name_with_version) = (parts[0], parts[1]);
        if publisher_id.is_empty() || agent_name_with_version.is_empty() {
            return empty_parsed(full_agent_id);
        }
        let (agent_id, version) = split_name_version(agent_name_with_version);
        return ParsedAgentId {
            publisher_id: Some(publisher_id.to_string()),
            agent_id: Some(agent_id),
            version,
            given_agent_id: full_agent_id.to_string(),
        };
    }
    if parts.len() == 1 {
        let agent_name_with_version = parts[0];
        if agent_name_with_version.is_empty() {
            return empty_parsed(full_agent_id);
        }
        let (agent_id, version) = split_name_version(agent_name_with_version);
        return ParsedAgentId {
            publisher_id: None,
            agent_id: Some(agent_id),
            version,
            given_agent_id: full_agent_id.to_string(),
        };
    }
    empty_parsed(full_agent_id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedAgentId {
    pub publisher_id: String,
    pub agent_id: String,
    pub version: Option<String>,
}

/// Parse a published `publisher/agent[@version]` ID, or return None.
pub fn parse_published_agent_id(full_agent_id: &str) -> Option<PublishedAgentId> {
    let parsed = parse_agent_id(full_agent_id);
    let publisher_id = parsed.publisher_id?;
    let agent_id = parsed.agent_id?;
    Some(PublishedAgentId {
        publisher_id,
        agent_id,
        version: parsed.version,
    })
}

/// Accept underscores as aliases for hyphens in the agent-name segment.
/// Publisher IDs and version strings are preserved as written.
pub fn normalize_agent_id_for_lookup(full_agent_id: &str) -> String {
    let parts: Vec<&str> = full_agent_id.split('/').collect();
    if parts.len() > 2 {
        return full_agent_id.to_string();
    }
    let normalize_name_with_version = |agent_name_with_version: &str| -> String {
        match agent_name_with_version.find('@') {
            Some(version_start) => {
                let agent_name = &agent_name_with_version[..version_start];
                let version = &agent_name_with_version[version_start..];
                format!("{}{version}", agent_name.replace('_', "-"))
            }
            None => agent_name_with_version.replace('_', "-"),
        }
    };
    if parts.len() == 1 {
        return normalize_name_with_version(full_agent_id);
    }
    let (publisher_id, agent_name_with_version) = (parts[0], parts[1]);
    if publisher_id.is_empty() || agent_name_with_version.is_empty() {
        return full_agent_id.to_string();
    }
    format!(
        "{publisher_id}/{}",
        normalize_name_with_version(agent_name_with_version)
    )
}

/// Splits the env var's comma-separated list; blanks are dropped.
pub fn parse_trusted_agent_publishers(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect()
}

/// The complete trusted set for one run.
pub fn resolve_trusted_agent_publishers(
    trusted_agent_publishers: Option<&[String]>,
    env_value: Option<&str>,
) -> Vec<String> {
    let mut trusted: Vec<String> = ALWAYS_TRUSTED_AGENT_PUBLISHERS
        .iter()
        .map(|publisher| (*publisher).to_string())
        .collect();
    trusted.extend(parse_trusted_agent_publishers(env_value));
    if let Some(trusted_agent_publishers) = trusted_agent_publishers {
        trusted.extend(
            trusted_agent_publishers
                .iter()
                .map(|entry| entry.trim())
                .filter(|entry| !entry.is_empty())
                .map(str::to_string),
        );
    }
    trusted
}

/// A registry template is executable when it has string `handleSteps` or a
/// non-empty `mcpServers` map.
pub fn has_executable_content(template: &serde_json::Value) -> bool {
    let handle_steps = template
        .get("handleSteps")
        .is_some_and(serde_json::Value::is_string);
    let mcp_servers = template
        .get("mcpServers")
        .and_then(serde_json::Value::as_object)
        .is_some_and(|servers| !servers.is_empty());
    handle_steps || mcp_servers
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntrustedAgentPublisherError {
    pub publisher_id: String,
    pub agent_id: String,
    pub version: String,
}

impl std::fmt::Display for UntrustedAgentPublisherError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let publisher_id = &self.publisher_id;
        let agent_id = &self.agent_id;
        let version = &self.version;
        write!(
            formatter,
            "Agent {publisher_id}/{agent_id}@{version} contains executable handleSteps or MCP servers from an untrusted publisher and was not loaded. Registry agents run their handleSteps as code and start their MCP servers on this machine, so a publisher must be trusted before such agents can run. To run it, set {TRUSTED_AGENT_PUBLISHERS_ENV_VAR}={publisher_id} (comma-separated for more than one) or pass trustedAgentPublishers: ['{publisher_id}'] to the SDK client."
        )
    }
}

impl std::error::Error for UntrustedAgentPublisherError {}

/// Decide whether a validated remote template may load. Returns the error to
/// raise when the publisher is not trusted for executable content.
pub fn check_remote_agent_template_trust(
    template: &serde_json::Value,
    publisher_id: &str,
    agent_id: &str,
    version: &str,
    trusted_publishers: &[String],
) -> Option<UntrustedAgentPublisherError> {
    if !has_executable_content(template) {
        return None;
    }
    if trusted_publishers
        .iter()
        .any(|publisher| publisher == publisher_id)
    {
        return None;
    }
    Some(UntrustedAgentPublisherError {
        publisher_id: publisher_id.to_string(),
        agent_id: agent_id.to_string(),
        version: version.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_published_local_and_versioned_ids() {
        let parsed = parse_agent_id("codebuff/researcher@1.2.3");
        assert_eq!(parsed.publisher_id.as_deref(), Some("codebuff"));
        assert_eq!(parsed.agent_id.as_deref(), Some("researcher"));
        assert_eq!(parsed.version.as_deref(), Some("1.2.3"));
        assert_eq!(parsed.given_agent_id, "codebuff/researcher@1.2.3");

        let parsed = parse_agent_id("file-picker");
        assert_eq!(parsed.publisher_id, None);
        assert_eq!(parsed.agent_id.as_deref(), Some("file-picker"));
        assert_eq!(parsed.version, None);

        let parsed = parse_agent_id("a/b/c");
        assert_eq!(parsed.agent_id, None);
        assert!(parse_published_agent_id("file-picker").is_none());
        assert_eq!(
            parse_published_agent_id("codebuff/a@1.0.0"),
            Some(PublishedAgentId {
                publisher_id: "codebuff".into(),
                agent_id: "a".into(),
                version: Some("1.0.0".into()),
            })
        );
    }

    #[test]
    fn lookup_normalization_accepts_underscores_only_in_names() {
        assert_eq!(normalize_agent_id_for_lookup("file_picker"), "file-picker");
        assert_eq!(
            normalize_agent_id_for_lookup("pub_isher/file_picker@1.0.0"),
            "pub_isher/file-picker@1.0.0"
        );
        assert_eq!(normalize_agent_id_for_lookup("a/b/c"), "a/b/c");
    }

    #[test]
    fn trusted_publishers_include_codebuff_and_the_env_list() {
        let trusted = resolve_trusted_agent_publishers(
            Some(&["  omy  ".to_string(), String::new()]),
            Some("acme, other"),
        );
        assert_eq!(trusted, vec!["codebuff", "acme", "other", "omy"]);
        assert!(parse_trusted_agent_publishers(Some("")).is_empty());
    }

    #[test]
    fn executable_remote_templates_need_a_trusted_publisher() {
        let data_only = serde_json::json!({"id": "a"});
        assert!(check_remote_agent_template_trust(&data_only, "acme", "a", "1.0.0", &["codebuff".into()]).is_none());
        let executable = serde_json::json!({"handleSteps": "function* () {}"});
        let error = check_remote_agent_template_trust(&executable, "acme", "a", "1.0.0", &["codebuff".into()]).unwrap();
        assert!(error.to_string().contains("CODEBUFF_TRUSTED_AGENT_PUBLISHERS=acme"));
        assert!(check_remote_agent_template_trust(&executable, "codebuff", "a", "1.0.0", &["codebuff".into()]).is_none());
        let with_mcp = serde_json::json!({"mcpServers": {"s": {}}});
        assert!(check_remote_agent_template_trust(&with_mcp, "acme", "a", "1.0.0", &["codebuff".into()]).is_some());
    }
}
