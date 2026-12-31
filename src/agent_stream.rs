//! Chat-completions streaming protocol for the agent runtime.
//! Mirrors the SDK's OpenAI-compatible provider: request body, provider
//! options (`codebuff_metadata`), SSE decoding, text/reasoning deltas,
//! streamed tool-call assembly, usage, and finish reasons.

use std::collections::BTreeMap;
use std::io::Read;

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::download::{ClientConfig, api_stream_request};

pub const DEFAULT_FREEBUFF_MODEL_ID: &str = "deepseek/deepseek-v4-flash";
pub const DEFAULT_COST_MODE: &str = "normal";
pub const SSE_GZIP_RECOVERY_HEADER: &str = "x-freebuff-sse-gzip-recovery";
pub const SSE_GZIP_RECOVERY_VALUE: &str = "1";
pub const ACTING_USER_HEADER: &str = "x-freebuff-acting-user-id";
pub const CHAT_COMPLETIONS_PATH: &str = "/api/v1/chat/completions";
const PROVIDER_USER_AGENT: &str = "ai-sdk/openai-compatible/0.0.0/codebuff";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStreamConfig {
    pub base_url: String,
    pub token: String,
    pub model: String,
    pub run_id: String,
    pub client_id: String,
    pub cost_mode: Option<String>,
    pub acting_user_id: Option<String>,
    pub extra_metadata: BTreeMap<String, String>,
}

impl AgentStreamConfig {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            token: token.into(),
            model: DEFAULT_FREEBUFF_MODEL_ID.to_string(),
            run_id: Uuid::new_v4().to_string(),
            client_id: Uuid::new_v4().to_string(),
            cost_mode: Some(DEFAULT_COST_MODE.to_string()),
            acting_user_id: None,
            extra_metadata: BTreeMap::new(),
        }
    }

    pub fn chat_completions_url(&self) -> String {
        format!(
            "{}{CHAT_COMPLETIONS_PATH}",
            self.base_url.trim_end_matches('/')
        )
    }

    pub fn metadata(&self) -> Map<String, Value> {
        let mut metadata = Map::new();
        for (key, value) in &self.extra_metadata {
            if key != "run_id" && key != "client_id" && key != "cost_mode" {
                metadata.insert(key.clone(), Value::String(value.clone()));
            }
        }
        metadata.insert("run_id".to_string(), json!(self.run_id));
        metadata.insert("client_id".to_string(), json!(self.client_id));
        if let Some(cost_mode) = &self.cost_mode {
            metadata.insert("cost_mode".to_string(), json!(cost_mode));
        }
        metadata
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FunctionTool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl FunctionTool {
    pub fn new(name: &str, description: &str, parameters: Value) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            parameters,
        }
    }

    pub fn to_openai(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.description,
                "parameters": self.parameters,
            }
        })
    }
}

/// Build the exact request body the SDK sends to `/api/v1/chat/completions`.
pub fn build_chat_request(
    config: &AgentStreamConfig,
    messages: &[Value],
    tools: &[FunctionTool],
) -> Value {
    let mut body = Map::new();
    body.insert("model".to_string(), json!(config.model));
    body.insert("messages".to_string(), Value::Array(messages.to_vec()));
    if !tools.is_empty() {
        body.insert(
            "tools".to_string(),
            Value::Array(tools.iter().map(FunctionTool::to_openai).collect()),
        );
    }
    body.insert("stream".to_string(), json!(true));
    // Provider options are merged into the top-level body by the provider.
    body.insert(
        "codebuff_metadata".to_string(),
        Value::Object(config.metadata()),
    );
    body.insert("provider".to_string(), json!({"allow_fallbacks": true}));
    Value::Object(body)
}

