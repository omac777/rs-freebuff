//! One model response from stream chunks to finished message history, with
//! think-tag splitting, XML tool-call parsing, tool execution, response caps,
//! and recovery notes. Ported from `processStream` and
//! `processStreamWithTools` in
//! `packages/agent-runtime/src/tools/stream-parser.ts`.

use serde_json::{Map, Value, json};

use crate::agent_state::{AgentState, ToolMessage};
use crate::agent_template::AgentTemplate;
use crate::compact_id::generate_compact_id;
use crate::messages::with_system_tags;
use crate::nudges::{MAX_FOLLOWUP_SUGGESTION_CALLS_PER_RESPONSE, is_followup_suggestion_tool};
use crate::stream_chunk::{StreamChunk, ToolCallChunk};
use crate::stream_parser::{
    FOLLOWUP_SUGGESTION_LIMIT_MESSAGE, FOLLOWUP_SUGGESTION_LIMIT_TAG, MAX_CONSECUTIVE_STREAM_RECOVERIES,
    MAX_TOOL_CALLS_PER_RESPONSE, TOOL_CALL_LIMIT_MESSAGE, TOOL_CALL_LIMIT_TAG, recovery_for_source,
    recovery_give_up_message, trailing_stream_recovery_streak,
};
use crate::stream_xml_parser::{StreamParserState, create_stream_parser_state, parse_stream_chunk};
use crate::think_tag_stream::{
    ThinkStreamSegment, ThinkTagStream, implicit_open_for_history,
};
use crate::tools::tool_executor::{ExecuteToolCallRequest, ToolEvent, execute_tool_call};
use crate::tools::tool_input_stream::{ToolInputEvent, ToolInputStream};
use crate::tools::web::WebToolContext;
use crate::tools::{ToolExecutor, ToolOutputPart};

/// A provider stream for one response. The caller opens it and drives it by
/// pulling chunks.
#[async_trait::async_trait(?Send)]
pub trait ModelStreamSource {
    async fn next_chunk(&mut self) -> Option<StreamChunk>;
    fn finish_reason(&self) -> Option<String>;
    /// Stop reading: the response was cut off by a cap or recovery limit.
    fn stop(&mut self) {}
    fn message_id(&self) -> Option<String> {
        None
    }
}

/// Inputs for one processed response.
pub struct ProcessStreamRequest<'a> {
    pub source: &'a mut dyn ModelStreamSource,
    pub executor: &'a ToolExecutor,
    pub web: &'a WebToolContext,
    pub agent_state: &'a mut AgentState,
    pub agent_template: &'a AgentTemplate,
    pub root_only_spawning: bool,
    pub context_budget: Option<usize>,
    /// Receives response events: `Value::String` for visible text deltas and
    /// JSON objects for typed events (`reasoning_delta`, `tool_input`,
    /// `tool_call`, `tool_result`, `error`).
    pub on_response_chunk: &'a mut dyn FnMut(Value),
}

#[derive(Debug, Clone, Default)]
pub struct ProcessStreamResult {
    pub full_response: String,
    pub had_tool_call_error: bool,
    pub message_id: Option<String>,
    pub saw_stream_recovery: bool,
    pub tool_calls: Vec<Value>,
    pub tool_results: Vec<ToolMessage>,
}

struct ToolCallRecord {
    tool_call_id: String,
    tool_name: String,
    input: Value,
    provider_options: Option<Value>,
    has_result: bool,
}

struct StreamRunner<'a> {
    source: &'a mut dyn ModelStreamSource,
    executor: &'a ToolExecutor,
    web: &'a WebToolContext,
    agent_state: &'a mut AgentState,
    agent_tool_names: Vec<String>,
    root_only_spawning: bool,
    context_budget: Option<usize>,
    on_response_chunk: &'a mut dyn FnMut(Value),
    finish_reason: Option<String>,
    think: ThinkTagStream,
    xml_state: StreamParserState,
    tool_inputs: ToolInputStream,
    text_buffer: String,
    full_response_chunks: Vec<String>,
    assistant_messages: Vec<Value>,
    tool_records: Vec<ToolCallRecord>,
    history_tool_results: Vec<Value>,
    error_messages: Vec<Value>,
    tool_calls_json: Vec<Value>,
    tool_results: Vec<ToolMessage>,
    had_tool_call_error: bool,
    saw_stream_recovery: bool,
    saw_tool_call: bool,
    followup_suggestion_calls: usize,
    followup_limit_hit: bool,
    tool_calls_in_response: usize,
    tool_call_limit_hit: bool,
    cutoff: bool,
    fail: Option<String>,
}

