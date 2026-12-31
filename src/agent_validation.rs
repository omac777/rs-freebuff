//! Dynamic agent template validation, ported from
//! `common/src/templates/agent-validation.ts`. The zod schema checks are done
//! here with plain JSON checks; valid templates come out with the same
//! defaults as the reference.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::agent_template::AgentTemplate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicAgentValidationError {
    pub file_path: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct ValidateAgentsResult {
    pub templates: BTreeMap<String, AgentTemplate>,
    pub validation_errors: Vec<DynamicAgentValidationError>,
}

/// Collect agent ids and spawnable ids from raw templates without validation.
pub fn collect_agent_ids(
    agent_templates: &BTreeMap<String, Value>,
) -> (Vec<String>, Vec<String>) {
    let mut agent_ids = Vec::new();
    let mut spawnable_agent_ids = Vec::new();
    for content in agent_templates.values() {
        if let Some(id) = content.get("id").and_then(Value::as_str) {
            agent_ids.push(id.to_string());
        }
        if let Some(spawnable) = content.get("spawnableAgents").and_then(Value::as_array) {
            spawnable_agent_ids.extend(
                spawnable
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string),
            );
        }
    }
    (agent_ids, spawnable_agent_ids)
}

fn agent_context(value: &Value, file_path: &str) -> String {
    match value.get("id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => {
            let display_name = value
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty());
            match display_name {
                Some(name) => format!("Agent \"{id}\" ({name})"),
                None => format!("Agent \"{id}\""),
            }
        }
        _ => format!("Agent in {file_path}"),
    }
}

fn is_string_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

fn check_prompt_schema(schema: &Value, field: &str) -> Result<(), String> {
    let Some(object) = schema.as_object() else {
        return Err(format!(
            "Invalid inputSchema.{field}: Schema must be a valid non-empty JSON schema object."
        ));
    };
    if object.is_empty() {
        return Err(format!(
            "Invalid inputSchema.{field}: Schema must be a valid non-empty JSON schema object."
        ));
    }
    // The prompt schema must accept a string or undefined.
    if let Some(schema_type) = object.get("type") {
        let accepts_string = match schema_type {
            Value::String(kind) => kind == "string",
            Value::Array(kinds) => kinds.iter().any(|kind| kind.as_str() == Some("string")),
            _ => false,
        };
        if !accepts_string {
            return Err(format!(
                "Invalid inputSchema.{field}: Schema must allow string or undefined values. Please ensure your JSON schema accepts string types."
            ));
        }
    }
    Ok(())
}

/// Validate one template and apply the reference defaults.
pub fn validate_single_agent(template: &Value, file_path: &str) -> Result<AgentTemplate, String> {
    let context = agent_context(template, file_path);
    let schema_error = |detail: &str| format!("{context}: Schema validation failed: {detail}");

    let Some(object) = template.as_object() else {
        return Err(schema_error("Agent template must be an object"));
    };

    match object.get("id") {
        Some(Value::String(id)) if !id.is_empty() => {}
        Some(_) => return Err(schema_error("id: Expected a non-empty string")),
        None => return Err(schema_error("id: Required")),
    }
    match object.get("model") {
        Some(Value::String(model)) if !model.is_empty() => {}
        Some(_) => return Err(schema_error("model: Expected a non-empty string")),
        None => return Err(schema_error("model: Required")),
    }
    if let Some(display_name) = object.get("displayName")
        && !display_name.is_string()
    {
        return Err(schema_error("displayName: Expected string"));
    }
    for field in ["toolNames", "spawnableAgents"] {
        if let Some(value) = object.get(field)
            && !is_string_array(value)
        {
            return Err(schema_error(&format!("{field}: Expected array of strings")));
        }
    }
    for field in [
        "includeMessageHistory",
        "inheritParentSystemPrompt",
        "completionCheck",
        "spawnableAgentsInSystemPrompt",
        "windowedFileReads",
        "suppressCommitAttribution",
    ] {
        if let Some(value) = object.get(field)
            && !value.is_boolean()
        {
            return Err(schema_error(&format!("{field}: Expected boolean")));
        }
    }
    for field in [
        "spawnerPrompt",
        "systemPrompt",
        "instructionsPrompt",
        "stepPrompt",
    ] {
        if let Some(value) = object.get(field)
            && !value.is_string()
        {
            return Err(schema_error(&format!("{field}: Expected string")));
        }
    }
    if let Some(output_mode) = object.get("outputMode") {
        let valid = matches!(
            output_mode.as_str(),
            Some("last_message" | "all_messages" | "structured_output")
        );
        if !valid {
            return Err(schema_error(
                "outputMode: Expected 'last_message', 'all_messages', or 'structured_output'",
            ));
        }
    }
    if let Some(mcp_servers) = object.get("mcpServers")
        && !mcp_servers.is_object()
    {
        return Err(schema_error("mcpServers: Expected object"));
    }
    if let Some(compact_context) = object.get("compactContext")
        && !compact_context.is_boolean()
        && !compact_context.is_object()
    {
        return Err(schema_error("compactContext: Expected boolean or object"));
    }
    if let Some(handle_steps) = object.get("handleSteps")
        && !handle_steps.is_string()
    {
        return Err(schema_error("handleSteps: Expected string"));
    }
    if let Some(input_schema) = object.get("inputSchema") {
        let Some(input_object) = input_schema.as_object() else {
            return Err(schema_error("inputSchema: Expected object"));
        };
        if let Some(prompt) = input_object.get("prompt") {
            check_prompt_schema(prompt, "prompt").map_err(|error| format!("{context}: {error}"))?;
        }
        if let Some(params) = input_object.get("params") {
            check_prompt_schema(params, "params").map_err(|error| format!("{context}: {error}"))?;
        }
    }
    if let Some(output_schema) = object.get("outputSchema")
        && !output_schema.is_object()
    {
        return Err(schema_error("outputSchema: Expected object"));
    }
    if let Some(handle_steps) = object.get("handleSteps").and_then(Value::as_str)
        && !handle_steps.trim().starts_with("function*")
    {
        let found: String = handle_steps.chars().take(50).collect();
        return Err(format!(
            "{context}: handleSteps must be a generator function: \"function* (params) {{ ... }}\". Found: {found}..."
        ));
    }

    let mut normalized = object.clone();
    for (field, default) in [
        ("toolNames", json!([])),
        ("spawnableAgents", json!([])),
        ("mcpServers", json!({})),
        ("includeMessageHistory", json!(false)),
        ("inheritParentSystemPrompt", json!(false)),
        ("outputMode", json!("last_message")),
        ("systemPrompt", json!("")),
        ("instructionsPrompt", json!("")),
        ("stepPrompt", json!("")),
    ] {
        normalized
            .entry(field.to_string())
            .or_insert(default);
    }
    Ok(AgentTemplate::new(Value::Object(normalized)))
}

