//! Native tool call execution: parse, gate, pre-validate, emit events, run the
//! handler, and bound the result. Ported from
//! `packages/agent-runtime/src/tools/tool-executor.ts`.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::agent_state::{AgentState, ToolMessage};
use crate::agent_template::AgentTemplate;
use crate::compact_id::generate_compact_id;
use crate::format_value::format_value_for_error;
use crate::json_schema::validate;
use crate::prompt_format::{get_agent_short_name, get_agent_tool_name};
use crate::token_counter::bound_tool_result;

pub use super::gravity_index_cta::resolve_gravity_index_link as resolve_gravity_link;

use super::call::{
    RawToolCall, ToolCall, ToolCallError, parse_raw_tool_call, unavailable_tool_message,
};
use super::gravity_index_cta::resolve_gravity_index_link;
use super::spawn_agent_utils::{get_matching_spawn, root_only_spawn_refusal};
use super::web::WebToolContext;
use super::{ToolError, ToolExecutor, ToolOutputPart, all_tool_definitions};

/// Events an execution sends to the response stream.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolEvent {
    ToolCall {
        tool_call_id: String,
        tool_name: String,
        input: Value,
        agent_id: String,
        parent_agent_id: Option<String>,
        include_tool_call: bool,
    },
    ToolResult {
        tool_call_id: String,
        tool_name: String,
        output: Vec<ToolOutputPart>,
    },
    Error(String),
}

/// What one execution produced. Refused or invalid calls leave both fields
/// empty, like the reference.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolExecutionOutcome {
    pub tool_call: Option<ToolCall>,
    pub tool_result: Option<ToolMessage>,
    /// The result as it enters the model history, after tool-output capping
    /// and the model context boundary.
    pub history_result: Option<Value>,
}

impl ToolExecutionOutcome {
    fn empty() -> Self {
        Self {
            tool_call: None,
            tool_result: None,
            history_result: None,
        }
    }
}

fn tool_schemas() -> BTreeMap<String, Value> {
    all_tool_definitions()
        .into_iter()
        .map(|tool| (tool.name, tool.parameters))
        .collect()
}

/// Validate a native tool's input against its JSON Schema. Returns the input
/// unchanged when valid, or the pretty JSON issue list.
pub fn validate_native_tool_input(tool_name: &str, input: &Value) -> Result<Value, String> {
    let schemas = tool_schemas();
    let Some(schema) = schemas.get(tool_name) else {
        return Ok(input.clone());
    };
    let issues = validate(schema, input);
    if issues.is_empty() {
        Ok(input.clone())
    } else {
        Err(serde_json::to_string_pretty(&issues).unwrap_or_default())
    }
}

fn parts_to_values(parts: &[ToolOutputPart]) -> Vec<Value> {
    parts
        .iter()
        .map(|part| match part {
            ToolOutputPart::Json(value) => json!({"type": "json", "value": value}),
            ToolOutputPart::Media { data, media_type } => {
                json!({"type": "media", "data": data, "mediaType": media_type})
            }
        })
        .collect()
}

/// A spawned-agent entry that passed pre-validation.
#[derive(Debug, Clone, PartialEq)]
pub enum SpawnPrevalidation {
    AllValid(Vec<Value>),
    AllInvalid(String),
    SomeInvalid {
        valid: Vec<Value>,
        message: String,
    },
}

