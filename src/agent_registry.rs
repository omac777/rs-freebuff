//! Agent template registry: local lookup, database cache, and the remote
//! registry fetch, ported from
//! `packages/agent-runtime/src/templates/agent-registry.ts` and
//! `sdk/src/impl/database.ts` (`fetchAgentFromDatabase`).

use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::sync::Mutex;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use crate::agent_id::{
    DEFAULT_ORG_PREFIX, TRUSTED_AGENT_PUBLISHERS_ENV_VAR, UntrustedAgentPublisherError,
    check_remote_agent_template_trust, normalize_agent_id_for_lookup, parse_published_agent_id,
    resolve_trusted_agent_publishers,
};
use crate::agent_template::{AgentTemplate, LocalAgentTemplates};

pub const AGENT_TRUST_GATE_HEADER: &str = "x-codebuff-agent-trust-gate";
pub const AGENT_TRUST_GATE_HEADER_VALUE: &str = "1";
/// Attempts after the first, matching the SDK's retry budget.
const MAX_RETRIES: u32 = 2;
const RETRY_BACKOFF_BASE_MS: u64 = 500;
const RETRY_BACKOFF_MAX_MS: u64 = 5_000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

const PUBLISHED_ID_SEGMENT: &str = r"^[a-z0-9-]+$";
const PUBLISHED_VERSION: &str = r"^(latest|\d+\.\d+\.\d+)$";

type EnvGetter = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub struct AgentTemplateRegistry {
    pub local_templates: LocalAgentTemplates,
    cache: Mutex<BTreeMap<String, Option<AgentTemplate>>>,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub trusted_publishers: Vec<String>,
    get_env: EnvGetter,
}

impl fmt::Debug for AgentTemplateRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentTemplateRegistry")
            .field("local_templates", &self.local_templates)
            .field("api_key", &self.api_key.as_ref().map(|_| "<set>"))
            .field("base_url", &self.base_url)
            .field("trusted_publishers", &self.trusted_publishers)
            .finish()
    }
}

impl Default for AgentTemplateRegistry {
    fn default() -> Self {
        Self::from_process_env()
    }
}

impl AgentTemplateRegistry {
    pub fn from_process_env() -> Self {
        let get_env: EnvGetter = Box::new(|key| std::env::var(key).ok());
        Self::new(
            get_env,
            None,
            None,
            None,
        )
    }

    pub fn new(
        get_env: EnvGetter,
        api_key: Option<String>,
        base_url: Option<String>,
        trusted_publishers: Option<Vec<String>>,
    ) -> Self {
        let env_trusted = get_env(TRUSTED_AGENT_PUBLISHERS_ENV_VAR);
        let trusted_publishers = resolve_trusted_agent_publishers(
            trusted_publishers.as_deref(),
            env_trusted.as_deref(),
        );
        Self {
            local_templates: LocalAgentTemplates::default(),
            cache: Mutex::new(BTreeMap::new()),
            api_key: api_key.or_else(|| get_env("CODEBUFF_API_KEY")),
            base_url: base_url.or_else(|| get_env("NEXT_PUBLIC_CODEBUFF_APP_URL")),
            trusted_publishers,
            get_env,
        }
    }

    pub fn with_local_templates(mut self, local_templates: LocalAgentTemplates) -> Self {
        self.local_templates = local_templates;
        self
    }