// ---------------------------------------------------------------- SSE decoder

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    event: Option<String>,
    data_lines: Vec<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        while let Some(position) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line: Vec<u8> = self.buffer.drain(..=position).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line).into_owned();
            if let Some(event) = self.process_line(&line) {
                events.push(event);
            }
        }
        events
    }

    /// Flush a final line and any pending frame at end of stream.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let line = String::from_utf8_lossy(&self.buffer).into_owned();
            self.buffer.clear();
            if let Some(event) = self.process_line(line.trim_end_matches('\r')) {
                events.push(event);
            }
        }
        if let Some(event) = self.dispatch() {
            events.push(event);
        }
        events
    }

    fn process_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }
        let line = line.strip_prefix('\u{feff}').unwrap_or(line);
        let (field, value) = match line.find(':') {
            Some(index) => {
                let value = &line[index + 1..];
                (&line[..index], value.strip_prefix(' ').unwrap_or(value))
            }
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data_lines.push(value.to_string()),
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        if self.data_lines.is_empty() && self.event.is_none() {
            return None;
        }
        let event = SseEvent {
            event: self.event.take(),
            data: self.data_lines.join("\n"),
        };
        self.data_lines.clear();
        Some(event)
    }
}

// ---------------------------------------------------------------- stream parts

#[derive(Debug, Clone, PartialEq)]
pub struct TurnUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgentStreamEvent {
    ResponseMetadata {
        id: Option<String>,
        model: Option<String>,
        created: Option<i64>,
    },
    TextDelta(String),
    ReasoningDelta(String),
    ToolInputStart {
        id: String,
        name: String,
    },
    ToolInputDelta {
        id: String,
        delta: String,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: String,
    },
    Finish {
        reason: String,
    },
    Usage(TurnUsage),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnResult {
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: Option<String>,
    pub usage: Option<TurnUsage>,
    pub response_id: Option<String>,
    pub model: Option<String>,
    pub created: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStreamError {
    Transport(String),
    Http { status: u16, body: String },
    Io(String),
    InvalidResponseData(String),
    StreamError(String),
}

impl std::fmt::Display for AgentStreamError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(message) => write!(formatter, "{message}"),
            Self::Http { status, body } => {
                if body.is_empty() {
                    write!(formatter, "Request failed (HTTP {status}).")
                } else {
                    write!(formatter, "Request failed (HTTP {status}): {body}")
                }
            }
            Self::Io(message) => write!(formatter, "Could not read the response stream: {message}"),
            Self::InvalidResponseData(message) => {
                write!(formatter, "Invalid response data: {message}")
            }
            Self::StreamError(message) => write!(formatter, "{message}"),
        }
    }
}

impl std::error::Error for AgentStreamError {}

#[derive(Debug, Clone)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
    has_finished: bool,
}

fn infer_tool_call_index(calls: &[Option<PartialToolCall>], delta: &Value) -> usize {
    let delta_id = delta.get("id").and_then(Value::as_str);
    let delta_name = delta
        .get("function")
        .and_then(|function| function.get("name"))
        .and_then(Value::as_str);
    if let Some(id) = delta_id {
        if let Some(existing) = calls
            .iter()
            .position(|call| call.as_ref().is_some_and(|call| call.id == id))
        {
            return existing;
        }
        return calls.len();
    }
    let last_index = calls.len().saturating_sub(1);
    if let Some(Some(last)) = calls.get(last_index) {
        if !last.has_finished
            && (delta_name.is_none() || delta_name == Some(last.name.as_str()))
        {
            return last_index;
        }
        if delta_name.is_none() {
            return last_index;
        }
    }
    calls.len()
}

fn is_parsable_json(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok()
}

fn apply_error_chunk(error: &Value) -> String {
    if let Some(message) = error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
    {
        return message.to_string();
    }
    error.to_string()
}

/// Incremental SSE chat-completions stream assembler. Works with any byte
/// source, sync or async.
pub struct ChatStreamAssembler {
    decoder: SseDecoder,
    result: TurnResult,
    calls: Vec<Option<PartialToolCall>>,
    is_first_chunk: bool,
}

