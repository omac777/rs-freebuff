//! Shared logic for spawning subagents, ported from
//! `packages/agent-runtime/src/tools/handlers/tool/spawn-agent-utils.ts`.
//! The async subagent execution itself lives with the agent loop.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::agent_id::{DEFAULT_ORG_PREFIX, normalize_agent_id_for_lookup, parse_agent_id};
use crate::agent_registry::AgentTemplateRegistry;
use crate::agent_state::{AgentState, Subgoal};
use crate::agent_template::AgentTemplate;
use crate::compact_id::generate_compact_id;
use crate::format_value::format_value_for_error;
use crate::json_schema::validate;
use crate::messages::drop_unanswered_tool_calls;

use super::{ToolError, NATIVE_TOOL_NAMES};

/// Default step cap for a subagent (`MAX_SUBAGENT_STEPS_DEFAULT`).
pub const MAX_SUBAGENT_STEPS_DEFAULT: u32 = 200;

pub const ROOT_ONLY_SPAWN_REFUSAL: &str =
    "Only the main agent can start subagents. Send what you need to the main agent instead.";

/// An agent that has a parent may not spawn when `root_only_spawning` is set.
/// The repo's own context-pruner run inline is exempt.
pub fn root_only_spawn_refusal(
    root_only_spawning: bool,
    agent_state: &AgentState,
    tool_name: &str,
    inline_agent_type: Option<&Value>,
) -> Option<String> {
    if !root_only_spawning || agent_state.parent_id.is_none() {
        return None;
    }
    if tool_name == "spawn_agent_inline"
        && let Some(Value::String(agent_type)) = inline_agent_type
        && is_own_context_pruner(agent_type)
    {
        return None;
    }
    Some(ROOT_ONLY_SPAWN_REFUSAL.to_string())
}

fn is_own_context_pruner(agent_type: &str) -> bool {
    let normalized = normalize_agent_id_for_lookup(agent_type);
    let parsed = parse_agent_id(&normalized);
    parsed.agent_id.as_deref() == Some("context-pruner")
        && match parsed.publisher_id.as_deref() {
            None => true,
            Some(publisher) => format!("{publisher}/") == DEFAULT_ORG_PREFIX,
        }
}

/// The matching spawnable agent entry for a requested child ID, or None.
pub fn get_matching_spawn(spawnable_agents: &[String], child_full_agent_id: &str) -> Option<String> {
    let child = parse_agent_id(&normalize_agent_id_for_lookup(child_full_agent_id));
    let child_agent_id = child.agent_id.as_deref()?;

    for spawnable_agent in spawnable_agents {
        let spawnable = parse_agent_id(&normalize_agent_id_for_lookup(spawnable_agent));
        let Some(spawnable_agent_id) = spawnable.agent_id.as_deref() else {
            continue;
        };
        if spawnable_agent_id == child_agent_id
            && spawnable.publisher_id == child.publisher_id
            && spawnable.version == child.version
        {
            return Some(spawnable_agent.clone());
        }
        if child.version.is_none()
            && child.publisher_id.is_some()
            && spawnable.publisher_id == child.publisher_id
            && spawnable_agent_id == child_agent_id
        {
            return Some(spawnable_agent.clone());
        }
        if child.publisher_id.is_none()
            && child.version.is_some()
            && spawnable_agent_id == child_agent_id
            && spawnable.version == child.version
        {
            return Some(spawnable_agent.clone());
        }
        if child.version.is_none()
            && child.publisher_id.is_none()
            && spawnable_agent_id == child_agent_id
        {
            return Some(spawnable_agent.clone());
        }
    }
    None
}

const BASE_AGENTS: [&str; 4] = ["base", "base-free", "base-max", "base-experimental"];

fn is_tool_name(name: &str) -> bool {
    NATIVE_TOOL_NAMES.contains(&name)
}

/// Validate the requested agent type against the parent's spawnable list and
/// load its template from the registry.
pub async fn validate_and_get_agent_template(
    registry: &AgentTemplateRegistry,
    agent_type_str: &str,
    parent_agent_template: &AgentTemplate,
) -> Result<(AgentTemplate, String), ToolError> {
    let is_base_agent = BASE_AGENTS.contains(&parent_agent_template.id());
    let agent_type = if is_base_agent {
        Some(normalize_agent_id_for_lookup(agent_type_str))
    } else {
        get_matching_spawn(&parent_agent_template.spawnable_agents(), agent_type_str)
    };

    let Some(agent_type) = agent_type else {
        return Err(tool_error(
            agent_type_str,
            &format!(
                "Agent type {} is not allowed to spawn child agent type {agent_type_str}.",
                parent_agent_template.id()
            ),
        ));
    };

    let template = registry.get_agent_template(&agent_type).await
        .map_err(|error| ToolError::new(error.to_string()))?;
    let Some(template) = template else {
        return Err(tool_error(
            agent_type_str,
            &format!("Agent type {agent_type_str} not found."),
        ));
    };
    Ok((template, agent_type))
}