/// Check each `spawn_agents` entry against the parent's spawnable list and the
/// agent registry before the call streams to the client.
pub async fn prevalidate_spawn_agents_input(
    executor: &ToolExecutor,
    parent_template: &AgentTemplate,
    agents: &[Value],
) -> SpawnPrevalidation {
    let is_base_agent = ["base", "base-free", "base-max", "base-experimental"]
        .contains(&parent_template.id());
    let spawnable = parent_template.spawnable_agents();
    let mut valid = Vec::new();
    let mut errors = Vec::new();
    for agent in agents {
        let Some(object) = agent.as_object() else {
            errors.push("Invalid agent entry".to_string());
            continue;
        };
        let Some(agent_type_str) = object
            .get("agent_type")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
        else {
            errors.push("Agent entry missing agent_type".to_string());
            continue;
        };
        if super::NATIVE_TOOL_NAMES.contains(&agent_type_str) {
            errors.push(format!(
                "\"{agent_type_str}\" is a tool, not an agent. Call it directly as a tool instead of wrapping it in spawn_agents."
            ));
            continue;
        }
        let mut agent_id_to_load = agent_type_str.to_string();
        if !is_base_agent {
            let Some(matching_spawn) = get_matching_spawn(&spawnable, agent_type_str) else {
                errors.push(format!("Agent \"{agent_type_str}\" is not available to spawn"));
                continue;
            };
            agent_id_to_load = matching_spawn;
        }
        match executor.agent_registry.get_agent_template(&agent_id_to_load).await {
            Ok(Some(_)) => valid.push(agent.clone()),
            Ok(None) => errors.push(format!("Agent \"{agent_type_str}\" does not exist")),
            Err(_) => errors.push(format!("Agent \"{agent_type_str}\" could not be loaded")),
        }
    }
    if errors.is_empty() {
        SpawnPrevalidation::AllValid(valid)
    } else if valid.is_empty() {
        SpawnPrevalidation::AllInvalid(format!(
            "Failed to spawn agents: {}",
            errors.join("; ")
        ))
    } else {
        SpawnPrevalidation::SomeInvalid {
            valid,
            message: format!(
                "Some agents could not be spawned: {}. Proceeding with valid agents only.",
                errors.join("; ")
            ),
        }
    }
}

/// Checks if a tool name matches a spawnable agent and returns the
/// `spawn_agents` input to use instead.
pub fn try_transform_agent_tool_call(
    tool_name: &str,
    input: &Value,
    spawnable_agents: &[String],
) -> Option<(String, Value)> {
    let full_agent_type = spawnable_agents.iter().find(|agent_type| {
        get_agent_tool_name(agent_type) == tool_name
            || get_agent_short_name(agent_type) == tool_name
    })?;
    let mut agent_entry = Map::new();
    agent_entry.insert(
        "agent_type".to_string(),
        Value::String(full_agent_type.clone()),
    );
    if let Some(prompt) = input.get("prompt").and_then(Value::as_str) {
        agent_entry.insert("prompt".to_string(), Value::String(prompt.to_string()));
    }
    if let Some(params) = input.get("params").filter(|params| params.is_object()) {
        agent_entry.insert("params".to_string(), params.clone());
    }
    Some((
        "spawn_agents".to_string(),
        json!({"agents": [Value::Object(agent_entry)]}),
    ))
}

/// One tool call to run.
pub struct ExecuteToolCallRequest<'a> {
    pub tool_name: &'a str,
    pub tool_call_id: Option<&'a str>,
    pub input: &'a Value,
    pub exclude_tool_from_message_history: bool,
    /// The names of the tools this agent currently has.
    pub agent_tool_names: &'a [String],
    /// Only the run's root agent may spawn.
    pub root_only_spawning: bool,
    /// Model context budget for the result, when known.
    pub context_budget: Option<usize>,
}

