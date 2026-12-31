//! Build model stream request parameters from an agent template. Ported from
//! `packages/agent-runtime/src/prompt-agent-stream.ts`.

use serde_json::{Map, Value, json};

use crate::agent_stream::FunctionTool;
use crate::agent_template::{AgentTemplate, LocalAgentTemplates};

/// The parameters one model request runs with, matching
/// `PromptAiSdkStreamFn` inputs. Extra provider metadata and callbacks stay
/// with the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentStreamRequest {
    pub agent_id: Option<String>,
    pub api_key: String,
    pub client_session_id: String,
    pub cost_mode: Option<String>,
    pub extra_codebuff_metadata: Option<Map<String, Value>>,
    pub fingerprint_id: String,
    pub include_cache_control: Option<bool>,
    pub local_agent_templates: LocalAgentTemplates,
    pub max_output_tokens: Option<u64>,
    pub max_retries: u32,
    pub messages: Vec<Value>,
    pub model: String,
    pub provider_options: Map<String, Value>,
    pub agent_provider_options: Option<Value>,
    pub run_id: String,
    pub spawnable_agents: Vec<String>,
    pub tool_choice: Option<String>,
    pub tools: Vec<FunctionTool>,
    pub user_id: Option<String>,
    pub user_input_id: String,
    pub cache_debug_correlation: Option<String>,
}

/// The values a caller passes in; template fields fill the rest.
pub struct AgentStreamRequestInput<'a> {
    pub agent_id: Option<&'a str>,
    pub api_key: &'a str,
    pub client_session_id: &'a str,
    pub cost_mode: Option<&'a str>,
    pub extra_codebuff_metadata: Option<Map<String, Value>>,
    pub fingerprint_id: &'a str,
    pub include_cache_control: Option<bool>,
    pub local_agent_templates: LocalAgentTemplates,
    pub messages: Vec<Value>,
    pub run_id: &'a str,
    pub template: &'a AgentTemplate,
    pub tools: Vec<FunctionTool>,
    pub tool_choice: Option<&'a str>,
    pub max_output_tokens: Option<u64>,
    pub user_id: Option<&'a str>,
    pub user_input_id: &'a str,
    pub cache_debug_correlation: Option<&'a str>,
    pub provider_options: Option<Map<String, Value>>,
}

pub const DEFAULT_MAX_RETRIES: u32 = 3;