fn tool_error(agent_type_str: &str, fallback: &str) -> ToolError {
    if is_tool_name(agent_type_str) {
        ToolError::new(format!(
            "\"{agent_type_str}\" is a tool, not an agent. Call it directly as a tool instead of wrapping it in spawn_agents."
        ))
    } else {
        ToolError::new(fallback)
    }
}

/// Validate prompt and params against the agent template's JSON Schemas.
pub fn validate_agent_input(
    agent_template: &AgentTemplate,
    agent_type: &str,
    prompt: Option<&Value>,
    params: Option<&Value>,
) -> Result<(), ToolError> {
    if let Some(schema) = agent_template.input_schema_prompt() {
        let empty = json!("");
        let value = match prompt {
            Some(Value::String(_)) => prompt.unwrap_or(&empty),
            _ => &empty,
        };
        let issues = validate(schema, value);
        if !issues.is_empty() {
            return Err(ToolError::new(format!(
                "Invalid prompt for agent {agent_type}: {}\n\nOriginal prompt value:\n{}",
                serde_json::to_string_pretty(&issues).unwrap_or_default(),
                format_value_for_error(Some(value), 500)
            )));
        }
    }
    if let Some(schema) = agent_template.input_schema_params() {
        let empty = json!({});
        let value = match params {
            Some(value) if !value.is_null() => value,
            _ => &empty,
        };
        let issues = validate(schema, value);
        if !issues.is_empty() {
            return Err(ToolError::new(format!(
                "Invalid params for agent {agent_type}: {}\n\nOriginal params value:\n{}",
                serde_json::to_string_pretty(&issues).unwrap_or_default(),
                format_value_for_error(Some(value), 500)
            )));
        }
    }
    Ok(())
}