    /// Clear the database agent cache.
    pub fn clear_cache(&self) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.clear();
        }
    }

    fn cached(&self, key: &str) -> Option<Option<AgentTemplate>> {
        self.cache
            .lock()
            .ok()
            .and_then(|cache| cache.get(key).cloned())
    }

    fn cache_set(&self, key: &str, template: Option<AgentTemplate>) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(key.to_string(), template);
        }
    }

    fn resolved_base_url(&self) -> Option<String> {
        self.base_url
            .clone()
            .filter(|value| !value.is_empty())
            .or_else(|| (self.get_env)("NEXT_PUBLIC_CODEBUFF_APP_URL").filter(|v| !v.is_empty()))
    }

    fn resolved_api_key(&self) -> Option<String> {
        self.api_key
            .clone()
            .filter(|value| !value.is_empty())
            .or_else(|| (self.get_env)("CODEBUFF_API_KEY").filter(|v| !v.is_empty()))
    }

    /// Look up an agent template: local templates, then the database cache,
    /// then the remote registry.
    pub fn get_agent_template(
        &self,
        agent_id: &str,
    ) -> Result<Option<AgentTemplate>, UntrustedAgentPublisherError> {
        let normalized = normalize_agent_id_for_lookup(agent_id);

        if let Some(template) = self.local_templates.get(agent_id) {
            return Ok(Some(template.clone()));
        }
        if normalized != agent_id
            && let Some(template) = self.local_templates.get(&normalized)
        {
            return Ok(Some(template.clone()));
        }

        if let Some(cached) = self.cached(agent_id) {
            return Ok(cached);
        }
        if normalized != agent_id
            && let Some(cached) = self.cached(&normalized)
        {
            return Ok(cached);
        }

        let parsed = parse_published_agent_id(&normalized);
        let Some(parsed) = parsed else {
            let codebuff_parsed = parse_published_agent_id(&format!("{DEFAULT_ORG_PREFIX}{normalized}"));
            if let Some(codebuff_parsed) = codebuff_parsed {
                let db_agent = self.fetch_agent_from_database(
                    &codebuff_parsed.publisher_id,
                    &codebuff_parsed.agent_id,
                    codebuff_parsed.version.as_deref(),
                )?;
                if let Some(db_agent) = db_agent {
                    self.cache_set(db_agent.id(), Some(db_agent.clone()));
                    return Ok(Some(db_agent));
                }
            }
            return Ok(None);
        };

        let db_agent = self.fetch_agent_from_database(
            &parsed.publisher_id,
            &parsed.agent_id,
            parsed.version.as_deref(),
        )?;
        if let Some(db_agent) = &db_agent
            && parsed.version.as_deref().is_some_and(|version| version != "latest")
        {
            self.cache_set(db_agent.id(), Some(db_agent.clone()));
        }
        Ok(db_agent)
    }

    fn is_retryable_status(status: u16) -> bool {
        matches!(status, 429 | 500 | 502 | 503 | 504)
    }

    /// Fetch a template from the public agent registry. Malformed IDs and
    /// failed requests read as not found; an untrusted executable template
    /// returns the trust error.
    pub fn fetch_agent_from_database(
        &self,
        publisher_id: &str,
        agent_id: &str,
        version: Option<&str>,
    ) -> Result<Option<AgentTemplate>, UntrustedAgentPublisherError> {
        let requested_version = version.unwrap_or("latest");
        let segment = Regex::new(PUBLISHED_ID_SEGMENT).expect("valid regex");
        let version_pattern = Regex::new(PUBLISHED_VERSION).expect("valid regex");
        if !segment.is_match(publisher_id)
            || !segment.is_match(agent_id)
            || !version_pattern.is_match(requested_version)
        {
            return Ok(None);
        }
        let Some(base_url) = self.resolved_base_url() else {
            return Ok(None);
        };
        let api_key = self.resolved_api_key().unwrap_or_default();
        let url = format!(
            "{}/api/v1/agents/{publisher_id}/{agent_id}/{requested_version}",
            base_url.trim_end_matches('/')
        );

        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(REQUEST_TIMEOUT)
            .timeout_read(REQUEST_TIMEOUT)
            .timeout_write(REQUEST_TIMEOUT)
            .build();

        let mut backoff = RETRY_BACKOFF_BASE_MS;
        let mut json: Option<Value> = None;
        for attempt in 0..=MAX_RETRIES {
            let result = agent
                .get(&url)
                .set("Authorization", &format!("Bearer {api_key}"))
                .set(AGENT_TRUST_GATE_HEADER, AGENT_TRUST_GATE_HEADER_VALUE)
                .call();
            let retry = match result {
                Ok(response) => {
                    let status = response.status();
                    if (200..300).contains(&status) {
                        let mut body = String::new();
                        if response.into_reader().read_to_string(&mut body).is_ok() {
                            json = serde_json::from_str::<Value>(&body).ok();
                        }
                        false
                    } else if Self::is_retryable_status(status) && attempt < MAX_RETRIES {
                        true
                    } else {
                        return Ok(None);
                    }
                }
                Err(ureq::Error::Status(status, _)) => {
                    if Self::is_retryable_status(status) && attempt < MAX_RETRIES {
                        true
                    } else {
                        return Ok(None);
                    }
                }
                Err(ureq::Error::Transport(_)) => attempt < MAX_RETRIES,
            };
            if !retry {
                break;
            }
            std::thread::sleep(Duration::from_millis(backoff));
            backoff = (backoff * 2).min(RETRY_BACKOFF_MAX_MS);
        }
        let Some(Value::Object(response)) = json else {
            return Ok(None);
        };
        let Some(template_version) = response.get("version").and_then(Value::as_str) else {
            return Ok(None);
        };
        let Some(mut raw) = response.get("data").cloned() else {
            return Ok(None);
        };
        if !raw.is_object() {
            return Ok(None);
        }
        // Validate the raw template with the requested agent id.
        raw["id"] = Value::String(agent_id.to_string());
        if !Self::valid_template_shape(&raw) {
            return Ok(None);
        }
        let trust_error = check_remote_agent_template_trust(
            &raw,
            publisher_id,
            agent_id,
            template_version,
            &self.trusted_publishers,
        );
        if let Some(error) = trust_error {
            return Err(error);
        }
        raw["id"] = Value::String(format!(
            "{publisher_id}/{agent_id}@{template_version}"
        ));
        Ok(Some(AgentTemplate::new(raw)))
    }

    /// Basic structural checks that the database template schema enforces.
    fn valid_template_shape(raw: &Value) -> bool {
        let Some(object) = raw.as_object() else {
            return false;
        };
        let string_field = |key: &str| object.get(key).is_some_and(Value::is_string);
        if !string_field("displayName") {
            return false;
        }
        if !string_field("model") {
            return false;
        }
        if let Some(tool_names) = object.get("toolNames")
            && !tool_names.is_array()
        {
            return false;
        }
        if let Some(spawnable) = object.get("spawnableAgents")
            && !spawnable.is_array()
        {
            return false;
        }
        if let Some(output_mode) = object.get("outputMode") {
            let valid = matches!(
                output_mode.as_str(),
                Some("last_message" | "all_messages" | "structured_output")
            );
            if !valid {
                return false;
            }
        }
        !(object.contains_key("outputSchema")
            && object.get("outputMode").and_then(Value::as_str) != Some("structured_output"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_registry(local: Vec<(&str, Value)>) -> AgentTemplateRegistry {
        let mut templates = LocalAgentTemplates::new();
        for (id, raw) in local {
            templates.insert(id, AgentTemplate::new(raw));
        }
        AgentTemplateRegistry::new(
            Box::new(|_| None),
            None,
            None,
            Some(Vec::new()),
        )
        .with_local_templates(templates)
    }

    #[test]
    fn local_templates_resolve_by_exact_and_normalized_id() {
        let registry = test_registry(vec![(
            "file-picker",
            json!({"id": "file-picker", "displayName": "File Picker"}),
        )]);
        let exact = registry.get_agent_template("file-picker").unwrap().unwrap();
        assert_eq!(exact.id(), "file-picker");
        let normalized = registry.get_agent_template("file_picker").unwrap().unwrap();
        assert_eq!(normalized.id(), "file-picker");
        assert!(registry.get_agent_template("missing").unwrap().is_none());
    }

    #[test]
    fn registry_rejects_malformed_or_missing_templates() {
        let registry = test_registry(vec![]);
        let malformed = registry
            .fetch_agent_from_database("../evil", "x", Some("latest"))
            .unwrap();
        assert!(malformed.is_none());
        let bad_version = registry
            .fetch_agent_from_database("codebuff", "x", Some("1.0"))
            .unwrap();
        assert!(bad_version.is_none());
        let shape_ok = AgentTemplateRegistry::valid_template_shape(&json!({
            "id": "a", "displayName": "A", "model": "m"
        }));
        assert!(shape_ok);
        assert!(!AgentTemplateRegistry::valid_template_shape(&json!({
            "id": "a", "model": "m"
        })));
        assert!(!AgentTemplateRegistry::valid_template_shape(&json!({
            "id": "a", "displayName": "A", "model": "m", "outputSchema": {}
        })));
        assert!(AgentTemplateRegistry::valid_template_shape(&json!({
            "id": "a", "displayName": "A", "model": "m",
            "outputMode": "structured_output", "outputSchema": {}
        })));
    }
}