impl ChatStreamAssembler {
    pub fn new() -> Self {
        Self {
            decoder: SseDecoder::new(),
            result: TurnResult {
                text: String::new(),
                reasoning: String::new(),
                tool_calls: Vec::new(),
                finish_reason: None,
                usage: None,
                response_id: None,
                model: None,
                created: None,
            },
            calls: Vec::new(),
            is_first_chunk: true,
        }
    }

    pub fn result(&self) -> &TurnResult {
        &self.result
    }

    pub fn into_result(self) -> TurnResult {
        self.result
    }

    /// Feed raw response bytes. Returns `true` when the stream reached `[DONE]`.
    pub fn push_bytes<F: FnMut(AgentStreamEvent) + ?Sized>(
        &mut self,
        bytes: &[u8],
        on_event: &mut F,
    ) -> Result<bool, AgentStreamError> {
        let events = self.decoder.push(bytes);
        self.process_events(events, on_event)
    }

    /// Flush pending lines and unfinished tool calls at end of stream.
    pub fn finish<F: FnMut(AgentStreamEvent) + ?Sized>(&mut self, on_event: &mut F) -> TurnResult {
        let events = self.decoder.finish();
        let _ = self.process_events(events, on_event);
        finish_result(&mut self.result, &mut self.calls, on_event);
        std::mem::replace(&mut self.result, Self::new().result)
    }