impl<'a> StreamRunner<'a> {
    fn emit(&mut self, event: Value) {
        (self.on_response_chunk)(event);
    }

    fn emit_text_segments(&mut self, segments: Vec<ThinkStreamSegment>) {
        for segment in segments {
            if segment.text().is_empty() {
                continue;
            }
            if segment.is_reasoning() {
                let event = json!({
                    "type": "reasoning_delta",
                    "text": segment.text(),
                    "runId": self.agent_state.run_id,
                    "agentId": self.agent_state.agent_id,
                    "ancestorRunIds": self.agent_state.ancestor_run_ids,
                });
                self.emit(event);
            } else {
                self.emit(Value::String(segment.text().to_string()));
            }
        }
    }

    /// Store the visible text buffered since the last flush as one assistant
    /// message. This is where message history gets its text parts.
    fn flush_text(&mut self) {
        if self.text_buffer.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.text_buffer);
        self.assistant_messages.push(json!({
            "role": "assistant",
            "content": [{"type": "text", "text": text}],
        }));
    }

    fn emit_tool_input(&mut self, event: ToolInputEvent) {
        let mut object = Map::new();
        object.insert("type".to_string(), json!("tool_input"));
        object.insert("inputId".to_string(), json!(event.input_id));
        object.insert("toolName".to_string(), json!(event.tool_name));
        object.insert("delta".to_string(), json!(event.delta));
        object.insert("done".to_string(), json!(event.done));
        object.insert("agentId".to_string(), json!(event.agent_id));
        if let Some(parent) = event.parent_agent_id {
            object.insert("parentAgentId".to_string(), json!(parent));
        }
        self.emit(Value::Object(object));
    }

    fn emit_tool_event(&mut self, event: ToolEvent) {
        match event {
            ToolEvent::ToolCall {
                tool_call_id,
                tool_name,
                input,
                agent_id,
                parent_agent_id,
                include_tool_call,
            } => {
                let mut object = Map::new();
                object.insert("type".to_string(), json!("tool_call"));
                object.insert("toolCallId".to_string(), json!(tool_call_id));
                object.insert("toolName".to_string(), json!(tool_name));
                object.insert("input".to_string(), input);
                object.insert("agentId".to_string(), json!(agent_id));
                if let Some(parent) = parent_agent_id {
                    object.insert("parentAgentId".to_string(), json!(parent));
                }
                if !include_tool_call {
                    object.insert("includeToolCall".to_string(), json!(false));
                }
                self.emit(Value::Object(object));
            }
            ToolEvent::ToolResult {
                tool_call_id,
                tool_name,
                output,
            } => {
                let parts: Vec<Value> = output
                    .iter()
                    .map(|part| match part {
                        ToolOutputPart::Json(value) => json!({"type": "json", "value": value}),
                        ToolOutputPart::Media { data, media_type } => {
                            json!({"type": "media", "data": data, "mediaType": media_type})
                        }
                    })
                    .collect();
                self.emit(json!({
                    "type": "tool_result",
                    "toolCallId": tool_call_id,
                    "toolName": tool_name,
                    "output": parts,
                }));
            }
            ToolEvent::Error(message) => {
                self.emit(json!({"type": "error", "message": message}));
            }
        }
    }

    fn render_reasoning(&mut self, text: &str, provider_options: Option<Value>) {
        let segments = self.think.disarm_implicit_open();
        self.emit_text_segments(segments);
        if !text.is_empty() || provider_options.is_some() {
            let mut part = Map::new();
            part.insert("type".to_string(), json!("reasoning"));
            part.insert("text".to_string(), json!(text));
            if let Some(options) = &provider_options {
                part.insert("providerOptions".to_string(), options.clone());
            }
            match self
                .assistant_messages
                .last_mut()
                .and_then(|message| message.get_mut("content"))
                .and_then(Value::as_array_mut)
                .and_then(|content| content.last_mut())
            {
                Some(last) if last.get("type").and_then(Value::as_str) == Some("reasoning") => {
                    let existing = last
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    last["text"] = json!(format!("{existing}{text}"));
                    if let Some(options) = &provider_options {
                        last["providerOptions"] = options.clone();
                    }
                }
                _ => {
                    self.assistant_messages.push(json!({
                        "role": "assistant",
                        "content": [Value::Object(part)],
                    }));
                }
            }
        }
        self.emit(json!({
            "type": "reasoning_delta",
            "text": text,
            "runId": self.agent_state.run_id,
            "agentId": self.agent_state.agent_id,
            "ancestorRunIds": self.agent_state.ancestor_run_ids,
        }));
    }

    async fn handle_text(&mut self, text: String) {
        let parsed = parse_stream_chunk(&text, &mut self.xml_state);
        if !parsed.filtered_text.is_empty() {
            self.text_buffer.push_str(&parsed.filtered_text);
            let segments = self.think.push(&parsed.filtered_text);
            self.emit_text_segments(segments);
            self.full_response_chunks.push(parsed.filtered_text.clone());
            self.tool_inputs.text(now_millis());
        }
        for call in parsed.tool_calls {
            if self.cutoff {
                break;
            }
            self.flush_text();
            // XML calls generate their own compact id inside execution.
            self.execute_agent_tool(None, &call.tool_name, call.input, None).await;
        }
    }

    /// Execute one model tool call and record its call, result, events, and
    /// history. Enforces the per-response tool-call and follow-up caps.
    async fn execute_agent_tool(
        &mut self,
        provider_tool_call_id: Option<&str>,
        tool_name: &str,
        input: Value,
        provider_options: Option<Value>,
    ) {
        let _ = provider_tool_call_id;
        self.tool_calls_in_response += 1;
        if self.tool_calls_in_response > MAX_TOOL_CALLS_PER_RESPONSE {
            self.tool_call_limit_hit = true;
            self.cutoff = true;
            return;
        }
        if is_followup_suggestion_tool(tool_name) {
            self.followup_suggestion_calls += 1;
            if self.followup_suggestion_calls > MAX_FOLLOWUP_SUGGESTION_CALLS_PER_RESPONSE {
                self.followup_limit_hit = true;
                self.cutoff = true;
                return;
            }
        }
        let tool_call_id = generate_compact_id(None);
        let mut events = Vec::new();
        let outcome = execute_tool_call(
            self.executor,
            self.agent_state,
            self.web,
            ExecuteToolCallRequest {
                tool_name,
                tool_call_id: Some(&tool_call_id),
                input: &input,
                exclude_tool_from_message_history: false,
                agent_tool_names: &self.agent_tool_names,
                root_only_spawning: self.root_only_spawning,
                context_budget: self.context_budget,
            },
            &mut |event| events.push(event),
        )
        .await;
        for event in events {
            self.emit_tool_event(event);
        }
        let Some(call) = outcome.tool_call else {
            return;
        };
        self.saw_tool_call = true;
        self.tool_calls_json.push(json!({
            "toolCallId": tool_call_id,
            "toolName": call.tool_name,
            "input": call.input,
        }));
        let has_result = outcome.history_result.is_some();
        if let Some(result) = outcome.tool_result {
            self.history_tool_results.extend(outcome.history_result.clone());
            self.tool_results.push(result);
        }
        self.tool_records.push(ToolCallRecord {
            tool_call_id,
            tool_name: call.tool_name,
            input: call.input,
            provider_options,
            has_result,
        });
    }

    /// Handle one chunk. Returns `true` when the response was cut off.
    async fn handle_chunk(&mut self, chunk: StreamChunk) -> bool {
        match chunk {
            StreamChunk::Text { text, .. } => {
                self.handle_text(text).await;
            }
            StreamChunk::Reasoning {
                text,
                provider_options,
            } => {
                self.flush_text();
                self.render_reasoning(&text, provider_options);
            }
            StreamChunk::ToolInput {
                id,
                tool_name,
                delta,
            } => {
                self.flush_text();
                let event = self.tool_inputs.delta(&id, &tool_name, &delta);
                self.emit_tool_input(event);
            }
            StreamChunk::ToolCall(ToolCallChunk {
                tool_call_id,
                tool_name,
                input,
                provider_options,
            }) => {
                self.flush_text();
                if let Some(event) = self.tool_inputs.finished(&tool_call_id) {
                    self.emit_tool_input(event);
                }
                self.execute_agent_tool(
                    Some(&tool_call_id),
                    &tool_name,
                    input,
                    provider_options,
                )
                .await;
            }
            StreamChunk::Error {
                message,
                source,
                detail,
            } => {
                self.flush_text();
                let mut object = Map::new();
                object.insert("type".to_string(), json!("error"));
                object.insert("message".to_string(), json!(message));
                if let Some(source) = source {
                    object.insert("source".to_string(), json!(source.as_str()));
                }
                if let Some(detail) = &detail {
                    object.insert("detail".to_string(), json!(detail));
                }
                self.emit(Value::Object(object));
                if let Some(source) = source {
                    let streak = trailing_stream_recovery_streak(&self.agent_state.message_history);
                    if streak.count >= MAX_CONSECUTIVE_STREAM_RECOVERIES {
                        let text = recovery_give_up_message(source, detail.as_deref());
                        self.fail = Some(text);
                        self.cutoff = true;
                        return true;
                    }
                    let (tag, _) = recovery_for_source(source);
                    self.saw_stream_recovery = true;
                    self.had_tool_call_error = true;
                    self.error_messages.push(tagged_user_message(
                        &with_system_tags(&message),
                        &[tag],
                    ));
                } else {
                    self.had_tool_call_error = true;
                    self.error_messages.push(tagged_user_message(
                        &with_system_tags(&format!(
                            "Error during tool call: {message}. Please check the tool name and arguments and try again."
                        )),
                        &["TOOL_CALL_ERROR"],
                    ));
                }
            }
        }
        self.cutoff
    }

    fn finish(&mut self) -> ProcessStreamResult {
        self.flush_text();
        let pending: Vec<ToolInputEvent> = self.tool_inputs.end_all();
        for event in pending {
            self.emit_tool_input(event);
        }
        if self.followup_limit_hit {
            self.error_messages.push(tagged_user_message(
                &with_system_tags(FOLLOWUP_SUGGESTION_LIMIT_MESSAGE),
                &[FOLLOWUP_SUGGESTION_LIMIT_TAG],
            ));
        }
        if self.tool_call_limit_hit {
            self.error_messages.push(tagged_user_message(
                &with_system_tags(TOOL_CALL_LIMIT_MESSAGE),
                &[TOOL_CALL_LIMIT_TAG],
            ));
        }
        let step_completed = self.finish_reason.as_deref().is_some_and(|reason| reason != "length")
            && !self.saw_stream_recovery
            && !self.had_tool_call_error;
        let segments = self.think.flush(step_completed);
        self.emit_text_segments(segments);

        let mut history = std::mem::take(&mut self.agent_state.message_history);
        history.append(&mut self.assistant_messages);
        let tool_call_parts: Vec<Value> = self
            .tool_records
            .iter()
            .filter(|record| record.has_result)
            .map(|record| {
                let mut part = Map::new();
                part.insert("type".to_string(), json!("tool-call"));
                part.insert("toolCallId".to_string(), json!(record.tool_call_id));
                part.insert("toolName".to_string(), json!(record.tool_name));
                part.insert("input".to_string(), record.input.clone());
                if let Some(options) = &record.provider_options {
                    part.insert("providerOptions".to_string(), options.clone());
                }
                Value::Object(part)
            })
            .collect();
        if !tool_call_parts.is_empty() {
            history.push(json!({
                "role": "assistant",
                "content": tool_call_parts,
            }));
        }
        history.append(&mut self.history_tool_results);
        history.append(&mut self.error_messages);
        self.agent_state.message_history = history;

        ProcessStreamResult {
            full_response: self.full_response_chunks.concat(),
            had_tool_call_error: self.had_tool_call_error,
            message_id: self.source.message_id(),
            saw_stream_recovery: self.saw_stream_recovery,
            tool_calls: std::mem::take(&mut self.tool_calls_json),
            tool_results: std::mem::take(&mut self.tool_results),
        }
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn tagged_user_message(content: &str, tags: &[&str]) -> Value {
    json!({
        "role": "user",
        "content": content,
        "tags": tags,
    })
}

/// Read every chunk from `source`, run the tools the model calls, and add the
/// finished turn to `agent_state.message_history`.
///
/// Returns an error when the recovery streak is at its limit; the failure
/// message is meant for the user.
pub async fn process_stream(
    request: ProcessStreamRequest<'_>,
) -> Result<ProcessStreamResult, String> {
    let ProcessStreamRequest {
        source,
        executor,
        web,
        agent_state,
        agent_template,
        root_only_spawning,
        context_budget,
        on_response_chunk,
    } = request;
    let implicit_open = implicit_open_for_history(&agent_state.message_history);
    let agent_tool_names = agent_template.tool_names();
    let mut runner = StreamRunner {
        source,
        executor,
        web,
        agent_state,
        agent_tool_names,
        root_only_spawning,
        context_budget,
        on_response_chunk,
        finish_reason: None,
        think: ThinkTagStream::new(implicit_open),
        xml_state: create_stream_parser_state(),
        tool_inputs: ToolInputStream::new("", None),
        text_buffer: String::new(),
        full_response_chunks: Vec::new(),
        assistant_messages: Vec::new(),
        tool_records: Vec::new(),
        history_tool_results: Vec::new(),
        error_messages: Vec::new(),
        tool_calls_json: Vec::new(),
        tool_results: Vec::new(),
        had_tool_call_error: false,
        saw_stream_recovery: false,
        saw_tool_call: false,
        followup_suggestion_calls: 0,
        followup_limit_hit: false,
        tool_calls_in_response: 0,
        tool_call_limit_hit: false,
        cutoff: false,
        fail: None,
    };
    runner.tool_inputs = ToolInputStream::new(
        runner.agent_state.agent_id.clone(),
        runner.agent_state.parent_id.clone(),
    );
    runner.finish_reason = runner.source.finish_reason();
    while let Some(chunk) = runner.source.next_chunk().await {
        if runner.handle_chunk(chunk).await {
            runner.source.stop();
            break;
        }
    }
    if let Some(error) = runner.fail.clone() {
        runner.source.stop();
        return Err(error);
    }
    Ok(runner.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_chunk::StreamRecoverySource;
    use std::collections::VecDeque;

    struct MockSource {
        chunks: VecDeque<StreamChunk>,
        finish_reason: Option<String>,
        stopped: bool,
    }

    #[async_trait::async_trait(?Send)]
    impl ModelStreamSource for MockSource {
        async fn next_chunk(&mut self) -> Option<StreamChunk> {
            if self.stopped {
                return None;
            }
            self.chunks.pop_front()
        }
        fn finish_reason(&self) -> Option<String> {
            self.finish_reason.clone()
        }
        fn stop(&mut self) {
            self.stopped = true;
        }
        fn message_id(&self) -> Option<String> {
            Some("msg-1".to_string())
        }
    }

    fn template(tool_names: Vec<&str>) -> AgentTemplate {
        AgentTemplate::new(json!({
            "id": "test",
            "toolNames": tool_names,
        }))
    }

    async fn run(
        source: &mut MockSource,
        state: &mut AgentState,
        template: &AgentTemplate,
    ) -> (Result<ProcessStreamResult, String>, Vec<Value>) {
        let root = std::env::temp_dir().join("freebuff-process-stream-test");
        let executor = ToolExecutor::new(root);
        let web = WebToolContext::disabled();
        let mut events = Vec::new();
        let result = {
            let mut write = |event: Value| events.push(event);
            process_stream(ProcessStreamRequest {
                source,
                executor: &executor,
                web: &web,
                agent_state: state,
                agent_template: template,
                root_only_spawning: false,
                context_budget: None,
                on_response_chunk: &mut write,
            })
            .await
        };
        (result, events)
    }

    #[tokio::test]
    async fn text_and_think_tags_become_history_and_deltas() {
        let mut source = MockSource {
            chunks: VecDeque::from(vec![
                StreamChunk::Text {
                    text: "<think>plan".to_string(),
                    agent_id: None,
                },
                StreamChunk::Text {
                    text: "ning</think>Hello".to_string(),
                    agent_id: None,
                },
            ]),
            finish_reason: Some("stop".to_string()),
            stopped: false,
        };
        let mut state = AgentState::new("agent-1");
        state.message_history.push(json!({"role": "user", "content": "hi"}));
        let template = template(vec![]);
        let (result, events) = run(&mut source, &mut state, &template).await;
        let result = result.unwrap();
        assert_eq!(result.full_response, "planningHello");
        assert_eq!(result.message_id.as_deref(), Some("msg-1"));
        assert_eq!(state.message_history.len(), 2);
        assert_eq!(
            state.message_history[1]["content"][0]["text"],
            "planningHello"
        );
        let reasoning: Vec<&Value> = events
            .iter()
            .filter(|event| event["type"] == "reasoning_delta")
            .collect();
        assert_eq!(reasoning.len(), 1);
        assert_eq!(reasoning[0]["text"], "planning");
        assert!(events.iter().any(|event| event.as_str() == Some("Hello")));
    }

    #[tokio::test]
    async fn xml_tool_call_runs_and_is_added_to_history() {
        let mut source = MockSource {
            chunks: VecDeque::from(vec![StreamChunk::Text {
                text: "Checking <read_files><paths>[\"missing.txt\"]</paths></read_files>".to_string(),
                agent_id: None,
            }]),
            finish_reason: Some("stop".to_string()),
            stopped: false,
        };
        let mut state = AgentState::new("agent-1");
        state.message_history.push(json!({"role": "user", "content": "go"}));
        let template = template(vec!["read_files"]);
        let (result, events) = run(&mut source, &mut state, &template).await;
        let result = result.unwrap();
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0]["toolName"], "read_files");
        assert_eq!(result.tool_results.len(), 1);
        assert!(events.iter().any(|event| event["type"] == "tool_call"));
        assert!(events.iter().any(|event| event["type"] == "tool_result"));
        let tool_messages: Vec<&Value> = state
            .message_history
            .iter()
            .filter(|message| message["role"] == "tool")
            .collect();
        assert_eq!(tool_messages.len(), 1);
        let call_message = state
            .message_history
            .iter()
            .find(|message| {
                message["content"]
                    .as_array()
                    .is_some_and(|content| content.iter().any(|part| part["type"] == "tool-call"))
            })
            .unwrap();
        assert_eq!(call_message["content"][0]["toolName"], "read_files");
    }

    #[tokio::test]
    async fn tool_call_errors_are_noted_and_recovery_gives_up_at_the_limit() {
        let mut source = MockSource {
            chunks: VecDeque::from(vec![StreamChunk::Error {
                message: "bad call".to_string(),
                source: None,
                detail: None,
            }]),
            finish_reason: Some("stop".to_string()),
            stopped: false,
        };
        let mut state = AgentState::new("agent-1");
        let template = template(vec![]);
        let (result, _events) = run(&mut source, &mut state, &template).await;
        let result = result.unwrap();
        assert!(result.had_tool_call_error);
        assert_eq!(state.message_history.len(), 1);
        assert_eq!(state.message_history[0]["tags"], json!(["TOOL_CALL_ERROR"]));
        assert!(
            state.message_history[0]["content"]
                .as_str()
                .unwrap()
                .contains("Error during tool call: bad call")
        );

        let mut notes = Vec::new();
        for tag in [
            "STREAM_INTERRUPTED",
            "STREAM_INTERRUPTED",
            "STREAM_INTERRUPTED",
        ] {
            notes.push(json!({
                "role": "user",
                "content": "<system>retry</system>",
                "tags": [tag],
            }));
        }
        let mut give_up_source = MockSource {
            chunks: VecDeque::from(vec![StreamChunk::Error {
                message: "dropped".to_string(),
                source: Some(StreamRecoverySource::StreamInterrupted),
                detail: Some("reset".to_string()),
            }]),
            finish_reason: None,
            stopped: false,
        };
        let mut state = AgentState::new("agent-1");
        state.message_history = notes;
        let (result, _events) = run(&mut give_up_source, &mut state, &template).await;
        let error = result.unwrap_err();
        assert!(error.contains("could not confirm that the provider finished"));
        assert!(error.ends_with("Last error: reset"));
    }
}
