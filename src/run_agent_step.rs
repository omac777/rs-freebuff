//! One agent step: build the step prompt, send the model request, run the
//! response through `process_stream`, apply the loop guards and nudges, and
//! decide whether the turn ends. Ported from `runAgentStep` in
//! `packages/agent-runtime/src/run-agent-step.ts`.

use serde_json::{Value, json};

use crate::agent_output::get_last_assistant_turn_messages;
use crate::agent_state::{AgentState, ToolMessage};
use crate::agent_template::{AgentTemplate, LocalAgentTemplates};
use crate::agent_registry::AgentTemplateRegistry;
use crate::context_token_count::estimate_context_tokens;
use crate::file_context::ProjectFileContext;
use crate::file_edit_loop::{
    FILE_EDIT_LOOP_RECOVERY_MESSAGE, FILE_EDIT_LOOP_RECOVERY_TAG,
    FILE_EDIT_LOOP_RECOVERY_THRESHOLD, FILE_EDIT_LOOP_STOP_THRESHOLD,
    FILE_EDIT_LOOP_VARIED_RECOVERY_MESSAGE, FILE_EDIT_LOOP_VARIED_STOP_THRESHOLD,
    FileEditLoopError, is_file_edit_loop_tool, trailing_identical_rejected_edits,
    trailing_rejected_edits_to_same_files,
};
use crate::messages::{drop_unanswered_tool_calls, expire_messages, with_system_tags};
use crate::nudges::{
    EMPTY_FINAL_REPLY_MESSAGE, EMPTY_FINAL_REPLY_TAG, FOLLOWUP_TODO_NUDGE_TAG,
    FollowupTodoNudgeDecision, SUGGEST_PROMPTS_BEFORE_ANSWER_MESSAGE,
    SUGGEST_PROMPTS_BEFORE_ANSWER_TAG, TODO_PROGRESS_REMINDER_TAG, decide_followup_todo_nudge,
    decide_todo_progress_reminder, ends_on_empty_final_reply,
    ends_on_suggest_prompts_before_answer,
};
use crate::process_stream::{ProcessStreamRequest, process_stream};
use crate::prompt_agent_stream::{AgentStreamRequest, AgentStreamRequestInput, get_agent_stream_from_template};
use crate::prompt_format::{PromptType, get_agent_prompt};
use crate::think_tags::is_think_only_response;
use crate::todo_loop::{
    TODO_LOOP_RECOVERY_TAG, TODO_LOOP_RECOVERY_THRESHOLD, TODO_LOOP_STOP_THRESHOLD, TodoLoopError,
    todo_loop_recovery_message, trailing_identical_todo_calls,
};
use crate::token_counter::{count_tokens, count_tokens_json, count_tokens_messages};
use crate::tools::schema::to_token_count_input_schema;
use crate::tools::tool_executor::ToolEvent;
use crate::tools::web::WebToolContext;
use crate::tools::ToolExecutor;
use crate::tool_images::cap_tool_result_images;

pub const STEP_WARNING_MESSAGE: &str = "I've made quite a few responses in a row. Let me pause here to make sure we're still on the right track. Please let me know if you'd like me to continue or if you'd like to guide me in a different direction.";

/// Tools that change nothing the model has to read back: they never force
/// another step by themselves.
pub const TOOLS_WHICH_WONT_FORCE_NEXT_STEP: [&str; 11] = [
    "think_deeply",
    "set_output",
    "set_messages",
    "add_message",
    "update_subgoal",
    "create_plan",
    "render_ui",
    "suggest_followups",
    "suggest_prompts",
    "task_completed",
    "report_project_profile",
];

/// Claude 4.6 and later reject requests whose last message is an assistant
/// message.
pub fn supports_assistant_prefill(model: &str) -> bool {
    let Some(rest) = model.find("claude-") else {
        return true;
    };
    let after = &model[rest + "claude-".len()..];
    // Skip an optional word prefix such as "sonnet-".
    let digits_start = after.find(|ch: char| ch.is_ascii_digit());
    let Some(digits_start) = digits_start else {
        return true;
    };
    let digits = &after[digits_start..];
    let version_text: String = digits
        .chars()
        .take_while(|ch| ch.is_ascii_digit() || *ch == '.' || *ch == '-')
        .collect();
    let version = version_text.replace('-', ".");
    match version.parse::<f64>() {
        Ok(version) => version < 4.6,
        Err(_) => true,
    }
}