    fn process_events<F: FnMut(AgentStreamEvent) + ?Sized>(
        &mut self,
        events: Vec<SseEvent>,
        on_event: &mut F,
    ) -> Result<bool, AgentStreamError> {
        for event in events {
            let data = event.data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                return Ok(true);
            }
            let chunk: Value = serde_json::from_str(data).map_err(|error| {
                AgentStreamError::InvalidResponseData(format!("{error}: {data}"))
            })?;
            if let Some(error) = chunk.get("error") {
                return Err(AgentStreamError::StreamError(apply_error_chunk(error)));
            }
            if self.is_first_chunk {
                self.is_first_chunk = false;
                let id = chunk.get("id").and_then(Value::as_str).map(str::to_string);
                let model = chunk.get("model").and_then(Value::as_str).map(str::to_string);
                let created = chunk.get("created").and_then(Value::as_i64);
                self.result.response_id = id.clone();
                self.result.model = model.clone();
                self.result.created = created;
                on_event(AgentStreamEvent::ResponseMetadata { id, model, created });
            }
            if let Some(usage) = chunk.get("usage").filter(|value| !value.is_null()) {
                let usage = TurnUsage {
                    prompt_tokens: usage.get("prompt_tokens").and_then(Value::as_u64),
                    completion_tokens: usage.get("completion_tokens").and_then(Value::as_u64),
                    total_tokens: usage.get("total_tokens").and_then(Value::as_u64),
                    cached_tokens: usage
                        .pointer("/prompt_tokens_details/cached_tokens")
                        .and_then(Value::as_u64),
                    reasoning_tokens: usage
                        .pointer("/completion_tokens_details/reasoning_tokens")
                        .and_then(Value::as_u64),
                };
                self.result.usage = Some(usage.clone());
                on_event(AgentStreamEvent::Usage(usage));
            }
            let choice = chunk
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|choices| choices.first());
            if let Some(reason) = choice
                .and_then(|choice| choice.get("finish_reason"))
                .and_then(Value::as_str)
            {
                self.result.finish_reason = Some(reason.to_string());
                on_event(AgentStreamEvent::Finish {
                    reason: reason.to_string(),
                });
            }
            let Some(delta) = choice.and_then(|choice| choice.get("delta")) else {
                continue;
            };
            let reasoning = delta
                .get("reasoning_content")
                .or_else(|| delta.get("reasoning"))
                .and_then(Value::as_str);
            if let Some(text) = reasoning.filter(|text| !text.is_empty()) {
                self.result.reasoning.push_str(text);
                on_event(AgentStreamEvent::ReasoningDelta(text.to_string()));
            }
            if let Some(text) = delta
                .get("content")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                self.result.text.push_str(text);
                on_event(AgentStreamEvent::TextDelta(text.to_string()));
            }
            let Some(tool_deltas) = delta.get("tool_calls").and_then(Value::as_array) else {
                continue;
            };
            for tool_delta in tool_deltas {
                let index = tool_delta
                    .get("index")
                    .and_then(Value::as_u64)
                    .map(|index| index as usize)
                    .unwrap_or_else(|| infer_tool_call_index(&self.calls, tool_delta));
                while self.calls.len() <= index {
                    self.calls.push(None);
                }
                let function = tool_delta.get("function");
                let delta_name = function
                    .and_then(|function| function.get("name"))
                    .and_then(Value::as_str);
                let delta_arguments = function
                    .and_then(|function| function.get("arguments"))
                    .and_then(Value::as_str);
                if self.calls[index].is_none() {
                    let Some(name) = delta_name else {
                        return Err(AgentStreamError::InvalidResponseData(
                            "Expected 'function.name' to be a string.".to_string(),
                        ));
                    };
                    let id = tool_delta
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| Uuid::new_v4().to_string());
                    self.calls[index] = Some(PartialToolCall {
                        id: id.clone(),
                        name: name.to_string(),
                        arguments: String::new(),
                        has_finished: false,
                    });
                    on_event(AgentStreamEvent::ToolInputStart {
                        id: id.clone(),
                        name: name.to_string(),
                    });
                    if let Some(arguments) = delta_arguments {
                        if let Some(call) = self.calls[index].as_mut() {
                            call.arguments.push_str(arguments);
                        }
                        on_event(AgentStreamEvent::ToolInputDelta {
                            id,
                            delta: arguments.to_string(),
                        });
                    }
                } else {
                    let call = self.calls[index].as_mut().expect("call exists");
                    if call.has_finished {
                        continue;
                    }
                    if let Some(arguments) = delta_arguments {
                        call.arguments.push_str(arguments);
                        on_event(AgentStreamEvent::ToolInputDelta {
                            id: call.id.clone(),
                            delta: arguments.to_string(),
                        });
                    }
                }
                let finished_ready = self.calls[index]
                    .as_ref()
                    .filter(|call| !call.has_finished && is_parsable_json(&call.arguments))
                    .cloned();
                if let Some(call) = finished_ready {
                    call_finished(&call, &mut self.result, &mut self.calls, index)?;
                    on_event(AgentStreamEvent::ToolCall {
                        id: call.id,
                        name: call.name,
                        arguments: call.arguments,
                    });
                }
            }
        }
        Ok(false)
    }
}

impl Default for ChatStreamAssembler {
    fn default() -> Self {
        Self::new()
    }
}

/// Consume an SSE chat-completions stream and assemble the whole turn.
pub fn consume_sse_stream<R: Read, F: FnMut(AgentStreamEvent)>(
    mut reader: R,
    mut on_event: F,
) -> Result<TurnResult, AgentStreamError> {
    let mut assembler = ChatStreamAssembler::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(AgentStreamError::Io(error.to_string())),
        };
        if assembler.push_bytes(&buffer[..read], &mut on_event)? {
            return Ok(assembler.finish(&mut on_event));
        }
    }
    Ok(assembler.finish(&mut on_event))
}

fn call_finished(
    call: &PartialToolCall,
    result: &mut TurnResult,
    calls: &mut [Option<PartialToolCall>],
    index: usize,
) -> Result<(), AgentStreamError> {
    if call.has_finished {
        return Ok(());
    }
    if let Some(slot) = calls.get_mut(index).and_then(Option::as_mut) {
        slot.has_finished = true;
    }
    result.tool_calls.push(ToolCall {
        id: call.id.clone(),
        name: call.name.clone(),
        arguments: call.arguments.clone(),
    });
    Ok(())
}

