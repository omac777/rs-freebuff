//! `spawn_agents` and `spawn_agent_inline` handlers. Ported from
//! `packages/agent-runtime/src/tools/handlers/tool/{spawn-agents,spawn-agent-inline}.ts`
//! and `executeSubagent` in `spawn-agent-utils.ts`. The model loop itself is
//! supplied through `SubagentLoop`.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::agent_id::normalize_agent_id_for_lookup;
use crate::agent_output::output_for_parent;
use crate::agent_registry::AgentTemplateRegistry;
use crate::agent_state::AgentState;
use crate::agent_stream::FunctionTool;

use super::schema::to_token_count_input_schema;
use super::spawn_agent_utils::{
    create_agent_state, root_only_spawn_refusal, validate_agent_input,
    validate_and_get_agent_template,
};
use super::{ToolError, ToolOutputPart};

/// Most agents one `spawn_agents` call may spawn.
pub const MAX_SPAWN_AGENTS_PER_CALL: usize = 6;
/// Most subagents of any type one root run may have running at once.
pub const MAX_LIVE_SUBAGENTS_PER_ROOT: usize = 20;
pub const FREEBUFF_PROJECTS_SUBAGENT_ID: &str = "freebuff-projects-subagent";
pub const FREEBUFF_PROJECTS_MAX_LIVE_SUBAGENTS: usize = 20;
/// Run ids with this prefix skip the run ledger (context-pruner).
pub const UNTRACKED_RUN_ID_PREFIX: &str = "untracked-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentStatus {
    Completed,
    Failed,
    Interrupted,
}

impl SubagentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn detail(self) -> Option<&'static str> {
        match self {
            Self::Failed => Some("The agent could not complete this task."),
            Self::Interrupted => Some("The agent stopped before completing this task."),
            Self::Completed => None,
        }
    }
}

/// What the model loop receives for one child agent.
#[derive(Debug, Clone)]
pub struct SubagentRunRequest {
    pub agent_template: crate::agent_template::AgentTemplate,
    pub agent_type: String,
    pub agent_state: AgentState,
    pub prompt: String,
    pub spawn_params: Option<Value>,
    pub ancestor_run_ids: Vec<String>,
    pub parent_system_prompt: Option<String>,
    pub parent_tools: Vec<FunctionTool>,
    pub clear_user_prompt_messages_after_response: bool,
    pub name: Option<String>,
    pub is_only_child: bool,
    pub content: Option<Value>,
    pub prompt_is_continuation: bool,
    pub user_input_id: String,
}

#[derive(Debug, Clone)]
pub struct SubagentRunResult {
    pub agent_state: AgentState,
    pub output: Value,
}

/// Runs one subagent's step loop (`loopAgentSteps`).
pub trait SubagentLoop {
    fn run(&mut self, request: SubagentRunRequest) -> Result<SubagentRunResult, String>;
}

/// Normalize the spawner's short name for a child: first three words, at most
/// 32 characters.
pub fn normalize_subagent_name(name: Option<&str>) -> Option<String> {
    let name = name?.trim();
    if name.is_empty() {
        return None;
    }
    let joined = name
        .split_whitespace()
        .take(3)
        .collect::<Vec<_>>()
        .join(" ");
    let shortened: String = joined.chars().take(32).collect();
    if shortened.is_empty() {
        None
    } else {
        Some(shortened)
    }
}

fn subagent_start_event(request: &SubagentRunRequest, parent_agent_id: &str) -> Value {
    let mut event = Map::new();
    event.insert("type".to_string(), json!("subagent_start"));
    event.insert("agentId".to_string(), json!(request.agent_state.agent_id));
    event.insert("agentType".to_string(), json!(request.agent_type));
    event.insert(
        "displayName".to_string(),
        json!(request.agent_template.display_name().unwrap_or("")),
    );
    if let Some(name) = &request.name {
        event.insert("name".to_string(), json!(name));
    }
    event.insert("onlyChild".to_string(), json!(request.is_only_child));
    event.insert("parentAgentId".to_string(), json!(parent_agent_id));
    event.insert("prompt".to_string(), json!(request.prompt));
    event.insert(
        "params".to_string(),
        request.spawn_params.clone().unwrap_or(Value::Null),
    );
    Value::Object(event)
}