/// Cache control is supported on OpenAI and Anthropic models and unknown
/// models stay without it.
pub fn supports_cache_control(model: &str) -> bool {
    model.starts_with("openai/") || model.starts_with("anthropic/")
}

/// A model stream for one step. Produces chunks through `ModelStreamSource`.
#[async_trait::async_trait(?Send)]
pub trait StepModel {
    async fn stream(
        &mut self,
        request: AgentStreamRequest,
    ) -> Box<dyn crate::process_stream::ModelStreamSource>;
    /// The `n > 1` path: returns the raw response string, or None when
    /// aborted. The default reports it as unsupported.
    async fn prompt_n(&mut self, _request: AgentStreamRequest, _n: u32) -> Result<Option<String>, String> {
        Err("Multiple responses are not supported by this model runner".to_string())
    }
}

/// The error kinds a step can fail with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepFailure {
    TodoLoop,
    FileEditLoop,
    Stream(String),
}

impl StepFailure {
    pub fn message(&self) -> String {
        match self {
            Self::TodoLoop => TodoLoopError.to_string(),
            Self::FileEditLoop => FileEditLoopError.to_string(),
            Self::Stream(message) => message.clone(),
        }
    }
}

pub struct RunAgentStepParams<'a> {
    pub api_key: &'a str,
    pub client_session_id: &'a str,
    pub cost_mode: Option<&'a str>,
    pub fingerprint_id: &'a str,
    pub user_id: Option<&'a str>,
    pub user_input_id: &'a str,
    pub agent_type: String,
    pub agent_template: AgentTemplate,
    pub agent_state: AgentState,
    pub file_context: ProjectFileContext,
    pub local_agent_templates: LocalAgentTemplates,
    pub system: String,
    pub n: Option<u32>,
    pub tools: Vec<crate::agent_stream::FunctionTool>,
    /// Extra tool definitions from the file context (custom and MCP tools).
    pub additional_tool_definitions: std::collections::BTreeMap<String, Value>,
    pub model_runner: &'a mut dyn StepModel,
    pub executor: &'a ToolExecutor,
    pub web: &'a WebToolContext,
    pub root_only_spawning: bool,
    pub context_budget: Option<usize>,
    pub on_response_chunk: &'a mut dyn FnMut(Value),
}

#[derive(Debug, Clone)]
pub struct RunAgentStepResult {
    pub agent_state: AgentState,
    pub full_response: String,
    pub should_end_turn: bool,
    pub message_id: Option<String>,
    pub n_responses: Option<Vec<String>>,
    pub used_work_tools: bool,
    pub step_tool_calls: Vec<Value>,
    pub step_tool_results: Vec<ToolMessage>,
}

fn tools_for_context_estimate(definitions: &std::collections::BTreeMap<String, Value>) -> Vec<Value> {
    definitions
        .iter()
        .map(|(name, definition)| {
            let mut entry = serde_json::Map::new();
            entry.insert("name".to_string(), json!(name));
            if let Some(description) = definition.get("description").and_then(Value::as_str)
                && !description.is_empty()
            {
                entry.insert("description".to_string(), json!(description));
            }
            entry.insert(
                "input_schema".to_string(),
                to_token_count_input_schema(definition.get("inputSchema"))
                    .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            );
            Value::Object(entry)
        })
        .collect()
}