/// Validate and load all dynamic agent templates from `agent_templates`.
pub fn validate_agents(agent_templates: &BTreeMap<String, Value>) -> ValidateAgentsResult {
    let mut result = ValidateAgentsResult::default();
    for (file_path, content) in agent_templates {
        if content.is_null() {
            continue;
        }
        match validate_single_agent(content, file_path) {
            Ok(template) => {
                let id = template.id().to_string();
                if result.templates.contains_key(&id) {
                    let display_name = template.display_name();
                    let context = match display_name {
                        Some(name) if !name.is_empty() => {
                            format!("Agent \"{id}\" ({name})")
                        }
                        _ => format!("Agent \"{id}\""),
                    };
                    result.validation_errors.push(DynamicAgentValidationError {
                        file_path: file_path.clone(),
                        message: format!("{context}: Duplicate agent ID"),
                    });
                    continue;
                }
                result.templates.insert(id, template);
            }
            Err(message) => result.validation_errors.push(DynamicAgentValidationError {
                file_path: file_path.clone(),
                message,
            }),
        }
    }
    result
}

/// Assemble local agent templates from the project file context.
pub fn assemble_local_agent_templates(
    agent_templates: &BTreeMap<String, Value>,
) -> ValidateAgentsResult {
    if agent_templates.is_empty() {
        return ValidateAgentsResult::default();
    }
    validate_agents(agent_templates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_templates_get_defaults_and_duplicates_are_reported() {
        let mut raw = BTreeMap::new();
        raw.insert(
            "agents/a.json".to_string(),
            json!({"id": "a", "model": "m", "displayName": "A"}),
        );
        raw.insert(
            "agents/a2.json".to_string(),
            json!({"id": "a", "model": "m"}),
        );
        raw.insert(
            "agents/bad.json".to_string(),
            json!({"id": "b", "model": "m", "outputMode": "nope"}),
        );
        let result = validate_agents(&raw);
        assert_eq!(result.templates.len(), 1);
        let template = result.templates.get("a").unwrap();
        assert_eq!(template.raw["systemPrompt"], "");
        assert_eq!(template.raw["includeMessageHistory"], false);
        assert_eq!(template.raw["outputMode"], "last_message");
        assert_eq!(result.validation_errors.len(), 2);
        assert!(result.validation_errors[1]
            .message
            .contains("Duplicate agent ID"));
        assert!(result.validation_errors[0]
            .message
            .contains("Schema validation failed"));
    }

    #[test]
    fn handle_steps_must_be_a_generator() {
        let error = validate_single_agent(
            &json!({"id": "a", "model": "m", "handleSteps": "() => 1"}),
            "a.json",
        )
        .unwrap_err();
        assert!(error.contains("handleSteps must be a generator function"));
        assert!(validate_single_agent(
            &json!({"id": "a", "model": "m", "handleSteps": "function* (p) { yield {} }"}),
            "a.json"
        )
        .is_ok());
    }
}