fn subagent_finish_event(
    request: &SubagentRunRequest,
    parent_agent_id: &str,
    status: SubagentStatus,
) -> Value {
    let mut event = Map::new();
    event.insert("type".to_string(), json!("subagent_finish"));
    event.insert("agentId".to_string(), json!(request.agent_state.agent_id));
    event.insert("agentType".to_string(), json!(request.agent_type));
    event.insert(
        "displayName".to_string(),
        json!(request.agent_template.display_name().unwrap_or("")),
    );
    if let Some(name) = &request.name {
        event.insert("name".to_string(), json!(name));
    }
    event.insert("onlyChild".to_string(), json!(request.is_only_child));
    event.insert("parentAgentId".to_string(), json!(parent_agent_id));
    event.insert("prompt".to_string(), json!(request.prompt));
    event.insert(
        "params".to_string(),
        request.spawn_params.clone().unwrap_or(Value::Null),
    );
    event.insert("status".to_string(), json!(status.as_str()));
    if let Some(detail) = status.detail() {
        event.insert("detail".to_string(), json!(detail));
    }
    Value::Object(event)
}

/// Run one subagent through the supplied loop, emitting `subagent_start` and
/// exactly one `subagent_finish` event.
pub fn execute_subagent(
    runner: &mut dyn SubagentLoop,
    request: SubagentRunRequest,
    parent_agent_state: &mut AgentState,
    write_to_client: &mut dyn FnMut(Value),
) -> Result<SubagentRunResult, String> {
    write_to_client(subagent_start_event(&request, &parent_agent_state.agent_id));
    let result = runner.run(request.clone());
    match result {
        Ok(result) => {
            let status = if result.output.get("type").and_then(Value::as_str) == Some("error") {
                if result.output.get("message").and_then(Value::as_str)
                    == Some("Run cancelled by user")
                {
                    SubagentStatus::Interrupted
                } else {
                    SubagentStatus::Failed
                }
            } else {
                SubagentStatus::Completed
            };
            if let Some(run_id) = &result.agent_state.run_id
                && !run_id.starts_with(UNTRACKED_RUN_ID_PREFIX)
            {
                parent_agent_state.child_run_ids.push(run_id.clone());
            }
            // The child's provider state and credits flow back to the parent
            // run boundary only through the result state; the caller decides
            // what to keep.
            let _ = &result.agent_state;
            write_to_client(subagent_finish_event(
                &request,
                &parent_agent_state.agent_id,
                status,
            ));
            Ok(result)
        }
        Err(error) => {
            write_to_client(subagent_finish_event(
                &request,
                &parent_agent_state.agent_id,
                SubagentStatus::Failed,
            ));
            Err(error)
        }
    }
}

/// Live capped agents, keyed by scope and bucket. A process-local count sees
/// every agent of one run tree.
#[derive(Debug, Default)]
pub struct SpawnRuntimeState {
    live_capped_agents: BTreeMap<String, usize>,
    projects_scope_of: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct LiveBucket {
    key: String,
    cap: usize,
    label: &'static str,
    projects_scope: Option<String>,
}

impl SpawnRuntimeState {
    pub fn new() -> Self {
        Self::default()
    }

    fn bare_agent_type(agent_type: &str) -> String {
        let normalized = normalize_agent_id_for_lookup(agent_type);
        crate::agent_id::parse_agent_id(&normalized)
            .agent_id
            .unwrap_or_else(|| agent_type.to_string())
    }