fn finish_result<F: FnMut(AgentStreamEvent) + ?Sized>(
    result: &mut TurnResult,
    calls: &mut [Option<PartialToolCall>],
    on_event: &mut F,
) {
    let unfinished: Vec<(usize, PartialToolCall)> = calls
        .iter()
        .enumerate()
        .filter_map(|(index, call)| {
            call.as_ref()
                .filter(|call| !call.has_finished)
                .cloned()
                .map(|call| (index, call))
        })
        .collect();
    for (index, call) in unfinished {
        let _ = call_finished(&call, result, calls, index);
        on_event(AgentStreamEvent::ToolCall {
            id: call.id,
            name: call.name,
            arguments: call.arguments,
        });
    }
}

/// Send one streaming chat-completions turn and return the assembled result.
pub async fn stream_turn<E, F>(
    config: &AgentStreamConfig,
    client: &ClientConfig,
    messages: &[Value],
    tools: &[FunctionTool],
    get_env: &E,
    on_event: F,
) -> Result<TurnResult, AgentStreamError>
where
    E: Fn(&str) -> Option<String>,
    F: FnMut(AgentStreamEvent),
{
    let url = config.chat_completions_url();
    let body = build_chat_request(config, messages, tools);
    let mut headers: Vec<(&str, &str)> = vec![
        ("accept", "text/event-stream"),
        ("accept-encoding", "gzip"),
        (SSE_GZIP_RECOVERY_HEADER, SSE_GZIP_RECOVERY_VALUE),
    ];
    if let Some(user_id) = &config.acting_user_id {
        headers.push((ACTING_USER_HEADER, user_id.as_str()));
    }
    let response = api_stream_request(
        &url,
        &body,
        &config.token,
        PROVIDER_USER_AGENT,
        &headers,
        client,
        get_env,
    )
    .await
    .map_err(|error| AgentStreamError::Transport(error.message))?;
    if !(200..300).contains(&response.status) {
        let reader = response.reader;
        let mut bytes = Vec::new();
        let _ = reader.take(16 * 1024).read_to_end(&mut bytes);
        let body = String::from_utf8_lossy(&bytes).into_owned();
        return Err(AgentStreamError::Http {
            status: response.status,
            body,
        });
    }
    // Announce stream start to the callback before any chunk arrives, like the
    // provider's transform stream does.
    let result = consume_sse_stream(response.reader, on_event)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sse(chunks: &[&str]) -> String {
        chunks.join("")
    }

    #[test]
    fn request_body_carries_provider_options_and_metadata() {
        let mut config = AgentStreamConfig::new("https://codebuff.com/", "tok");
        config.model = "deepseek/deepseek-v4-flash".to_string();
        config.run_id = "run-1".to_string();
        config.client_id = "client-1".to_string();
        config.extra_metadata.insert("custom".to_string(), "x".to_string());
        config.extra_metadata.insert("run_id".to_string(), "ignored".to_string());
        let body = build_chat_request(
            &config,
            &[json!({"role": "user", "content": "hi"})],
            &[FunctionTool::new("read_files", "Read files", json!({"type": "object"}))],
        );
        assert_eq!(body["model"], "deepseek/deepseek-v4-flash");
        assert_eq!(body["stream"], true);
        assert_eq!(body["codebuff_metadata"]["run_id"], "run-1");
        assert_eq!(body["codebuff_metadata"]["client_id"], "client-1");
        assert_eq!(body["codebuff_metadata"]["cost_mode"], "normal");
        assert_eq!(body["codebuff_metadata"]["custom"], "x");
        assert!(body["codebuff_metadata"].get("ignored").is_none());
        assert_eq!(body["provider"]["allow_fallbacks"], true);
        assert_eq!(body["tools"][0]["function"]["name"], "read_files");
        assert_eq!(config.chat_completions_url(), "https://codebuff.com/api/v1/chat/completions");
    }

    #[test]
    fn sse_decoder_handles_crlf_comments_multiline_and_chunk_splits() {
        let mut decoder = SseDecoder::new();
        assert!(decoder.push(b": keepalive\r\n\r\ndata: {\"a\"").is_empty());
        let events = decoder.push(b":1}\r\n\r\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: None,
                data: "{\"a\":1}".to_string()
            }]
        );
        let events = decoder.push(b"event: error\ndata: one\ndata: two\n\n");
        assert_eq!(
            events,
            vec![SseEvent {
                event: Some("error".to_string()),
                data: "one\ntwo".to_string()
            }]
        );
        let more = decoder.push(b"data: no-newline-at-end");
        assert!(more.is_empty());
        assert_eq!(
            decoder.finish(),
            vec![SseEvent {
                event: None,
                data: "no-newline-at-end".to_string()
            }]
        );
    }

    #[test]
    fn consumes_text_reasoning_tool_calls_usage_and_done() {
        let stream = sse(&[
            "data: {\"id\":\"chat-1\",\"model\":\"m\",\"created\":10,\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call-1\",\"function\":{\"name\":\"read_files\",\"arguments\":\"{\\\"paths\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"[\\\"a.rs\\\"]}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15,\"prompt_tokens_details\":{\"cached_tokens\":2},\"completion_tokens_details\":{\"reasoning_tokens\":3}}}\n\n",
            "data: [DONE]\n\n",
        ]);
        let mut events = Vec::new();
        let result = consume_sse_stream(stream.as_bytes(), |event| events.push(event)).unwrap();
        assert_eq!(result.text, "Hello");
        assert_eq!(result.reasoning, "think");
        assert_eq!(result.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].id, "call-1");
        assert_eq!(result.tool_calls[0].name, "read_files");
        assert_eq!(result.tool_calls[0].arguments, "{\"paths\":[\"a.rs\"]}");
        let usage = result.usage.unwrap();
        assert_eq!(usage.prompt_tokens, Some(10));
        assert_eq!(usage.cached_tokens, Some(2));
        assert_eq!(usage.reasoning_tokens, Some(3));
        assert!(matches!(events[0], AgentStreamEvent::ResponseMetadata { .. }));
        assert!(events.iter().any(|event| matches!(event, AgentStreamEvent::TextDelta(text) if text == "lo")));
        assert!(events.iter().any(|event| matches!(event, AgentStreamEvent::ToolCall { name, .. } if name == "read_files")));
        assert_eq!(result.response_id.as_deref(), Some("chat-1"));
        assert_eq!(result.created, Some(10));
    }

    #[test]
    fn tool_call_without_id_gets_an_id_and_non_json_arguments_wait_for_finish() {
        let stream = sse(&[
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"function\":{\"name\":\"glob\",\"arguments\":\"{\\\"pattern\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"\\\"*.rs\\\"}\"}}]}}]}\n\n",
            "data: [DONE]\n\n",
        ]);
        let result = consume_sse_stream(stream.as_bytes(), |_| {}).unwrap();
        assert_eq!(result.tool_calls.len(), 1);
        assert!(!result.tool_calls[0].id.is_empty());
        assert_eq!(result.tool_calls[0].name, "glob");
        assert_eq!(result.tool_calls[0].arguments, "{\"pattern\":\"*.rs\"}");
    }

    #[test]
    fn error_chunks_and_http_statuses_surface_messages() {
        let stream = "data: {\"error\":{\"message\":\"model_at_capacity\"}}\n\n";
        let error = consume_sse_stream(stream.as_bytes(), |_| {}).unwrap_err();
        assert_eq!(error, AgentStreamError::StreamError("model_at_capacity".to_string()));
        let display = AgentStreamError::Http { status: 429, body: "slow down".to_string() }.to_string();
        assert!(display.contains("HTTP 429"));
        assert!(display.contains("slow down"));
    }
}