/// Build stream parameters from an agent template. The agent's own output cap
/// is a ceiling a caller can lower, never raise. The template's reasoning
/// options go into the `openrouter` and `codebuff` provider options, and its
/// provider routing options into `agentProviderOptions`.
pub fn get_agent_stream_from_template(input: AgentStreamRequestInput<'_>) -> AgentStreamRequest {
    let template = input.template;
    let model = template.model().unwrap_or_default().to_string();
    let template_max_output_tokens = template.max_output_tokens();
    let max_output_tokens = match (input.max_output_tokens, template_max_output_tokens) {
        (Some(caller), Some(template_cap)) => Some(caller.min(template_cap)),
        (Some(caller), None) => Some(caller),
        (None, template_cap) => template_cap,
    };

    let reasoning_options = template.reasoning_options();
    let mut provider_options = input.provider_options.unwrap_or_default();
    for provider in ["openrouter", "codebuff"] {
        let entry = provider_options
            .entry(provider.to_string())
            .or_insert_with(|| json!({}));
        if let Some(entry_object) = entry.as_object_mut() {
            entry_object.insert(
                "reasoning".to_string(),
                reasoning_options.clone().unwrap_or(Value::Null),
            );
        } else {
            let mut object = Map::new();
            object.insert(
                "reasoning".to_string(),
                reasoning_options.clone().unwrap_or(Value::Null),
            );
            *entry = Value::Object(object);
        }
    }

    AgentStreamRequest {
        agent_id: input.agent_id.map(str::to_string),
        api_key: input.api_key.to_string(),
        client_session_id: input.client_session_id.to_string(),
        cost_mode: input.cost_mode.map(str::to_string),
        extra_codebuff_metadata: input.extra_codebuff_metadata,
        fingerprint_id: input.fingerprint_id.to_string(),
        include_cache_control: input.include_cache_control,
        local_agent_templates: input.local_agent_templates,
        max_output_tokens,
        max_retries: DEFAULT_MAX_RETRIES,
        messages: input.messages,
        model,
        provider_options,
        agent_provider_options: template.provider_options(),
        run_id: input.run_id.to_string(),
        spawnable_agents: template.spawnable_agents(),
        tool_choice: input.tool_choice.map(str::to_string),
        tools: input.tools,
        user_id: input.user_id.map(str::to_string),
        user_input_id: input.user_input_id.to_string(),
        cache_debug_correlation: input.cache_debug_correlation.map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(max_output_tokens: Option<u64>) -> AgentTemplate {
        let mut raw = json!({
            "id": "base",
            "displayName": "Base",
            "model": "deepseek/v4",
            "toolNames": ["read_files"],
            "spawnableAgents": ["file-picker"],
            "includeMessageHistory": false,
            "outputMode": "last_message",
            "reasoningOptions": {"effort": "high"},
            "providerOptions": {"order": ["a"]}
        });
        if let Some(cap) = max_output_tokens {
            raw["maxOutputTokens"] = json!(cap);
        }
        AgentTemplate::new(raw)
    }

    fn build(
        template: &AgentTemplate,
        caller_max: Option<u64>,
        provider_options: Option<Map<String, Value>>,
    ) -> AgentStreamRequest {
        get_agent_stream_from_template(AgentStreamRequestInput {
            agent_id: Some("agent-1"),
            api_key: "key",
            client_session_id: "session-1",
            cost_mode: Some("normal"),
            extra_codebuff_metadata: None,
            fingerprint_id: "fp",
            include_cache_control: Some(true),
            local_agent_templates: LocalAgentTemplates::new(),
            messages: vec![json!({"role": "user", "content": "hi"})],
            run_id: "run-1",
            template,
            tools: vec![FunctionTool::new("read_files", "Read", json!({"type": "object"}))],
            tool_choice: Some("required"),
            max_output_tokens: caller_max,
            user_id: Some("user-1"),
            user_input_id: "input-1",
            cache_debug_correlation: None,
            provider_options,
        })
    }

    #[test]
    fn output_token_cap_is_a_ceiling_and_defaults_sensibly() {
        assert_eq!(build(&template(Some(1000)), Some(2000), None).max_output_tokens, Some(1000));
        assert_eq!(build(&template(Some(1000)), Some(400), None).max_output_tokens, Some(400));
        assert_eq!(build(&template(Some(1000)), None, None).max_output_tokens, Some(1000));
        assert_eq!(build(&template(None), Some(400), None).max_output_tokens, Some(400));
        assert_eq!(build(&template(None), None, None).max_output_tokens, None);
    }

    #[test]
    fn template_fields_reach_request_and_provider_options() {
        let request = build(&template(None), None, None);
        assert_eq!(request.model, "deepseek/v4");
        assert_eq!(request.max_retries, 3);
        assert_eq!(request.spawnable_agents, vec!["file-picker".to_string()]);
        assert_eq!(request.tool_choice.as_deref(), Some("required"));
        assert_eq!(request.provider_options["openrouter"]["reasoning"]["effort"], "high");
        assert_eq!(request.provider_options["codebuff"]["reasoning"]["effort"], "high");
        assert_eq!(request.agent_provider_options, Some(json!({"order": ["a"]})));

        let mut existing = Map::new();
        existing.insert("codebuff".to_string(), json!({"keep": true}));
        let merged = build(&template(None), None, Some(existing));
        assert_eq!(merged.provider_options["codebuff"]["keep"], true);
        assert_eq!(merged.provider_options["codebuff"]["reasoning"]["effort"], "high");
    }
}