    fn live_bucket(&self, parent: &AgentState, agent_type: &str) -> LiveBucket {
        let root = parent
            .ancestor_run_ids
            .first()
            .cloned()
            .or_else(|| parent.run_id.clone())
            .unwrap_or_else(|| parent.agent_id.clone());
        if Self::bare_agent_type(agent_type) == FREEBUFF_PROJECTS_SUBAGENT_ID {
            return LiveBucket {
                key: format!("{root}\u{0}{FREEBUFF_PROJECTS_SUBAGENT_ID}"),
                cap: FREEBUFF_PROJECTS_MAX_LIVE_SUBAGENTS,
                label: FREEBUFF_PROJECTS_SUBAGENT_ID,
                projects_scope: None,
            };
        }
        let projects_scope = match parent
            .agent_type
            .as_deref()
            .filter(|parent_type| {
                Self::bare_agent_type(parent_type) == FREEBUFF_PROJECTS_SUBAGENT_ID
            }) {
            Some(_) => Some(parent.agent_id.clone()),
            None => self.projects_scope_of.get(&parent.agent_id).cloned(),
        };
        LiveBucket {
            key: format!(
                "{}\u{0}subagents",
                projects_scope.clone().unwrap_or(root)
            ),
            cap: MAX_LIVE_SUBAGENTS_PER_ROOT,
            label: "subagents",
            projects_scope,
        }
    }

    fn reserve(&mut self, bucket: &LiveBucket) -> bool {
        let live = self.live_capped_agents.get(&bucket.key).copied().unwrap_or(0);
        if live >= bucket.cap {
            return false;
        }
        self.live_capped_agents.insert(bucket.key.clone(), live + 1);
        true
    }

    fn release(&mut self, key: &str) {
        let live = self
            .live_capped_agents
            .get(key)
            .copied()
            .unwrap_or(1)
            .saturating_sub(1);
        if live == 0 {
            self.live_capped_agents.remove(key);
        } else {
            self.live_capped_agents.insert(key.to_string(), live);
        }
    }

    /// Test seam: how many capped agents are live, and scope entries held.
    pub fn live_count(&self) -> usize {
        self.projects_scope_of.len()
            + self.live_capped_agents.values().sum::<usize>()
    }
}

pub struct SpawnAgentsRequest<'a> {
    pub input: &'a Value,
    pub parent_agent_state: &'a mut AgentState,
    pub parent_template: &'a crate::agent_template::AgentTemplate,
    pub current_assistant_messages: &'a [Value],
    pub registry: &'a AgentTemplateRegistry,
    pub runner: &'a mut dyn SubagentLoop,
    pub spawn_state: &'a mut SpawnRuntimeState,
    pub write_to_client: &'a mut dyn FnMut(Value),
    pub root_only_spawning: bool,
    pub user_input_id: &'a str,
    pub parent_system_prompt: Option<&'a str>,
    pub parent_tools: &'a [FunctionTool],
}