/// A new agent state for a spawned agent, with history up to the spawn call
/// when the template includes message history.
pub fn create_agent_state(
    agent_type: &str,
    agent_template: &AgentTemplate,
    parent_agent_state: &AgentState,
    agent_context: BTreeMap<String, Subgoal>,
    spawn_boundary_tool_call_id: &str,
    current_assistant_messages: &[Value],
) -> AgentState {
    let agent_id = generate_compact_id(None);
    let mut message_history: Vec<Value> = Vec::new();
    if agent_template.include_message_history() {
        let mut history_before_spawn: Vec<Value> = Vec::new();
        let history_at_spawn = parent_agent_state
            .message_history
            .iter()
            .chain(current_assistant_messages.iter());
        for message in history_at_spawn {
            if message.get("role").and_then(Value::as_str) != Some("assistant") {
                history_before_spawn.push(message.clone());
                continue;
            }
            let Some(parts) = message.get("content").and_then(Value::as_array) else {
                history_before_spawn.push(message.clone());
                continue;
            };
            let spawn_part_index = parts.iter().position(|part| {
                part.get("type").and_then(Value::as_str) == Some("tool-call")
                    && part.get("toolCallId").and_then(Value::as_str)
                        == Some(spawn_boundary_tool_call_id)
            });
            let Some(spawn_part_index) = spawn_part_index else {
                history_before_spawn.push(message.clone());
                continue;
            };
            if spawn_part_index > 0 {
                let mut updated = message.clone();
                updated["content"] = Value::Array(parts[..spawn_part_index].to_vec());
                history_before_spawn.push(updated);
            }
            break;
        }
        let filtered: Vec<Value> = history_before_spawn
            .into_iter()
            .filter(|message| {
                !message
                    .get("tags")
                    .and_then(Value::as_array)
                    .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some("SUBAGENT_SPAWN")))
            })
            .collect();
        message_history = drop_unanswered_tool_calls(&filtered);
    }

    let mut ancestor_run_ids = parent_agent_state.ancestor_run_ids.clone();
    ancestor_run_ids.push(
        parent_agent_state
            .run_id
            .clone()
            .unwrap_or_else(|| "NULL".to_string()),
    );

    AgentState {
        agent_id,
        agent_type: Some(agent_type.to_string()),
        parent_id: Some(parent_agent_state.agent_id.clone()),
        message_history,
        subgoals: agent_context,
        ancestor_run_ids,
        context_token_count: parent_agent_state.context_token_count,
        steps_remaining: Some(MAX_SUBAGENT_STEPS_DEFAULT),
        ..AgentState::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_template::LocalAgentTemplates;
    use serde_json::json;

    fn registry() -> AgentTemplateRegistry {
        let mut templates = LocalAgentTemplates::new();
        templates.insert(
            "researcher",
            AgentTemplate::new(json!({
                "id": "researcher",
                "displayName": "Researcher",
                "model": "m",
                "toolNames": ["read_files"],
                "spawnableAgents": [],
                "includeMessageHistory": true,
                "outputMode": "last_message",
                "inputSchema": {"prompt": {"type": "string", "minLength": 1}}
            })),
        );
        AgentTemplateRegistry::new(Box::new(|_| None), None, None, None)
            .with_local_templates(templates)
    }

    #[tokio::test]
    async fn root_only_refusal_applies_to_children_except_own_pruner() {
        let mut child = AgentState::new("child");
        child.parent_id = Some("parent".into());
        assert!(root_only_spawn_refusal(false, &child, "spawn_agents", None).is_none());
        assert!(root_only_spawn_refusal(true, &child, "spawn_agents", None).is_some());
        assert!(
            root_only_spawn_refusal(
                true,
                &child,
                "spawn_agent_inline",
                Some(&json!("context-pruner"))
            )
            .is_none()
        );
        assert!(
            root_only_spawn_refusal(
                true,
                &child,
                "spawn_agent_inline",
                Some(&json!("other/context-pruner"))
            )
            .is_some()
        );
    }

    #[tokio::test]
    async fn matching_spawn_honors_versions_and_publishers() {
        let spawnable = vec!["researcher@1.0.0".to_string(), "codebuff/file-picker".to_string()];
        assert_eq!(
            get_matching_spawn(&spawnable, "researcher"),
            Some("researcher@1.0.0".to_string())
        );
        assert_eq!(get_matching_spawn(&spawnable, "researcher@2.0.0"), None);
        assert_eq!(
            get_matching_spawn(&spawnable, "codebuff/file-picker"),
            Some("codebuff/file-picker".to_string())
        );
        assert_eq!(get_matching_spawn(&spawnable, "codebuff/other"), None);
    }

    #[tokio::test]
    async fn template_validation_and_input_checks() {
        let registry = registry();
        let base = AgentTemplate::new(json!({"id": "base"}));
        let (template, agent_type) =
            validate_and_get_agent_template(&registry, "researcher", &base).await.unwrap();
        assert_eq!(agent_type, "researcher");
        assert!(validate_agent_input(&template, &agent_type, Some(&json!("go")), None).is_ok());
        let error = validate_agent_input(&template, &agent_type, Some(&json!("")), None).unwrap_err();
        assert!(error.message.contains("Invalid prompt for agent researcher"));

        let restricted = AgentTemplate::new(json!({"id": "custom", "spawnableAgents": []}));
        let error = validate_and_get_agent_template(&registry, "researcher", &restricted).await.unwrap_err();
        assert!(error.message.contains("is not allowed to spawn"));
        let as_tool = validate_and_get_agent_template(&registry, "read_files", &base).await.unwrap_err();
        assert!(as_tool.message.contains("is a tool, not an agent"));
    }

    #[tokio::test]
    async fn child_state_inherits_history_before_the_spawn_call() {
        let template = AgentTemplate::new(json!({"id": "researcher", "includeMessageHistory": true}));
        let mut parent = AgentState::new("parent");
        parent.message_history = vec![json!({"role": "user", "content": "hi"})];
        let current = vec![json!({"role": "assistant", "content": [
            {"type": "text", "text": "spawning"},
            {"type": "tool-call", "toolName": "spawn_agents", "toolCallId": "spawn-1", "input": {}},
            {"type": "tool-call", "toolName": "read_files", "toolCallId": "c2", "input": {}}
        ]})];
        let child = create_agent_state(
            "researcher",
            &template,
            &parent,
            BTreeMap::new(),
            "spawn-1",
            &current,
        );
        assert_eq!(child.parent_id.as_deref(), Some("parent"));
        assert_eq!(child.steps_remaining, Some(MAX_SUBAGENT_STEPS_DEFAULT));
        assert_eq!(child.message_history.len(), 2);
        assert_eq!(child.message_history[1]["content"].as_array().unwrap().len(), 1);
        assert_eq!(child.ancestor_run_ids, vec!["NULL".to_string()]);
    }
}