/// Parse, gate, run, and bound one native tool call. Events go to `on_event`.
pub async fn execute_tool_call(
    executor: &ToolExecutor,
    state: &mut AgentState,
    web: &WebToolContext,
    request: ExecuteToolCallRequest<'_>,
    on_event: &mut dyn FnMut(ToolEvent),
) -> ToolExecutionOutcome {
    let tool_name = request.tool_name;
    let tool_call_id = request
        .tool_call_id
        .map(str::to_string)
        .unwrap_or_else(|| generate_compact_id(None));

    let parsed = parse_raw_tool_call(
        RawToolCall {
            tool_name: tool_name.to_string(),
            tool_call_id: tool_call_id.clone(),
            input: request.input.clone(),
        },
        Some(&validate_native_tool_input),
    );

    let spawn_refused = matches!(
        (&parsed, tool_name),
        (Ok(call), "spawn_agents" | "spawn_agent_inline")
            if root_only_spawn_refusal(
                request.root_only_spawning,
                state,
                tool_name,
                call.input.get("agent_type"),
            )
            .is_some()
    );

    if let Ok(call) = &parsed
        && !request
            .agent_tool_names
            .iter()
            .any(|name| name == &call.tool_name)
        && !spawn_refused
    {
        on_event(ToolEvent::Error(unavailable_tool_message(tool_name)));
        return ToolExecutionOutcome::empty();
    }

    let call = match parsed {
        Ok(call) => call,
        Err(ToolCallError { truncated: true, error, .. }) => {
            on_event(ToolEvent::Error(error));
            return ToolExecutionOutcome::empty();
        }
        Err(ToolCallError { error, .. }) => {
            on_event(ToolEvent::Error(format!(
                "{error}\n\nOriginal tool call input:\n{}",
                format_value_for_error(Some(request.input), 500)
            )));
            return ToolExecutionOutcome::empty();
        }
    };

    let mut effective_input = call.input.clone();
    if tool_name == "spawn_agents"
        && !spawn_refused
        && let Some(agents) = effective_input.get("agents").and_then(Value::as_array).cloned()
    {
        let template = current_template(executor, state, request.agent_tool_names).await;
        if let Some(template) = template {
            match prevalidate_spawn_agents_input(executor, &template, &agents).await {
                SpawnPrevalidation::AllValid(_) => {}
                SpawnPrevalidation::AllInvalid(message) => {
                    on_event(ToolEvent::Error(message));
                    return ToolExecutionOutcome::empty();
                }
                SpawnPrevalidation::SomeInvalid { valid, message } => {
                    on_event(ToolEvent::Error(message));
                    effective_input["agents"] = Value::Array(valid);
                }
            }
        }
    }

    // render_ui is consumed from the streamed tool-call input, so a trusted
    // gravity_index reference is resolved before any client sees the call.
    if tool_name == "render_ui"
        && let Some(link) = effective_input
            .get("widget")
            .and_then(|widget| widget.get("link"))
            .cloned()
        && !link.is_string()
    {
        match resolve_gravity_index_link(&link, &state.message_history) {
            Ok(resolved) => {
                let Some(widget) = effective_input
                    .get_mut("widget")
                    .and_then(Value::as_object_mut)
                else {
                    on_event(ToolEvent::Error(
                        "Invalid Gravity button reference: widget must be an object.".to_string(),
                    ));
                    return ToolExecutionOutcome::empty();
                };
                widget.insert("link".to_string(), Value::String(resolved.url));
                if let Some(search_id) = link.get("search_id").cloned() {
                    widget.insert("gravity_search_id".to_string(), search_id);
                }
                if let Some(service) = resolved.service {
                    let mut service_object = Map::new();
                    service_object.insert("name".to_string(), Value::String(service.name));
                    if let Some(description) = service.description {
                        service_object.insert(
                            "description".to_string(),
                            Value::String(description),
                        );
                    }
                    widget.insert(
                        "gravity_service".to_string(),
                        Value::Object(service_object),
                    );
                }
            }
            Err(error) => {
                on_event(ToolEvent::Error(format!(
                    "Invalid Gravity button reference: {error}"
                )));
                return ToolExecutionOutcome::empty();
            }
        }
    }

    on_event(ToolEvent::ToolCall {
        tool_call_id: tool_call_id.clone(),
        tool_name: tool_name.to_string(),
        input: effective_input.clone(),
        agent_id: state.agent_id.clone(),
        parent_agent_id: state.parent_id.clone(),
        include_tool_call: !request.exclude_tool_from_message_history,
    });

    let final_call = ToolCall {
        tool_name: tool_name.to_string(),
        tool_call_id: tool_call_id.clone(),
        input: effective_input,
    };

    let parts = executor
        .execute_with_context(
            state,
            tool_name,
            &final_call.input,
            request.agent_tool_names,
            web,
        )
        .await;
    on_event(ToolEvent::ToolResult {
        tool_call_id: tool_call_id.clone(),
        tool_name: tool_name.to_string(),
        output: parts.clone(),
    });

    let tool_result = ToolMessage {
        tool_name: tool_name.to_string(),
        tool_call_id: tool_call_id.clone(),
        content: parts_to_values(&parts),
    };

    let history_result = if request.exclude_tool_from_message_history {
        None
    } else {
        let capped = state.cap_tool_result(&tool_result, request.agent_tool_names);
        let capped_value = capped.to_history_message();
        match request.context_budget {
            Some(budget) => match bound_tool_result(&capped_value, budget) {
                Ok(value) => Some(value),
                Err(_) => Some(capped_value),
            },
            None => Some(capped_value),
        }
    };

    ToolExecutionOutcome {
        tool_call: Some(final_call),
        tool_result: Some(tool_result),
        history_result,
    }
}