/// `spawn_agents`: start up to six agents, run them, and return one report per
/// entry. Invalid entries become error reports; valid entries still run.
pub async fn handle_spawn_agents(request: SpawnAgentsRequest<'_>) -> Vec<ToolOutputPart> {
    let agents = request
        .input
        .get("agents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let first_type = agents
        .first()
        .and_then(|agent| agent.get("agent_type"))
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    if let Some(refusal) = root_only_spawn_refusal(
        request.root_only_spawning,
        request.parent_agent_state,
        "spawn_agents",
        None,
    ) {
        return vec![ToolOutputPart::Json(json!([{
            "agentType": first_type,
            "errorMessage": refusal,
        }]))];
    }

    if agents.len() > MAX_SPAWN_AGENTS_PER_CALL {
        return vec![ToolOutputPart::Json(json!([{
            "agentType": first_type,
            "errorMessage": format!(
                "Refusing to spawn {} agents at once: at most {MAX_SPAWN_AGENTS_PER_CALL} per spawn_agents call. Split the fan-out into smaller batches.",
                agents.len()
            ),
        }]))];
    }

    #[allow(clippy::large_enum_variant)]
    enum Report {
        Ready {
            index: usize,
            agent_type: String,
            agent_name: String,
            agent_template: crate::agent_template::AgentTemplate,
            child_state: AgentState,
            prompt: String,
            spawn_params: Option<Value>,
            name: Option<String>,
            bucket_key: String,
            child_projects_scope: Option<String>,
        },
        Error {
            index: usize,
            agent_type: String,
            message: String,
        },
    }

    let mut prepared: Vec<Report> = Vec::new();
    for (index, agent) in agents.iter().enumerate() {
        let agent_type_raw = agent
            .get("agent_type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let prompt = agent
            .get("prompt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let spawn_params = agent
            .get("params")
            .filter(|params| !params.is_null())
            .cloned();
        let name = normalize_subagent_name(agent.get("name").and_then(Value::as_str));

        let bucket = request
            .spawn_state
            .live_bucket(request.parent_agent_state, &agent_type_raw);
        if !request.spawn_state.reserve(&bucket) {
            prepared.push(Report::Error {
                index,
                agent_type: agent_type_raw,
                message: format!(
                    "at most {} {} may run at once here and that many are already running. Do not retry this spawn: do the remaining work yourself, or report what you have.",
                    bucket.cap, bucket.label
                ),
            });
            continue;
        }

        let validated = validate_and_get_agent_template(request.registry,
        &agent_type_raw,
        request.parent_template,).await;
        let (agent_template, agent_type) = match validated {
            Ok(value) => value,
            Err(error) => {
                request.spawn_state.release(&bucket.key);
                prepared.push(Report::Error {
                    index,
                    agent_type: agent_type_raw,
                    message: error.message,
                });
                continue;
            }
        };
        let prompt_value = agent.get("prompt").cloned();
        if let Err(error) = validate_agent_input(
            &agent_template,
            &agent_type,
            prompt_value.as_ref(),
            spawn_params.as_ref(),
        ) {
            request.spawn_state.release(&bucket.key);
            prepared.push(Report::Error {
                index,
                agent_type: agent_type_raw,
                message: error.message,
            });
            continue;
        }
        let tool_call_id = request
            .input
            .get("__tool_call_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let child_state = create_agent_state(
            &agent_type,
            &agent_template,
            request.parent_agent_state,
            BTreeMap::new(),
            &tool_call_id,
            request.current_assistant_messages,
        );
        let child_projects_scope = if bucket.projects_scope.is_some() {
            request
                .spawn_state
                .projects_scope_of
                .insert(child_state.agent_id.clone(), request.parent_agent_state.agent_id.clone());
            Some(child_state.agent_id.clone())
        } else {
            None
        };
        prepared.push(Report::Ready {
            index,
            agent_type,
            agent_name: agent_template.display_name().unwrap_or("").to_string(),
            agent_template,
            child_state,
            prompt,
            spawn_params,
            name,
            bucket_key: bucket.key.clone(),
            child_projects_scope,
        });
    }

    let valid_count = prepared
        .iter()
        .filter(|report| matches!(report, Report::Ready { .. }))
        .count();

    let mut reports: Vec<Option<Value>> = vec![None; agents.len()];
    for report in prepared {
        match report {
            Report::Error {
                index,
                agent_type,
                message,
            } => {
                reports[index] = Some(json!({
                    "agentType": agent_type,
                    "agentName": agent_type,
                    "value": {"errorMessage": format!("Error spawning agent: {message}")},
                }));
            }
            Report::Ready {
                index,
                agent_type,
                agent_name,
                agent_template,
                child_state,
                prompt,
                spawn_params,
                name,
                bucket_key,
                child_projects_scope,
            } => {
                let child_state_id = child_state.agent_id.clone();
                let run_request = SubagentRunRequest {
                    agent_template,
                    agent_type: agent_type.clone(),
                    agent_state: child_state,
                    prompt: prompt.clone(),
                    spawn_params,
                    ancestor_run_ids: request.parent_agent_state.ancestor_run_ids.clone(),
                    parent_system_prompt: request.parent_system_prompt.map(str::to_string),
                    parent_tools: if agent_template_inherits(&agent_name, request.parent_template) {
                        Vec::new()
                    } else {
                        request.parent_tools.to_vec()
                    },
                    clear_user_prompt_messages_after_response: true,
                    name: name.clone(),
                    is_only_child: valid_count == 1,
                    content: None,
                    prompt_is_continuation: false,
                    user_input_id: format!("{}-{}{}", request.user_input_id, agent_type, child_state_id),
                };
                let result = execute_subagent(
                    request.runner,
                    run_request,
                    request.parent_agent_state,
                    request.write_to_client,
                );
                if let Some(scope_id) = child_projects_scope {
                    request.spawn_state.projects_scope_of.remove(&scope_id);
                }
                request.spawn_state.release(&bucket_key);
                reports[index] = Some(match result {
                    Ok(result) => {
                        if result.agent_state.credits_used > 0 {
                            request.parent_agent_state.credits_used +=
                                result.agent_state.credits_used;
                        }
                        json!({
                            "agentName": agent_name,
                            "agentType": agent_type,
                            "value": output_for_parent(&result.output),
                        })
                    }
                    Err(error) => json!({
                        "agentType": agent_type,
                        "agentName": agent_type,
                        "value": {"errorMessage": format!("Error spawning agent: {error}")},
                    }),
                });
            }
        }
    }

    let reports: Vec<Value> = reports.into_iter().flatten().collect();
    vec![ToolOutputPart::Json(Value::Array(reports))]
}

/// Whether the parent template inherits its system prompt (used to decide
/// whether the child receives the parent's tool set).
fn agent_template_inherits(_agent_name: &str, parent_template: &crate::agent_template::AgentTemplate) -> bool {
    parent_template.inherit_parent_system_prompt()
}

pub struct SpawnAgentInlineRequest<'a> {
    pub input: &'a Value,
    pub tool_call_id: &'a str,
    pub parent_agent_state: &'a mut AgentState,
    pub parent_template: &'a crate::agent_template::AgentTemplate,
    pub current_assistant_messages: &'a [Value],
    pub registry: &'a AgentTemplateRegistry,
    pub runner: &'a mut dyn SubagentLoop,
    pub write_to_client: &'a mut dyn FnMut(Value),
    pub root_only_spawning: bool,
    pub user_input_id: &'a str,
    pub parent_system_prompt: &'a str,
    pub parent_tools: &'a [FunctionTool],
}

/// `spawn_agent_inline`: run one agent within the current message history and
/// keep the messages it adds.
pub async fn handle_spawn_agent_inline(
    request: SpawnAgentInlineRequest<'_>,
) -> Result<Vec<ToolOutputPart>, ToolError> {
    let agent_type_raw = request
        .input
        .get("agent_type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let prompt = request
        .input
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let spawn_params = request
        .input
        .get("params")
        .filter(|params| !params.is_null())
        .cloned();

    if let Some(refusal) = root_only_spawn_refusal(
        request.root_only_spawning,
        request.parent_agent_state,
        "spawn_agent_inline",
        request.input.get("agent_type"),
    ) {
        return Ok(vec![ToolOutputPart::Json(json!({"message": refusal}))]);
    }

    let (agent_template, agent_type) = validate_and_get_agent_template(request.registry,
    &agent_type_raw,
    request.parent_template,).await?;
    validate_agent_input(
        &agent_template,
        &agent_type,
        request.input.get("prompt"),
        spawn_params.as_ref(),
    )?;

    let mut inline_template = agent_template.clone();
    if let Some(object) = inline_template.raw.as_object_mut() {
        object.insert("includeMessageHistory".to_string(), json!(true));
        object.insert("inheritParentSystemPrompt".to_string(), json!(true));
    }

    let mut child_state = create_agent_state(
        &agent_type,
        &inline_template,
        request.parent_agent_state,
        request.parent_agent_state.subgoals.clone(),
        request.tool_call_id,
        request.current_assistant_messages,
    );
    child_state.system_prompt = request.parent_system_prompt.to_string();
    for tool in request.parent_tools {
        let input_schema = to_token_count_input_schema(Some(&tool.parameters))
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
        child_state.tool_definitions.insert(
            tool.name.clone(),
            json!({
                "description": tool.description,
                "inputSchema": input_schema,
            }),
        );
    }

    let child_id = child_state.agent_id.clone();
    let run_request = SubagentRunRequest {
        agent_template: inline_template.clone(),
        agent_type: agent_type.clone(),
        agent_state: child_state,
        prompt: prompt.clone(),
        spawn_params,
        ancestor_run_ids: request.parent_agent_state.ancestor_run_ids.clone(),
        parent_system_prompt: Some(request.parent_system_prompt.to_string()),
        parent_tools: request.parent_tools.to_vec(),
        clear_user_prompt_messages_after_response: false,
        name: None,
        is_only_child: false,
        content: None,
        prompt_is_continuation: false,
        user_input_id: format!(
            "{}-inline-{}{}",
            request.user_input_id, agent_type, child_id
        ),
    };

    let is_context_pruner = agent_type == "context-pruner";
    let result = if is_context_pruner {
        // Context pruning is internal: only lifecycle events flow to the client.
        let mut suppressed = |_event: Value| {};
        execute_subagent(
            request.runner,
            run_request,
            request.parent_agent_state,
            &mut suppressed,
        )
    } else {
        execute_subagent(
            request.runner,
            run_request,
            request.parent_agent_state,
            request.write_to_client,
        )
    };

    let result = result.map_err(ToolError::new)?;
    request.parent_agent_state.message_history = result.agent_state.message_history.clone();
    request.parent_agent_state.context_token_baseline = None;
    Ok(vec![ToolOutputPart::Json(json!({"message": "Agent spawned."}))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_template::{AgentTemplate, LocalAgentTemplates};

    struct FakeRunner {
        calls: Vec<SubagentRunRequest>,
        fail: bool,
    }

    impl SubagentLoop for FakeRunner {
        fn run(&mut self, request: SubagentRunRequest) -> Result<SubagentRunResult, String> {
            self.calls.push(request.clone());
            if self.fail {
                return Err("boom".to_string());
            }
            let mut state = request.agent_state.clone();
            state.run_id = Some("child-run-1".to_string());
            state.credits_used = 5;
            Ok(SubagentRunResult {
                agent_state: state,
                output: json!({"type": "lastMessage", "value": [
                    {"role": "assistant", "content": [{"type": "text", "text": "done"}]}
                ]}),
            })
        }
    }

    fn registry() -> AgentTemplateRegistry {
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
        AgentTemplateRegistry::new(Box::new(|_| None), None, None, None)
            .with_local_templates(templates)
    }

    #[tokio::test]
    async fn spawn_agents_runs_valid_agents_and_reports_invalid_ones() {
        let registry = registry();
        let mut parent = AgentState::new("parent");
        parent.run_id = Some("root".to_string());
        let parent_template = AgentTemplate::new(json!({"id": "base"}));
        let mut runner = FakeRunner {
            calls: Vec::new(),
            fail: false,
        };
        let mut spawn_state = SpawnRuntimeState::new();
        let mut events = Vec::new();
        let input = json!({"agents": [
            {"agent_type": "file-picker", "prompt": "Find files", "name": "picker one two three four"},
            {"agent_type": "missing"}
        ]});
        let mut write = |event: Value| events.push(event);
        let output = handle_spawn_agents(SpawnAgentsRequest {
            input: &input,
            parent_agent_state: &mut parent,
            parent_template: &parent_template,
            current_assistant_messages: &[],
            registry: &registry,
            runner: &mut runner,
            spawn_state: &mut spawn_state,
            write_to_client: &mut write,
            root_only_spawning: false,
            user_input_id: "input-1",
            parent_system_prompt: None,
            parent_tools: &[],
        })
        .await;
        let ToolOutputPart::Json(reports) = &output[0] else {
            panic!("expected json");
        };
        let reports = reports.as_array().unwrap();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0]["agentName"], "File Picker");
        assert_eq!(reports[0]["value"], "done");
        assert!(reports[1]["value"]["errorMessage"]
            .as_str()
            .unwrap()
            .contains("does not exist"));
        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0].name.as_deref(), Some("picker one two three"));
        assert_eq!(runner.calls[0].user_input_id, "input-1-file-picker".to_string() + &runner.calls[0].agent_state.agent_id);
        assert_eq!(parent.credits_used, 5);
        assert_eq!(parent.child_run_ids, vec!["child-run-1".to_string()]);
        assert_eq!(spawn_state.live_count(), 0);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["type"], "subagent_start");
        assert_eq!(events[1]["type"], "subagent_finish");
        assert_eq!(events[1]["status"], "completed");
    }

    #[tokio::test]
    async fn spawn_agents_refuses_batches_over_the_cap() {
        let registry = registry();
        let mut parent = AgentState::new("parent");
        let parent_template = AgentTemplate::new(json!({"id": "base"}));
        let mut runner = FakeRunner {
            calls: Vec::new(),
            fail: false,
        };
        let agents: Vec<Value> = (0..7).map(|_| json!({"agent_type": "file-picker"})).collect();
        let input = json!({ "agents": agents });
        let mut spawn_state = SpawnRuntimeState::new();
        let mut write = |_event: Value| {};
        let output = handle_spawn_agents(SpawnAgentsRequest {
            input: &input,
            parent_agent_state: &mut parent,
            parent_template: &parent_template,
            current_assistant_messages: &[],
            registry: &registry,
            runner: &mut runner,
            spawn_state: &mut spawn_state,
            write_to_client: &mut write,
            root_only_spawning: false,
            user_input_id: "input-1",
            parent_system_prompt: None,
            parent_tools: &[],
        })
        .await;
        let ToolOutputPart::Json(reports) = &output[0] else {
            panic!("expected json");
        };
        assert!(reports[0]["errorMessage"]
            .as_str()
            .unwrap()
            .contains("Refusing to spawn 7 agents"));
        assert!(runner.calls.is_empty());
    }

    #[tokio::test]
    async fn inline_spawn_runs_and_keeps_child_history() {
        struct HistoryRunner;
        impl SubagentLoop for HistoryRunner {
            fn run(&mut self, request: SubagentRunRequest) -> Result<SubagentRunResult, String> {
                assert_eq!(request.agent_state.system_prompt, "parent system");
                assert!(request.agent_state.tool_definitions.contains_key("read_files"));
                let mut state = request.agent_state.clone();
                state.message_history.push(json!({"role": "assistant", "content": "inline"}));
                Ok(SubagentRunResult {
                    agent_state: state,
                    output: json!({"type": "lastMessage", "value": []}),
                })
            }
        }
        let registry = registry();
        let mut parent = AgentState::new("parent");
        parent.agent_type = Some("base".to_string());
        let parent_template = AgentTemplate::new(json!({"id": "base"}));
        let mut runner = HistoryRunner;
        let mut events = Vec::new();
        let input = json!({"agent_type": "file-picker", "prompt": "help"});
        let tools = vec![FunctionTool::new(
            "read_files",
            "Read files",
            json!({"type": "object", "properties": {}}),
        )];
        let mut write = |event: Value| events.push(event);
        let output = handle_spawn_agent_inline(SpawnAgentInlineRequest {
            input: &input,
            tool_call_id: "spawn-1",
            parent_agent_state: &mut parent,
            parent_template: &parent_template,
            current_assistant_messages: &[],
            registry: &registry,
            runner: &mut runner,
            write_to_client: &mut write,
            root_only_spawning: false,
            user_input_id: "input-1",
            parent_system_prompt: "parent system",
            parent_tools: &tools,
        })
        .await
        .unwrap();
        let ToolOutputPart::Json(value) = &output[0] else {
            panic!("expected json");
        };
        assert_eq!(value["message"], "Agent spawned.");
        assert_eq!(parent.message_history.len(), 1);
        assert!(parent.context_token_baseline.is_none());
    }
}
