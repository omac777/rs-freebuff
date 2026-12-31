//! Main prompt entry points, ported from
//! `packages/agent-runtime/src/main-prompt.ts`: agent type selection, local
//! template assembly, start/finish chunks, prompt errors, and the prompt
//! response action. The step loop is supplied through `MainPromptLoop`.

use serde_json::{Value, json};

use async_trait::async_trait;
use crate::agent_id::normalize_agent_id_for_lookup;
use crate::agent_state::AgentState;
use crate::agent_template::{AgentTemplate, LocalAgentTemplates};
use crate::agent_validation::assemble_local_agent_templates;
use crate::file_context::ProjectFileContext;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainPromptError {
    pub message: String,
}

impl MainPromptError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for MainPromptError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.message)
    }
}

impl std::error::Error for MainPromptError {}

/// Map a cost mode to the default agent type.
pub fn agent_type_for_cost_mode(cost_mode: Option<&str>) -> &'static str {
    match cost_mode.unwrap_or("normal") {
        "ask" => "ask",
        "free" | "lite" => "base-free",
        "normal" => "base",
        "max" => "base-max",
        "experimental" => "base2",
        _ => "base2",
    }
}

/// Resolve the main agent type: an explicit agent id wins, then cost mode.
pub fn resolve_agent_type(
    agent_id: Option<&str>,
    cost_mode: Option<&str>,
    local_templates: &LocalAgentTemplates,
) -> Result<String, MainPromptError> {
    if let Some(agent_id) = agent_id {
        let normalized = normalize_agent_id_for_lookup(agent_id);
        let exists = local_templates.get(agent_id).is_some()
            || (normalized != agent_id && local_templates.get(&normalized).is_some());
        if !exists {
            return Err(MainPromptError::new(format!(
                "Invalid agent ID: \"{agent_id}\". Available agents: {}",
                local_templates
                    .templates
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        return Ok(agent_id.to_string());
    }
    Ok(agent_type_for_cost_mode(cost_mode).to_string())
}

/// Everything `loopAgentSteps` receives for a main prompt.
#[derive(Debug, Clone)]
pub struct MainPromptLoopRequest {
    pub agent_state: AgentState,
    pub agent_type: String,
    pub agent_template: AgentTemplate,
    pub prompt: String,
    pub content: Option<Value>,
    pub prompt_id: String,
    pub prompt_params: Option<Value>,
    pub fingerprint_id: Option<String>,
    pub file_context: ProjectFileContext,
    pub cost_mode: Option<String>,
    pub local_agent_templates: LocalAgentTemplates,
    pub user_input_id: String,
    pub ancestor_run_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MainPromptLoopOutcome {
    pub agent_state: AgentState,
    pub output: Value,
}

/// Runs the agent step loop for one main prompt.
#[async_trait(?Send)]
pub trait MainPromptLoop {
    async fn run(
        &mut self,
        request: MainPromptLoopRequest,
        on_response_chunk: &mut dyn FnMut(Value),
    ) -> Result<MainPromptLoopOutcome, MainPromptError>;
}

/// The two pieces of session state this layer owns.
#[derive(Debug, Clone, Default)]
pub struct MainPromptSessionState {
    pub file_context: ProjectFileContext,
    pub main_agent_state: AgentState,
}

#[derive(Debug, Clone)]
pub struct MainPromptResult {
    pub session_state: MainPromptSessionState,
    pub output: Value,
}

pub struct MainPromptRequest<'a> {
    pub agent_id: Option<&'a str>,
    pub cost_mode: Option<&'a str>,
    pub prompt: String,
    pub content: Option<Value>,
    pub prompt_id: String,
    pub prompt_params: Option<Value>,
    pub fingerprint_id: Option<String>,
    pub session_state: MainPromptSessionState,
    pub local_agent_templates: &'a LocalAgentTemplates,
    pub runner: &'a mut dyn MainPromptLoop,
    pub on_response_chunk: &'a mut dyn FnMut(Value),
}

/// Pick the main agent, then run its step loop with the session state.
pub async fn main_prompt(request: MainPromptRequest<'_>) -> Result<MainPromptResult, MainPromptError> {
    let MainPromptRequest {
        agent_id,
        cost_mode,
        prompt,
        content,
        prompt_id,
        prompt_params,
        fingerprint_id,
        session_state,
        local_agent_templates,
        runner,
        on_response_chunk,
    } = request;

    let agent_type = resolve_agent_type(agent_id, cost_mode, local_agent_templates)?;
    let agent_template = local_agent_templates
        .get(&agent_type)
        .or_else(|| {
            let normalized = normalize_agent_id_for_lookup(&agent_type);
            local_agent_templates.get(&normalized)
        })
        .cloned()
        .ok_or_else(|| {
            MainPromptError::new(format!("Agent template not found for type: {agent_type}"))
        })?;

    let MainPromptSessionState {
        file_context,
        mut main_agent_state,
    } = session_state;
    main_agent_state.agent_type = Some(agent_type.clone());

    let user_input_id = prompt_id.clone();
    let outcome = runner
        .run(
            MainPromptLoopRequest {
                agent_state: main_agent_state,
                agent_type,
                agent_template,
                prompt,
                content,
                prompt_id,
                prompt_params,
                fingerprint_id,
                file_context: file_context.clone(),
                cost_mode: cost_mode.map(str::to_string),
                local_agent_templates: local_agent_templates.clone(),
                user_input_id,
                ancestor_run_ids: Vec::new(),
            },
            on_response_chunk,
        )
        .await?;

    Ok(MainPromptResult {
        session_state: MainPromptSessionState {
            file_context,
            main_agent_state: outcome.agent_state,
        },
        output: outcome.output,
    })
}

pub struct CallMainPromptRequest<'a> {
    pub prompt_id: String,
    pub agent_id: Option<&'a str>,
    pub cost_mode: Option<&'a str>,
    pub prompt: String,
    pub content: Option<Value>,
    pub prompt_params: Option<Value>,
    pub fingerprint_id: Option<String>,
    pub session_state: MainPromptSessionState,
    /// Tool results from between prompts (for example user-run terminals).
    pub tool_results: Vec<Value>,
    pub send_action: &'a mut dyn FnMut(Value),
    pub runner: &'a mut dyn MainPromptLoop,
}

/// Host-facing prompt call: reset credits, append tool results, assemble local
/// templates, send start/finish chunks and the final prompt response.
pub async fn call_main_prompt(request: CallMainPromptRequest<'_>) -> MainPromptResult {
    let CallMainPromptRequest {
        prompt_id,
        agent_id,
        cost_mode,
        prompt,
        content,
        prompt_params,
        fingerprint_id,
        mut session_state,
        tool_results,
        send_action,
        runner,
    } = request;

    // The server owns cost tracking: a client cannot send credits.
    session_state.main_agent_state.credits_used = 0;
    session_state.main_agent_state.direct_credits_used = 0;
    session_state
        .main_agent_state
        .message_history
        .extend(tool_results);

    let assembled = assemble_local_agent_templates(&session_state.file_context.agent_templates);
    if !assembled.validation_errors.is_empty() {
        let message = format!(
            "Invalid agent config: {}",
            assembled
                .validation_errors
                .iter()
                .map(|error| error.message.clone())
                .collect::<Vec<_>>()
                .join("\n")
        );
        send_action(json!({
            "type": "prompt-error",
            "message": message,
            "userInputId": prompt_id,
        }));
        return MainPromptResult {
            session_state,
            output: json!({"type": "error", "message": message}),
        };
    }
    let local_agent_templates = LocalAgentTemplates {
        templates: assembled.templates,
    };
    let fallback_state = session_state.clone();

    let start_agent_id = session_state.main_agent_state.agent_type.clone();
    let mut start_chunk = serde_json::Map::new();
    start_chunk.insert("type".to_string(), json!("start"));
    if let Some(agent_id) = &start_agent_id {
        start_chunk.insert("agentId".to_string(), json!(agent_id));
    }
    start_chunk.insert(
        "messageHistoryLength".to_string(),
        json!(session_state.main_agent_state.message_history.len()),
    );
    send_action(json!({
        "type": "response-chunk",
        "userInputId": prompt_id,
        "chunk": Value::Object(start_chunk),
    }));

    let result = {
        let mut on_chunk = |chunk: Value| {
            send_action(json!({
                "type": "response-chunk",
                "userInputId": prompt_id,
                "chunk": chunk,
            }));
        };
        main_prompt(MainPromptRequest {
            agent_id,
            cost_mode,
            prompt,
            content,
            prompt_id: prompt_id.clone(),
            prompt_params,
            fingerprint_id,
            session_state,
            local_agent_templates: &local_agent_templates,
            runner,
            on_response_chunk: &mut on_chunk,
        })
        .await
    };

    let (session_state, output) = match result {
        Ok(result) => (result.session_state, result.output),
        Err(error) => {
            let message = error.message;
            let output = json!({"type": "error", "message": message});
            // Report the prompt failure as the output; keep the session state
            // as it was before the loop ran.
            return MainPromptResult {
                session_state: fallback_state,
                output,
            };
        }
    };

    let finish_agent_id = session_state.main_agent_state.agent_type.clone();
    let mut finish_chunk = serde_json::Map::new();
    finish_chunk.insert("type".to_string(), json!("finish"));
    if let Some(agent_id) = &finish_agent_id {
        finish_chunk.insert("agentId".to_string(), json!(agent_id));
    }
    finish_chunk.insert(
        "totalCost".to_string(),
        json!(session_state.main_agent_state.credits_used),
    );
    send_action(json!({
        "type": "response-chunk",
        "userInputId": prompt_id,
        "chunk": Value::Object(finish_chunk),
    }));

    send_action(json!({
        "type": "prompt-response",
        "promptId": prompt_id,
        "sessionState": session_state_json(&session_state),
        "toolCalls": [],
        "toolResults": [],
        "output": output,
    }));

    MainPromptResult {
        session_state,
        output,
    }
}

/// Session state in the host action shape.
pub fn session_state_json(session_state: &MainPromptSessionState) -> Value {
    json!({
        "fileContext": file_context_json(&session_state.file_context),
        "mainAgentState": agent_state_json(&session_state.main_agent_state),
    })
}

fn file_context_json(context: &ProjectFileContext) -> Value {
    json!({
        "projectRoot": context.project_root,
        "cwd": context.cwd,
        "fileTree": file_tree_json(&context.file_tree),
        "fileTokenScores": context.file_token_scores,
    })
}

fn file_tree_json(nodes: &[crate::project_file_tree::FileTreeNode]) -> Value {
    Value::Array(
        nodes
            .iter()
            .map(|node| {
                json!({
                    "name": node.name,
                    "type": match node.kind {
                        crate::project_file_tree::FileNodeKind::File => "file",
                        crate::project_file_tree::FileNodeKind::Directory => "directory",
                    },
                    "filePath": node.file_path,
                    "lastReadTime": node.last_read_time,
                    "children": file_tree_json(&node.children),
                })
            })
            .collect(),
    )
}

pub fn agent_state_json(state: &AgentState) -> Value {
    json!({
        "agentId": state.agent_id,
        "parentId": state.parent_id,
        "agentType": state.agent_type,
        "messageHistory": state.message_history,
        "output": state.output,
        "runId": state.run_id,
        "ancestorRunIds": state.ancestor_run_ids,
        "systemPrompt": state.system_prompt,
        "toolDefinitions": state.tool_definitions,
        "stepsRemaining": state.steps_remaining,
        "creditsUsed": state.credits_used,
        "directCreditsUsed": state.direct_credits_used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    struct FakeLoop {
        seen_agent_type: Option<String>,
    }

    #[async_trait(?Send)]
    impl MainPromptLoop for FakeLoop {
        async fn run(
            &mut self,
            request: MainPromptLoopRequest,
            on_response_chunk: &mut dyn FnMut(Value),
        ) -> Result<MainPromptLoopOutcome, MainPromptError> {
            self.seen_agent_type = request.agent_state.agent_type.clone();
            assert_eq!(request.user_input_id, request.prompt_id);
            assert!(request.ancestor_run_ids.is_empty());
            on_response_chunk(Value::String("hi".to_string()));
            let mut state = request.agent_state;
            state.credits_used = 7;
            Ok(MainPromptLoopOutcome {
                agent_state: state,
                output: json!({"type": "lastMessage", "value": []}),
            })
        }
    }

    fn templates() -> LocalAgentTemplates {
        let mut templates = LocalAgentTemplates::new();
        templates.insert(
            "base",
            AgentTemplate::new(json!({"id": "base", "model": "m"})),
        );
        templates
    }

    #[test]
    fn cost_mode_and_agent_id_select_the_main_agent() {
        let templates = templates();
        assert_eq!(
            resolve_agent_type(None, None, &templates).unwrap(),
            "base"
        );
        assert_eq!(
            resolve_agent_type(None, Some("max"), &templates).unwrap(),
            "base-max"
        );
        assert_eq!(
            resolve_agent_type(None, Some("experimental"), &templates).unwrap(),
            "base2"
        );
        assert_eq!(
            resolve_agent_type(Some("base"), None, &templates).unwrap(),
            "base"
        );
        let error = resolve_agent_type(Some("nope"), None, &templates).unwrap_err();
        assert_eq!(
            error.message,
            "Invalid agent ID: \"nope\". Available agents: base"
        );
    }

    #[tokio::test]
    async fn call_main_prompt_sends_the_full_action_sequence() {
        let mut actions = Vec::new();
        let mut runner = FakeLoop {
            seen_agent_type: None,
        };
        let mut state = AgentState::new("main");
        state.agent_type = Some("base".to_string());
        state.credits_used = 99;
        state.message_history.push(json!({"role": "user", "content": "old"}));
        let result = {
            let mut send = |action: Value| actions.push(action);
            call_main_prompt(CallMainPromptRequest {
                prompt_id: "p1".to_string(),
                agent_id: None,
                cost_mode: None,
                prompt: "hello".to_string(),
                content: None,
                prompt_params: None,
                fingerprint_id: None,
                session_state: MainPromptSessionState {
                    file_context: ProjectFileContext::default(),
                    main_agent_state: state,
                },
                tool_results: vec![json!({"role": "tool", "toolCallId": "t1", "content": []})],
                send_action: &mut send,
                runner: &mut runner,
            })
            .await
        };
        assert_eq!(runner.seen_agent_type.as_deref(), Some("base"));
        assert_eq!(actions.len(), 4);
        assert_eq!(actions[0]["type"], "response-chunk");
        assert_eq!(actions[0]["chunk"]["type"], "start");
        assert_eq!(actions[0]["chunk"]["messageHistoryLength"], 2);
        assert_eq!(actions[1]["chunk"], "hi");
        assert_eq!(actions[2]["chunk"]["type"], "finish");
        assert_eq!(actions[2]["chunk"]["totalCost"], 7);
        assert_eq!(actions[3]["type"], "prompt-response");
        assert_eq!(actions[3]["output"]["type"], "lastMessage");
        // The prompt-response came last.
        assert_eq!(result.session_state.main_agent_state.credits_used, 7);
        assert_eq!(result.output["type"], "lastMessage");
    }

    #[tokio::test]
    async fn invalid_local_agent_config_sends_prompt_error() {
        let mut actions = Vec::new();
        let mut runner = FakeLoop {
            seen_agent_type: None,
        };
        let mut file_context = ProjectFileContext::default();
        file_context
            .agent_templates
            .insert("bad.json".to_string(), json!({"id": "x"}));
        let session = MainPromptSessionState {
            file_context,
            main_agent_state: AgentState::new("main"),
        };
        let result = {
            let mut send = |action: Value| actions.push(action);
            call_main_prompt(CallMainPromptRequest {
                prompt_id: "p1".to_string(),
                agent_id: None,
                cost_mode: None,
                prompt: "hello".to_string(),
                content: None,
                prompt_params: None,
                fingerprint_id: None,
                session_state: session,
                tool_results: Vec::new(),
                send_action: &mut send,
                runner: &mut runner,
            })
            .await
        };
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0]["type"], "prompt-error");
        assert!(actions[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("Invalid agent config: Agent \"x\": Schema validation failed"));
        assert_eq!(result.output["type"], "error");
        assert!(runner.seen_agent_type.is_none());
    }
}