/// The template used for spawn pre-validation, found by its id when present.
async fn current_template(
    executor: &ToolExecutor,
    state: &AgentState,
    _tool_names: &[String],
) -> Option<AgentTemplate> {
    let agent_type = state.agent_type.as_deref()?;
    executor.agent_registry.get_agent_template(agent_type).await
        .ok()
        .flatten()
}

#[allow(dead_code)]
fn _error_marker(_: ToolError) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_template::LocalAgentTemplates;
    use crate::tools::ToolExecutor;
    use serde_json::json;

    fn executor_with_agents() -> ToolExecutor {
        let mut templates = LocalAgentTemplates::new();
        templates.insert(
            "file-picker",
            AgentTemplate::new(json!({
                "id": "file-picker",
                "displayName": "File Picker",
                "model": "m",
                "toolNames": ["read_files"],
                "spawnableAgents": [],
                "includeMessageHistory": false,
                "outputMode": "last_message"
            })),
        );
        let registry = crate::agent_registry::AgentTemplateRegistry::new(
            Box::new(|_| None),
            None,
            None,
            None,
        )
        .with_local_templates(templates);
        ToolExecutor::new(".").with_agent_registry(registry)
    }

    #[test]
    fn direct_agent_alias_transforms_to_spawn_agents() {
        let input = json!({"prompt": "Find auth files", "params": {"q": 1}});
        let (name, transformed) =
            try_transform_agent_tool_call("file_picker", &input, &["file-picker".to_string()])
                .expect("transform");
        assert_eq!(name, "spawn_agents");
        assert_eq!(
            transformed,
            json!({"agents": [{"agent_type": "file-picker", "prompt": "Find auth files", "params": {"q": 1}}]})
        );
        assert!(try_transform_agent_tool_call("other", &input, &["file-picker".to_string()]).is_none());
    }

    #[tokio::test]
    async fn spawn_prevalidation_splits_valid_and_invalid_entries() {
        let executor = executor_with_agents();
        let base = AgentTemplate::new(json!({"id": "base"}));
        let result = prevalidate_spawn_agents_input(
            &executor,
            &base,
            &[
                json!({"agent_type": "file-picker"}),
                json!({"agent_type": "missing"}),
                json!({"agent_type": "read_files"}),
                json!({"prompt": "no type"}),
            ],
        )
        .await;
        let SpawnPrevalidation::SomeInvalid { valid, message } = result else {
            panic!("expected partial validation");
        };
        assert_eq!(valid.len(), 1);
        assert!(message.starts_with("Some agents could not be spawned: "));
        assert!(message.contains("is a tool, not an agent"));
        assert!(message.contains("does not exist"));
        assert!(message.contains("missing agent_type"));

        let none_valid = prevalidate_spawn_agents_input(
            &executor,
            &base,
            &[json!({"agent_type": "missing"})],
        )
        .await;
        assert!(matches!(none_valid, SpawnPrevalidation::AllInvalid(_)));
    }

    #[test]
    fn missing_replacement_fields_are_summarized_in_errors() {
        let issues = vec![json!({
            "code": "invalid_type",
            "expected": "string",
            "path": ["replacements", 0, "newString"],
            "message": "Invalid input: expected string, received undefined"
        })];
        let summary = super::super::call::summarize_missing_replacement_fields(
            "str_replace",
            &issues,
        )
        .expect("summary");
        assert!(summary.contains("- replacements[0].newString"));
        assert!(summary.contains("set \"newString\": \"\""));
    }

    #[tokio::test]
    async fn execution_refuses_tools_the_agent_does_not_have() {
        let executor = executor_with_agents();
        let mut state = AgentState::new("agent-1");
        let web = WebToolContext::disabled();
        let mut events = Vec::new();
        let names = vec!["read_files".to_string()];
        let outcome = execute_tool_call(
            &executor,
            &mut state,
            &web,
            ExecuteToolCallRequest {
                tool_name: "glob",
                tool_call_id: Some("c1"),
                input: &json!({"pattern": "*.rs"}),
                exclude_tool_from_message_history: false,
                agent_tool_names: &names,
                root_only_spawning: false,
                context_budget: None,
            },
            &mut |event| events.push(event),
        )
        .await;
        assert!(outcome.tool_call.is_none());
        assert!(events.iter().any(|event| matches!(event, ToolEvent::Error(message) if message.contains("not currently available"))));
    }
}
