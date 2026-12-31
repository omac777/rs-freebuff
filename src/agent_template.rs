//! Agent templates and the local/remote registry, ported from
//! `common/src/types/agent-template.ts` and
//! `packages/agent-runtime/src/templates/agent-registry.ts`.

use std::collections::BTreeMap;

use serde_json::Value;

pub const DEFAULT_ORCHESTRATOR_ID: &str = "base";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    LastMessage,
    AllMessages,
    StructuredOutput,
}

impl OutputMode {
    pub fn parse(value: Option<&str>) -> Option<Self> {
        match value {
            Some("last_message") | None => Some(Self::LastMessage),
            Some("all_messages") => Some(Self::AllMessages),
            Some("structured_output") => Some(Self::StructuredOutput),
            Some(_) => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::LastMessage => "last_message",
            Self::AllMessages => "all_messages",
            Self::StructuredOutput => "structured_output",
        }
    }
}

/// An agent template, kept as its JSON shape so remote and local templates
/// share one representation. Field accessors mirror the TypeScript type.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentTemplate {
    pub raw: Value,
}

impl AgentTemplate {
    pub fn new(raw: Value) -> Self {
        Self { raw }
    }

    fn string(&self, key: &str) -> Option<&str> {
        self.raw.get(key).and_then(Value::as_str)
    }

    fn bool_or_false(&self, key: &str) -> bool {
        self.raw.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    fn string_list(&self, key: &str) -> Vec<String> {
        self.raw
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn id(&self) -> &str {
        self.string("id").unwrap_or("")
    }

    pub fn display_name(&self) -> Option<&str> {
        self.string("displayName")
    }

    pub fn model(&self) -> Option<&str> {
        self.string("model")
    }

    pub fn tool_names(&self) -> Vec<String> {
        self.string_list("toolNames")
    }

    pub fn spawnable_agents(&self) -> Vec<String> {
        self.string_list("spawnableAgents")
    }

    pub fn spawner_prompt(&self) -> Option<&str> {
        self.string("spawnerPrompt")
    }

    pub fn system_prompt(&self) -> &str {
        self.string("systemPrompt").unwrap_or("")
    }

    pub fn instructions_prompt(&self) -> &str {
        self.string("instructionsPrompt").unwrap_or("")
    }

    pub fn step_prompt(&self) -> &str {
        self.string("stepPrompt").unwrap_or("")
    }

    pub fn include_message_history(&self) -> bool {
        self.bool_or_false("includeMessageHistory")
    }

    pub fn inherit_parent_system_prompt(&self) -> bool {
        self.bool_or_false("inheritParentSystemPrompt")
    }

    pub fn windowed_file_reads(&self) -> Option<bool> {
        self.raw.get("windowedFileReads").and_then(Value::as_bool)
    }

    pub fn output_mode(&self) -> Option<OutputMode> {
        OutputMode::parse(self.string("outputMode"))
    }

    pub fn output_schema(&self) -> Option<&Value> {
        self.raw.get("outputSchema").filter(|value| !value.is_null())
    }

    /// The prompt input schema as JSON Schema, if the template declares one.
    pub fn input_schema_prompt(&self) -> Option<&Value> {
        self.raw
            .get("inputSchema")
            .and_then(|schema| schema.get("prompt"))
            .filter(|value| !value.is_null())
    }

    /// The params input schema as JSON Schema, if the template declares one.
    pub fn input_schema_params(&self) -> Option<&Value> {
        self.raw
            .get("inputSchema")
            .and_then(|schema| schema.get("params"))
            .filter(|value| !value.is_null())
    }

    pub fn has_input_schema(&self) -> bool {
        self.raw
            .get("inputSchema")
            .is_some_and(|schema| schema.is_object())
    }

    pub fn mcp_server_names(&self) -> Vec<String> {
        self.raw
            .get("mcpServers")
            .and_then(Value::as_object)
            .map(|servers| servers.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Executable generator source, when the template came from a string.
    pub fn handle_steps(&self) -> Option<&str> {
        self.string("handleSteps")
    }

    pub fn spawnable_agents_in_system_prompt(&self) -> bool {
        self.bool_or_false("spawnableAgentsInSystemPrompt")
    }

    pub fn max_output_tokens(&self) -> Option<u64> {
        self.raw.get("maxOutputTokens").and_then(Value::as_u64)
    }

    pub fn reasoning_options(&self) -> Option<Value> {
        self.raw
            .get("reasoningOptions")
            .filter(|value| !value.is_null())
            .cloned()
    }

    pub fn provider_options(&self) -> Option<Value> {
        self.raw
            .get("providerOptions")
            .filter(|value| !value.is_null())
            .cloned()
    }

    pub fn compact_context_max_length(&self) -> Option<usize> {
        self.raw
            .get("compactContext")
            .and_then(|compact| compact.get("maxContextLength"))
            .and_then(Value::as_u64)
            .map(|value| value as usize)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalAgentTemplates {
    pub templates: BTreeMap<String, AgentTemplate>,
}

impl LocalAgentTemplates {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key: impl Into<String>, template: AgentTemplate) {
        self.templates.insert(key.into(), template);
    }

    pub fn get(&self, key: &str) -> Option<&AgentTemplate> {
        self.templates.get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn template_accessors_read_json_fields() {
        let template = AgentTemplate::new(json!({
            "id": "file-picker",
            "displayName": "File Picker",
            "model": "m",
            "toolNames": ["read_files", "write_file"],
            "spawnableAgents": [],
            "includeMessageHistory": true,
            "outputMode": "structured_output",
            "outputSchema": {"type": "object"},
            "inputSchema": {"prompt": {"type": "string"}, "params": {"type": "object"}},
            "mcpServers": {"a": {}},
            "compactContext": {"maxContextLength": 1000}
        }));
        assert_eq!(template.id(), "file-picker");
        assert_eq!(template.display_name(), Some("File Picker"));
        assert_eq!(template.tool_names(), vec!["read_files", "write_file"]);
        assert!(template.include_message_history());
        assert_eq!(template.output_mode(), Some(OutputMode::StructuredOutput));
        assert!(template.output_schema().is_some());
        assert_eq!(template.input_schema_prompt(), Some(&json!({"type": "string"})));
        assert!(template.input_schema_params().is_some());
        assert_eq!(template.mcp_server_names(), vec!["a"]);
        assert_eq!(template.compact_context_max_length(), Some(1000));
        assert_eq!(template.handle_steps(), None);
    }

    #[test]
    fn output_mode_defaults_to_last_message_and_rejects_unknown() {
        assert_eq!(OutputMode::parse(None), Some(OutputMode::LastMessage));
        assert_eq!(OutputMode::parse(Some("all_messages")), Some(OutputMode::AllMessages));
        assert_eq!(OutputMode::parse(Some("other")), None);
    }
}