fn tool_names_from_calls(tool_calls: &[Value]) -> Vec<String> {
    tool_calls
        .iter()
        .filter_map(|call| call.get("toolName").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

fn tool_names_from_results(results: &[ToolMessage]) -> Vec<String> {
    results
        .iter()
        .map(|result| result.tool_name.clone())
        .collect()
}

fn user_message(content: String, tags: &[&str], time_to_live: Option<&str>, keep: bool) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("role".to_string(), json!("user"));
    object.insert("content".to_string(), json!(content));
    object.insert("tags".to_string(), json!(tags));
    if let Some(ttl) = time_to_live {
        object.insert("timeToLive".to_string(), json!(ttl));
    }
    if keep {
        object.insert("keepDuringTruncation".to_string(), json!(true));
    }
    Value::Object(object)
}

fn parse_n_responses(raw: &str, n: u32) -> Result<Vec<String>, String> {
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw)
        && items.iter().all(Value::is_string)
    {
        return Ok(items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect());
    }
    if n > 1 {
        let prefix: String = raw.chars().take(50).collect();
        return Err(format!(
            "Expected JSON array response from LLM when n > 1, got non-array: {prefix}"
        ));
    }
    Ok(vec![raw.to_string()])
}

/// Run one step of the agent loop.
pub async fn run_agent_step(params: RunAgentStepParams<'_>) -> Result<RunAgentStepResult, StepFailure> {
    let RunAgentStepParams {
        api_key,
        client_session_id,
        cost_mode,
        fingerprint_id,
        user_id,
        user_input_id,
        agent_type,
        agent_template,
        mut agent_state,
        file_context,
        local_agent_templates,
        system,
        n,
        tools,
        additional_tool_definitions,
        model_runner,
        executor,
        web,
        root_only_spawning,
        context_budget,
        on_response_chunk,
    } = params;

    if agent_state.steps_remaining.is_some_and(|steps| steps == 0) {
        (on_response_chunk)(Value::String(format!("{STEP_WARNING_MESSAGE}\n\n")));
        let mut history = expire_messages(&agent_state.message_history, "userPrompt");
        history.push(user_message(
            with_system_tags(
                "The assistant has responded too many times in a row. The assistant's turn has automatically been ended. The maximum number of responses can be configured via maxAgentSteps.",
            ),
            &[],
            None,
            false,
        ));
        agent_state.message_history = history;
        return Ok(RunAgentStepResult {
            agent_state,
            full_response: STEP_WARNING_MESSAGE.to_string(),
            should_end_turn: true,
            message_id: None,
            n_responses: None,
            used_work_tools: false,
            step_tool_calls: Vec::new(),
            step_tool_results: Vec::new(),
        });
    }

    let mut registry_templates = local_agent_templates.clone();
    registry_templates.insert(
        agent_template.id(),
        agent_template.clone(),
    );
    let registry = AgentTemplateRegistry::new(
        Box::new(|_| None),
        None,
        None,
        None,
    )
    .with_local_templates(registry_templates);

    let step_prompt = get_agent_prompt(
        &agent_template,
        PromptType::StepPrompt,
        &file_context,
        &agent_state,
        &registry,
        false,
    )
    .await;

    let mut history = expire_messages(&agent_state.message_history, "agentStep");
    history = drop_unanswered_tool_calls(&history);
    history = cap_tool_result_images(&history);
    if let Some(step_prompt) = &step_prompt
        && !step_prompt.is_empty()
    {
        history.push(user_message(
            step_prompt.clone(),
            &["STEP_PROMPT"],
            Some("agentStep"),
            true,
        ));
    }
    agent_state.message_history = history;

    let model = agent_template.model().unwrap_or_default().to_string();
    let last_is_assistant = agent_state
        .message_history
        .last()
        .and_then(|message| message.get("role"))
        .and_then(Value::as_str)
        == Some("assistant");
    if last_is_assistant && !supports_assistant_prefill(&model) {
        agent_state.message_history.push(user_message(
            with_system_tags("Continue from where you left off."),
            &[],
            Some("agentStep"),
            true,
        ));
    }

    let run_id = agent_state.run_id.clone().unwrap_or_default();
    let mut request_messages = vec![json!({"role": "system", "content": system})];
    request_messages.extend(agent_state.message_history.iter().cloned());
    let include_cache_control = Some(supports_cache_control(&model));
    let build_request = |messages: Vec<Value>| {
        get_agent_stream_from_template(AgentStreamRequestInput {
            agent_id: if agent_state.parent_id.is_some() {
                Some(agent_state.agent_id.as_str())
            } else {
                None
            },
            api_key,
            client_session_id,
            cost_mode,
            extra_codebuff_metadata: None,
            fingerprint_id,
            include_cache_control,
            local_agent_templates: local_agent_templates.clone(),
            messages,
            run_id: &run_id,
            template: &agent_template,
            tools: tools.clone(),
            tool_choice: None,
            max_output_tokens: None,
            user_id,
            user_input_id,
            cache_debug_correlation: None,
            provider_options: None,
        })
    };

    if let Some(n) = n {
        let request = build_request(request_messages);
        let raw = model_runner
            .prompt_n(request, n)
            .await
            .map_err(StepFailure::Stream)?
            .unwrap_or_default();
        let responses = parse_n_responses(&raw, n).map_err(StepFailure::Stream)?;
        agent_state.message_history = expire_messages(&agent_state.message_history, "agentStep");
        return Ok(RunAgentStepResult {
            agent_state,
            full_response: raw,
            should_end_turn: false,
            message_id: None,
            n_responses: Some(responses),
            used_work_tools: false,
            step_tool_calls: Vec::new(),
            step_tool_results: Vec::new(),
        });
    }

    // Additional tool definitions (custom tools and MCP tools) join the
    // agent's own definitions for this step's context estimate.
    if !additional_tool_definitions.is_empty() {
        for (name, definition) in &additional_tool_definitions {
            agent_state
                .tool_definitions
                .entry(name.clone())
                .or_insert_with(|| definition.clone());
        }
    }
    let context_tools = Value::Array(tools_for_context_estimate(&agent_state.tool_definitions));
    let input_history = agent_state.message_history.clone();

    let request = build_request(request_messages);
    let mut source = model_runner.stream(request).await;
    let tool_result = process_stream(ProcessStreamRequest {
        source: source.as_mut(),
        executor,
        web,
        agent_state: &mut agent_state,
        agent_template: &agent_template,
        root_only_spawning,
        context_budget,
        on_response_chunk,
    })
    .await
    .map_err(StepFailure::Stream);

    // A receipt is a baseline for the request that produced it, never for a
    // history an inline agent replaced.
    let history_unchanged = agent_state
        .message_history
        .iter()
        .zip(input_history.iter())
        .all(|(after, before)| after == before);
    if !history_unchanged {
        agent_state.context_token_baseline = None;
    }
    let _ = count_tokens_messages(&input_history);
    agent_state.context_token_count = estimate_context_tokens(
        &agent_state,
        &system,
        &context_tools,
        Some(&model),
    ) as u64;

    let stream_result = tool_result?;
    let full_response = stream_result.full_response;
    let had_tool_call_error = stream_result.had_tool_call_error;
    let message_id = stream_result.message_id;
    let tool_calls = stream_result.tool_calls;
    let tool_results = stream_result.tool_results;
    let call_names = tool_names_from_calls(&tool_calls);
    let result_names = tool_names_from_results(&tool_results);

    // A successful no-op is not progress: repeating the same to-do list.
    if !had_tool_call_error
        && !call_names.is_empty()
        && call_names.iter().all(|name| name == "write_todos")
    {
        let consecutive = trailing_identical_todo_calls(&agent_state.message_history);
        if consecutive >= TODO_LOOP_RECOVERY_THRESHOLD {
            if consecutive >= TODO_LOOP_STOP_THRESHOLD {
                return Err(StepFailure::TodoLoop);
            }
            agent_state.message_history.push(user_message(
                with_system_tags(&todo_loop_recovery_message(&agent_template.tool_names())),
                &[TODO_LOOP_RECOVERY_TAG],
                None,
                false,
            ));
        }
    }

    let near_miss = if call_names
        .iter()
        .any(|name| is_file_edit_loop_tool(name))
    {
        trailing_rejected_edits_to_same_files(
            &agent_state.message_history,
            FILE_EDIT_LOOP_VARIED_STOP_THRESHOLD,
        )
    } else {
        None
    };

    let mut file_edit_loop_guided = false;
    if !had_tool_call_error
        && !call_names.is_empty()
        && call_names.iter().all(|name| is_file_edit_loop_tool(name))
    {
        let consecutive = trailing_identical_rejected_edits(&agent_state.message_history);
        if consecutive >= FILE_EDIT_LOOP_RECOVERY_THRESHOLD {
            if consecutive >= FILE_EDIT_LOOP_STOP_THRESHOLD {
                return Err(StepFailure::FileEditLoop);
            }
            agent_state.message_history.push(user_message(
                with_system_tags(FILE_EDIT_LOOP_RECOVERY_MESSAGE),
                &[FILE_EDIT_LOOP_RECOVERY_TAG],
                None,
                false,
            ));
            file_edit_loop_guided = true;
        }
    }
    if let Some(near_miss) = &near_miss {
        if near_miss.consecutive >= FILE_EDIT_LOOP_VARIED_STOP_THRESHOLD {
            return Err(StepFailure::FileEditLoop);
        }
        if near_miss.consecutive == FILE_EDIT_LOOP_STOP_THRESHOLD && !file_edit_loop_guided {
            agent_state.message_history.push(user_message(
                with_system_tags(FILE_EDIT_LOOP_VARIED_RECOVERY_MESSAGE),
                &[FILE_EDIT_LOOP_RECOVERY_TAG],
                None,
                false,
            ));
        }
    }

    agent_state.message_history = expire_messages(&agent_state.message_history, "agentStep");

    let has_no_tool_results = call_names
        .iter()
        .all(|name| TOOLS_WHICH_WONT_FORCE_NEXT_STEP.contains(&name.as_str()))
        && result_names
            .iter()
            .all(|name| TOOLS_WHICH_WONT_FORCE_NEXT_STEP.contains(&name.as_str()))
        && !had_tool_call_error;
    let has_task_completed = call_names
        .iter()
        .any(|name| name == "task_completed" || name == "end_turn");
    let is_think_only = has_no_tool_results && is_think_only_response(&full_response);
    let requires_explicit_completion = agent_template
        .tool_names()
        .iter()
        .any(|name| name == "task_completed");

    let mut should_end_turn = if requires_explicit_completion {
        !had_tool_call_error && has_task_completed
    } else {
        !had_tool_call_error
            && (has_task_completed || (has_no_tool_results && !is_think_only))
    };

    if should_end_turn
        && !has_task_completed
        && call_names.iter().any(|name| name == "suggest_followups")
        && let Some(FollowupTodoNudgeDecision::Nudge { message, .. }) =
            decide_followup_todo_nudge(&agent_state.message_history)
    {
        agent_state.message_history.push(user_message(
            with_system_tags(&message),
            &[FOLLOWUP_TODO_NUDGE_TAG],
            None,
            false,
        ));
        should_end_turn = false;
    }

    if should_end_turn
        && !has_task_completed
        && ends_on_suggest_prompts_before_answer(
            &call_names,
            &full_response,
            &agent_state.message_history,
        )
    {
        agent_state.message_history.push(user_message(
            with_system_tags(SUGGEST_PROMPTS_BEFORE_ANSWER_MESSAGE),
            &[SUGGEST_PROMPTS_BEFORE_ANSWER_TAG],
            None,
            false,
        ));
        should_end_turn = false;
    }

    if should_end_turn
        && !has_task_completed
        && agent_state.parent_id.is_none()
        && ends_on_empty_final_reply(
            &call_names,
            &full_response,
            &agent_state.message_history,
        )
    {
        agent_state.message_history.push(user_message(
            with_system_tags(EMPTY_FINAL_REPLY_MESSAGE),
            &[EMPTY_FINAL_REPLY_TAG],
            None,
            false,
        ));
        should_end_turn = false;
    }

    if !should_end_turn
        && let Some(reminder) = decide_todo_progress_reminder(&agent_state.message_history)
    {
        agent_state.message_history.push(user_message(
            with_system_tags(&reminder.message),
            &[TODO_PROGRESS_REMINDER_TAG],
            None,
            false,
        ));
    }

    if let Some(steps) = agent_state.steps_remaining.as_mut() {
        *steps = steps.saturating_sub(1);
    }

    let used_work_tools = call_names
        .iter()
        .any(|name| matches!(name.as_str(), "run_terminal_command" | "write_file" | "str_replace"));
    let _ = (
        &agent_type,
        get_last_assistant_turn_messages,
        count_tokens(&system),
        count_tokens_json(&context_tools),
        ToolEvent::Error,
    );

    Ok(RunAgentStepResult {
        agent_state,
        full_response,
        should_end_turn,
        message_id,
        n_responses: None,
        used_work_tools,
        step_tool_calls: tool_calls,
        step_tool_results: tool_results,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process_stream::ModelStreamSource;
    use crate::stream_chunk::{StreamChunk, ToolCallChunk};

    struct SimpleSource {
        chunks: std::collections::VecDeque<StreamChunk>,
    }

    #[async_trait::async_trait(?Send)]
    impl ModelStreamSource for SimpleSource {
        async fn next_chunk(&mut self) -> Option<StreamChunk> {
            self.chunks.pop_front()
        }
        fn finish_reason(&self) -> Option<String> {
            Some("stop".to_string())
        }
        fn message_id(&self) -> Option<String> {
            Some("m1".to_string())
        }
    }

    struct TestModel {
        chunks: Vec<StreamChunk>,
        requests: Vec<AgentStreamRequest>,
    }

    #[async_trait::async_trait(?Send)]
    impl StepModel for TestModel {
        async fn stream(&mut self, request: AgentStreamRequest) -> Box<dyn ModelStreamSource> {
            self.requests.push(request);
            Box::new(SimpleSource {
                chunks: self.chunks.clone().into(),
            })
        }
    }

    fn template(raw: Value) -> AgentTemplate {
        AgentTemplate::new(raw)
    }

    #[tokio::test]
    async fn model_capability_checks() {
        assert!(!supports_assistant_prefill("anthropic/claude-sonnet-4.6"));
        assert!(!supports_assistant_prefill("anthropic/claude-opus-4.7"));
        assert!(supports_assistant_prefill("anthropic/claude-sonnet-4.5"));
        assert!(supports_assistant_prefill("deepseek/v4"));
        assert!(supports_cache_control("openai/gpt-5"));
        assert!(supports_cache_control("anthropic/claude-sonnet-4.5"));
        assert!(!supports_cache_control("deepseek/v4"));
    }

    #[tokio::test]
    async fn step_with_text_ends_the_turn() {
        let temp = std::env::temp_dir().join("freebuff-run-agent-step-test");
        let executor = ToolExecutor::new(&temp);
        let web = WebToolContext::disabled();
        let mut state = AgentState::new("agent-1");
        state.steps_remaining = Some(3);
        state
            .message_history
            .push(json!({"role": "user", "content": "hi", "tags": ["USER_PROMPT"]}));
        let mut model = TestModel {
            chunks: vec![StreamChunk::Text {
                text: "Hello".to_string(),
                agent_id: None,
            }],
            requests: Vec::new(),
        };
        let mut events = Vec::new();
        let result = {
            let mut write = |event: Value| events.push(event);
            run_agent_step(RunAgentStepParams {
                api_key: "key",
                client_session_id: "s",
                cost_mode: None,
                fingerprint_id: "fp",
                user_id: None,
                user_input_id: "input-1",
                agent_type: "base".to_string(),
                agent_template: template(json!({
                    "id": "base",
                    "model": "deepseek/v4",
                    "toolNames": [],
                    "stepPrompt": "Step prompt",
                })),
                agent_state: state,
                file_context: ProjectFileContext::default(),
                local_agent_templates: LocalAgentTemplates::new(),
                system: "system".to_string(),
                n: None,
                tools: Vec::new(),
                additional_tool_definitions: Default::default(),
                model_runner: &mut model,
                executor: &executor,
                web: &web,
                root_only_spawning: false,
                context_budget: None,
                on_response_chunk: &mut write,
            })
            .await
        }
        .unwrap();
        assert!(result.should_end_turn);
        assert_eq!(result.full_response, "Hello");
        assert_eq!(result.message_id.as_deref(), Some("m1"));
        assert_eq!(result.agent_state.steps_remaining, Some(2));
        assert_eq!(model.requests.len(), 1);
        // The request ends with the step prompt and starts with the system message.
        let messages = &model.requests[0].messages;
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages.last().unwrap()["tags"][0], "STEP_PROMPT");
        assert!(result.agent_state.message_history.iter().any(|message| {
            message["role"] == "assistant" && message["content"][0]["text"] == "Hello"
        }));
    }

    #[tokio::test]
    async fn step_ceiling_ends_turn_with_warning() {
        let temp = std::env::temp_dir().join("freebuff-run-agent-step-test-2");
        let executor = ToolExecutor::new(&temp);
        let web = WebToolContext::disabled();
        let mut state = AgentState::new("agent-1");
        state.steps_remaining = Some(0);
        let mut model = TestModel {
            chunks: Vec::new(),
            requests: Vec::new(),
        };
        let mut events = Vec::new();
        let result = {
            let mut write = |event: Value| events.push(event);
            run_agent_step(RunAgentStepParams {
                api_key: "key",
                client_session_id: "s",
                cost_mode: None,
                fingerprint_id: "fp",
                user_id: None,
                user_input_id: "input-1",
                agent_type: "base".to_string(),
                agent_template: template(json!({"id": "base", "model": "m"})),
                agent_state: state,
                file_context: ProjectFileContext::default(),
                local_agent_templates: LocalAgentTemplates::new(),
                system: "system".to_string(),
                n: None,
                tools: Vec::new(),
                additional_tool_definitions: Default::default(),
                model_runner: &mut model,
                executor: &executor,
                web: &web,
                root_only_spawning: false,
                context_budget: None,
                on_response_chunk: &mut write,
            })
            .await
        }
        .unwrap();
        assert!(result.should_end_turn);
        assert_eq!(result.full_response, STEP_WARNING_MESSAGE);
        assert!(events[0].as_str().unwrap().starts_with(STEP_WARNING_MESSAGE));
        assert!(model.requests.is_empty());
        assert!(result.agent_state.message_history[0]["content"]
            .as_str()
            .unwrap()
            .contains("too many times in a row"));
    }

    #[tokio::test]
    async fn root_empty_reply_gets_one_more_step() {
        let temp = std::env::temp_dir().join("freebuff-run-agent-step-test-3");
        let executor = ToolExecutor::new(&temp);
        let web = WebToolContext::disabled();
        let mut state = AgentState::new("agent-1");
        state.steps_remaining = Some(3);
        state
            .message_history
            .push(json!({"role": "user", "content": "hi", "tags": ["USER_PROMPT"]}));
        let mut model = TestModel {
            chunks: vec![StreamChunk::ToolCall(ToolCallChunk {
                tool_call_id: "c".to_string(),
                tool_name: "render_ui".to_string(),
                input: json!({}),
                provider_options: None,
            })],
            requests: Vec::new(),
        };
        let mut events = Vec::new();
        let result = {
            let mut write = |event: Value| events.push(event);
            run_agent_step(RunAgentStepParams {
                api_key: "key",
                client_session_id: "s",
                cost_mode: None,
                fingerprint_id: "fp",
                user_id: None,
                user_input_id: "input-1",
                agent_type: "base".to_string(),
                agent_template: template(json!({
                    "id": "base",
                    "model": "deepseek/v4",
                    "toolNames": ["render_ui"],
                })),
                agent_state: state,
                file_context: ProjectFileContext::default(),
                local_agent_templates: LocalAgentTemplates::new(),
                system: "system".to_string(),
                n: None,
                tools: Vec::new(),
                additional_tool_definitions: Default::default(),
                model_runner: &mut model,
                executor: &executor,
                web: &web,
                root_only_spawning: false,
                context_budget: None,
                on_response_chunk: &mut write,
            })
            .await
        }
        .unwrap();
        // render_ui does not force a step, the reply has no text, so the root
        // gets one more step with the EMPTY_FINAL_REPLY note.
        assert!(!result.should_end_turn);
        assert!(result.agent_state.message_history.iter().any(|message| {
            message["tags"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|tag| tag == EMPTY_FINAL_REPLY_TAG))
        }));
    }
}
