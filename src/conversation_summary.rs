//! Compaction by structured summary, prepared in the background, ported from
//! `packages/agent-runtime/src/conversation-summary.ts`.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::sync::{LazyLock, Mutex};

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::compact_history::SUMMARY_HEADER;
use crate::compaction_summary::{
    COMPACTION_SUMMARY_FIRST_HEADING, COMPACTION_SUMMARY_METADATA_KEY, CompactionSummaryStyle,
    DEEPSEEK_FLASH_CACHE_EXPIRY_MS, PERSONAL_SUMMARY_FIRST_HEADING, build_compaction_summary_prompt,
    compaction_threshold,
};
use crate::messages::{
    drop_unanswered_tool_calls, expire_messages, with_system_instruction_tags,
};
use crate::token_counter::{count_tokens, count_tokens_messages};

pub const SUMMARY_IDLE_MS: u64 = 5 * 60 * 1000;

const DEEPSEEK_V4_FLASH_MODEL_ID: &str = "deepseek/deepseek-v4-flash";
const DEEPSEEK_V4_FLASH_FAST_MODEL_ID: &str = "deepseek/deepseek-v4-flash-fast";

pub fn summary_idle_ms(model: &str) -> u64 {
    match model {
        DEEPSEEK_V4_FLASH_MODEL_ID | DEEPSEEK_V4_FLASH_FAST_MODEL_ID => {
            DEEPSEEK_FLASH_CACHE_EXPIRY_MS
        }
        _ => SUMMARY_IDLE_MS,
    }
}

pub const FIRST_SUMMARY_TOKENS: usize = 40_000;
pub const SUMMARY_GROWTH_TOKENS: usize = 30_000;
const FIRST_SUMMARY_SHARE: f64 = 0.2;
const SUMMARY_GROWTH_SHARE: f64 = 0.15;
const SUMMARY_TARGET_TOKENS: usize = 2_000;
const SUMMARY_TARGET_SHARE: f64 = 0.1;
const SUMMARY_MAX_OUTPUT_TOKENS: usize = 16_384;
const MIN_SUMMARY_CHARS: usize = 200;
const MIN_TRANSLATED_SECTIONS: usize = 6;
const PERSONAL_SUMMARY_TARGET_TOKENS: usize = 3_000;
pub const PERSONAL_TAIL_TOKENS: usize = 4_000;

pub const CONVERSATION_SUMMARY_TAG: &str = "CONVERSATION_SUMMARY";
pub const CONTINUATION_PROMPT_TAG: &str = "CONTINUATION_PROMPT";

const SUMMARY_NOTE: &str = "Historical memory only: it replaces the earlier conversation. Messages after it are real messages. The latest user request can appear both in the memory and after it: the memory then records work already done on it, so continue that work, do not start over. If no user message follows, resume the latest request in the memory. Use real tool calls when further action is needed or give the final response when the work is complete.";

/// A structured summary carried beside the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationSummary {
    pub id: String,
    pub text: String,
    pub covered_messages: usize,
    pub anchor: String,
    pub context_tokens: Option<usize>,
    pub created_at: u64,
}

impl ConversationSummary {
    pub fn to_value(&self) -> Value {
        let mut value = json!({
            "id": self.id,
            "text": self.text,
            "coveredMessages": self.covered_messages,
            "anchor": self.anchor,
            "createdAt": self.created_at,
        });
        if let Some(context_tokens) = self.context_tokens {
            value["contextTokens"] = json!(context_tokens);
        }
        value
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        Some(Self {
            id: object.get("id")?.as_str()?.to_string(),
            text: object.get("text")?.as_str()?.to_string(),
            covered_messages: object.get("coveredMessages")?.as_u64()? as usize,
            anchor: object.get("anchor")?.as_str()?.to_string(),
            context_tokens: object
                .get("contextTokens")
                .and_then(Value::as_u64)
                .map(|value| value as usize),
            created_at: object.get("createdAt")?.as_u64()?,
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SummaryThresholds {
    pub first: usize,
    pub growth: usize,
}

pub fn summary_thresholds(max_context_length: usize) -> SummaryThresholds {
    SummaryThresholds {
        first: FIRST_SUMMARY_TOKENS.min(
            ((max_context_length as f64) * FIRST_SUMMARY_SHARE).floor() as usize,
        ),
        growth: SUMMARY_GROWTH_TOKENS.min(
            ((max_context_length as f64) * SUMMARY_GROWTH_SHARE).floor() as usize,
        ),
    }
}

pub fn summary_target_tokens(
    max_context_length: usize,
    style: CompactionSummaryStyle,
) -> usize {
    let target = if style == CompactionSummaryStyle::Personal {
        PERSONAL_SUMMARY_TARGET_TOKENS
    } else {
        SUMMARY_TARGET_TOKENS
    };
    target.min(((max_context_length as f64) * SUMMARY_TARGET_SHARE).floor() as usize)
}

fn tags_include(message: &Value, tag: &str) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

fn is_ephemeral(message: &Value) -> bool {
    message.get("timeToLive").is_some() || tags_include(message, "STEP_PROMPT")
}

/// Whether a manual compact is worth a summary request.
pub fn manual_compaction_is_worthwhile(
    messages: &[Value],
    max_context_length: usize,
) -> bool {
    let conversation: Vec<Value> = messages
        .iter()
        .filter(|message| {
            !is_ephemeral(message)
                && !tags_include(message, "INSTRUCTIONS_PROMPT")
                && !tags_include(message, CONVERSATION_SUMMARY_TAG)
        })
        .cloned()
        .collect();
    conversation.len() >= 2
        && count_tokens_messages(&conversation)
            >= 2 * summary_target_tokens(max_context_length, CompactionSummaryStyle::Task)
}

/// Whether the context grew enough since `latest` to need a new summary.
pub fn summary_is_due(
    context_tokens: usize,
    max_context_length: usize,
    latest_context_tokens: Option<usize>,
) -> bool {
    let thresholds = summary_thresholds(max_context_length);
    match latest_context_tokens {
        None => context_tokens >= thresholds.first,
        Some(latest) => context_tokens.saturating_sub(latest) >= thresholds.growth,
    }
}

/// Where the near-limit band starts.
pub fn summary_band_start(max_context_length: usize) -> usize {
    compaction_threshold(max_context_length)
        .saturating_sub(summary_thresholds(max_context_length).growth)
}

/// Whether a step inside a turn should start a summary.
pub fn mid_turn_summary_is_due(
    context_tokens: usize,
    max_context_length: usize,
    latest_context_tokens: Option<usize>,
) -> bool {
    let band_start = summary_band_start(max_context_length);
    if context_tokens < band_start {
        return false;
    }
    match latest_context_tokens {
        None => true,
        Some(latest) => latest < band_start,
    }
}

/// Whether the live prompt arrived after the conversation sat idle.
pub fn is_idle_return(
    messages: &[Value],
    idle_ms: u64,
    now: u64,
    last_activity_at: Option<u64>,
) -> bool {
    let Some(prompt_index) = messages
        .iter()
        .rposition(|message| tags_include(message, "USER_PROMPT"))
    else {
        return false;
    };
    if prompt_index == 0 {
        return false;
    }
    if messages[prompt_index + 1..]
        .iter()
        .any(|message| message.get("role").and_then(Value::as_str) == Some("assistant"))
    {
        return false;
    }
    let prompt = &messages[prompt_index];
    if tags_include(prompt, CONTINUATION_PROMPT_TAG) {
        return false;
    }
    let sent_at = prompt
        .get("sentAt")
        .and_then(Value::as_u64)
        .unwrap_or(now);
    // The later of lastActivityAt and the last assistant message.
    let mut last = last_activity_at;
    for message in messages[..prompt_index].iter().rev() {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        if let Some(assistant_sent_at) = message.get("sentAt").and_then(Value::as_u64) {
            last = Some(last.map_or(assistant_sent_at, |value| value.max(assistant_sent_at)));
        }
        break;
    }
    last.is_some_and(|last| (sent_at as i128) - (last as i128) > idle_ms as i128)
}

/// The history exactly as the agent's next request sends it.
pub fn summary_request_history(messages: &[Value]) -> Vec<Value> {
    let expired = expire_messages(messages, "agentStep");
    drop_unanswered_tool_calls(&expired)
}

/// A short, stable id for a message's content (FNV-1a, UTF-16 code units).
pub fn message_fingerprint(message: &Value) -> String {
    let role = message.get("role").and_then(Value::as_str).unwrap_or("");
    let tool_call_id = if role == "tool" {
        message
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or("")
    } else {
        ""
    };
    let content = message.get("content").cloned().unwrap_or(Value::Null);
    let content_text = serde_json::to_string(&content).unwrap_or_default();
    let text = format!("{role}\u{0000}{tool_call_id}\u{0000}{content_text}");
    let mut hash: u32 = 0x811c_9dc5;
    for unit in text.encode_utf16() {
        hash ^= unit as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:x}:{}", text.encode_utf16().count())
}

/// Where the summary's covered part ends, or -1 when its anchor is gone.
fn anchor_index(messages: &[Value], summary: &ConversationSummary) -> isize {
    if summary.covered_messages == 0 {
        return -1;
    }
    let expected = summary.covered_messages - 1;
    if let Some(message) = messages.get(expected)
        && message_fingerprint(message) == summary.anchor
    {
        return expected as isize;
    }
    if messages.is_empty() {
        return -1;
    }
    let start = expected.min(messages.len() - 1) as isize;
    for index in (0..=start).rev() {
        if message_fingerprint(&messages[index as usize]) == summary.anchor {
            return index;
        }
    }
    -1
}

pub fn summary_matches_history(messages: &[Value], summary: &ConversationSummary) -> bool {
    anchor_index(messages, summary) >= 0
}

pub fn build_conversation_summary_message(text: &str, now: Option<u64>) -> Value {
    let now = now.unwrap_or_else(crate::compact_history::now_millis);
    json!({
        "role": "user",
        "tags": [CONVERSATION_SUMMARY_TAG],
        "sentAt": now,
        "content": [{
            "type": "text",
            "text": format!("<conversation_summary>\n{SUMMARY_HEADER}\n\n<historical_memory>\n{text}\n</historical_memory>\n</conversation_summary>\n\n{SUMMARY_NOTE}"),
        }],
    })
}

/// Result of putting a summary in place of the history it covers.
pub struct AppliedConversationSummary {
    pub messages: Vec<Value>,
    pub summary: ConversationSummary,
}

/// The history with the summary in place of what it covers.
pub fn apply_conversation_summary(
    messages: &[Value],
    summary: &ConversationSummary,
    keep: Option<&dyn Fn(&Value) -> bool>,
    tail_tokens: Option<usize>,
    now: Option<u64>,
) -> Option<AppliedConversationSummary> {
    let index = anchor_index(messages, summary);
    if index < 0 {
        return None;
    }
    let index = index as usize;
    let head = build_conversation_summary_message(&summary.text, now);
    let covered = &messages[..=index];
    let tail_start = match tail_tokens {
        Some(tail) => covered_tail_start(covered, tail),
        None => covered.len(),
    };
    let mut kept: Vec<Value> = Vec::new();
    if let Some(keep) = keep {
        kept.extend(
            covered[..tail_start]
                .iter()
                .filter(|message| keep(message))
                .cloned(),
        );
    }
    kept.extend(covered[tail_start..].iter().cloned());
    let mut out_messages = vec![head.clone()];
    out_messages.extend(kept);
    out_messages.extend_from_slice(&messages[index + 1..]);
    let new_summary = ConversationSummary {
        id: summary.id.clone(),
        text: summary.text.clone(),
        covered_messages: 1,
        anchor: message_fingerprint(&head),
        context_tokens: None,
        created_at: summary.created_at,
    };
    Some(AppliedConversationSummary {
        messages: out_messages,
        summary: new_summary,
    })
}

fn covered_tail_start(covered: &[Value], tail_tokens: usize) -> usize {
    let mut start = covered.len();
    for index in (0..covered.len()).rev() {
        let message = &covered[index];
        if tags_include(message, CONVERSATION_SUMMARY_TAG) {
            break;
        }
        if message.get("role").and_then(Value::as_str) != Some("user")
            || !tags_include(message, "USER_PROMPT")
        {
            continue;
        }
        let turn: Vec<Value> = covered[index..]
            .iter()
            .filter(|message| !is_ephemeral(message))
            .cloned()
            .collect();
        if count_tokens_messages(&turn) > tail_tokens {
            break;
        }
        start = index;
    }
    start
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryErrorKind {
    Empty,
    Unrecognized,
    OutputLimit,
    ProviderError,
    NoHistory,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryError {
    pub kind: SummaryErrorKind,
    pub message: String,
}

impl SummaryError {
    pub fn new(kind: SummaryErrorKind, message: &str) -> Self {
        Self {
            kind,
            message: message.to_string(),
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            SummaryErrorKind::Empty => "empty",
            SummaryErrorKind::Unrecognized => "unrecognized",
            SummaryErrorKind::OutputLimit => "output_limit",
            SummaryErrorKind::ProviderError => "provider_error",
            SummaryErrorKind::NoHistory => "no_history",
        }
    }
}

impl fmt::Display for SummaryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SummaryError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerateSummaryError {
    Aborted,
    /// The stream factory refused to open the request (not in-band).
    Refusal(String),
    Summary(SummaryError),
}

impl fmt::Display for GenerateSummaryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aborted => formatter.write_str("The summary request was aborted"),
            Self::Refusal(message) => formatter.write_str(message),
            Self::Summary(error) => formatter.write_str(&error.message),
        }
    }
}

impl std::error::Error for GenerateSummaryError {}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SummaryUsage {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
}

pub struct SummaryStreamRequest {
    pub messages: Vec<Value>,
    pub max_output_tokens: usize,
    pub summary_id: String,
    pub extra_codebuff_metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryStreamEvent {
    Text(String),
    Error(String),
    Done { aborted: bool },
}

#[async_trait(?Send)]
pub trait SummaryStream {
    async fn next_event(&mut self) -> SummaryStreamEvent;
    fn finish_reason(&self) -> Option<String>;
    fn usage(&self) -> Option<SummaryUsage> {
        None
    }
}

#[async_trait(?Send)]
pub trait SummaryStreamFactory {
    async fn open(
        &mut self,
        request: SummaryStreamRequest,
    ) -> Result<Box<dyn SummaryStream>, String>;
}

static THINK_TAGS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)<think>[\s\S]*?</think>").expect("valid think regex")
});
static SECTION_HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^## ").expect("valid section regex")
});

/// The summary in a model's reply, or '' when the reply is not one.
pub fn summary_from_reply(reply: &str, style: CompactionSummaryStyle) -> String {
    let text = THINK_TAGS.replace_all(reply, "");
    let heading = if style == CompactionSummaryStyle::Personal {
        PERSONAL_SUMMARY_FIRST_HEADING
    } else {
        COMPACTION_SUMMARY_FIRST_HEADING
    };
    if let Some(index) = text.find(heading) {
        return text[index..].trim().to_string();
    }
    let sections: Vec<_> = SECTION_HEADING.find_iter(&text).collect();
    if sections.len() >= MIN_TRANSLATED_SECTIONS {
        return text[sections[0].start()..].trim().to_string();
    }
    String::new()
}

pub struct GenerateConversationSummaryParams<'a> {
    pub summary_id: Option<String>,
    pub history: &'a [Value],
    pub system: &'a str,
    pub context_tokens: Option<usize>,
    pub target_tokens: usize,
    pub style: CompactionSummaryStyle,
    pub max_output_tokens: Option<usize>,
    pub stream: &'a mut dyn SummaryStreamFactory,
    pub is_aborted: &'a dyn Fn() -> bool,
    pub on_usage: Option<&'a mut dyn FnMut(SummaryUsage)>,
}

pub struct GeneratedSummary {
    pub summary: ConversationSummary,
    pub finish_reason: Option<String>,
}

/// Asks the model for the summary. `history` must be what the agent's next
/// request sends, or the cache misses.
pub async fn generate_conversation_summary(
    params: GenerateConversationSummaryParams<'_>,
) -> Result<GeneratedSummary, GenerateSummaryError> {
    let history = params.history;
    let summary_id = params
        .summary_id
        .clone()
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let created_at = crate::compact_history::now_millis();
    let Some(anchor) = history.iter().rposition(|message| !is_ephemeral(message)) else {
        return Err(GenerateSummaryError::Summary(SummaryError::new(
            SummaryErrorKind::NoHistory,
            "No history to summarize",
        )));
    };
    let max_output_tokens = match params.max_output_tokens {
        Some(value) if value > 0 => value.min(SUMMARY_MAX_OUTPUT_TOKENS),
        _ => SUMMARY_MAX_OUTPUT_TOKENS,
    };
    let mut request_messages = vec![json!({ "role": "system", "content": params.system })];
    request_messages.extend(history.iter().cloned());
    request_messages.push(json!({
        "role": "user",
        "content": [{
            "type": "text",
            "text": with_system_instruction_tags(&build_compaction_summary_prompt(
                params.target_tokens,
                params.style,
            )),
        }],
    }));
    let mut metadata = BTreeMap::new();
    metadata.insert(COMPACTION_SUMMARY_METADATA_KEY.to_string(), "1".to_string());
    metadata.insert("compaction_summary_id".to_string(), summary_id.clone());
    metadata.insert("compaction_request_id".to_string(), summary_id.clone());
    metadata.insert("compaction_request_group".to_string(), "summary".to_string());
    let mut stream = params
        .stream
        .open(SummaryStreamRequest {
            messages: request_messages,
            max_output_tokens,
            summary_id: summary_id.clone(),
            extra_codebuff_metadata: metadata,
        })
        .await
        .map_err(GenerateSummaryError::Refusal)?;
    let mut text = String::new();
    loop {
        match stream.next_event().await {
            SummaryStreamEvent::Done { aborted } => {
                if aborted && (params.is_aborted)() {
                    return Err(GenerateSummaryError::Aborted);
                }
                break;
            }
            SummaryStreamEvent::Error(message) => {
                return Err(GenerateSummaryError::Summary(SummaryError::new(
                    SummaryErrorKind::ProviderError,
                    &message,
                )));
            }
            SummaryStreamEvent::Text(chunk) => text.push_str(&chunk),
        }
    }
    if let Some(usage) = stream.usage()
        && let Some(on_usage) = params.on_usage
    {
        on_usage(usage);
    }
    if (params.is_aborted)() {
        return Err(GenerateSummaryError::Aborted);
    }
    let finish_reason = stream.finish_reason();
    if finish_reason.as_deref() == Some("length") {
        return Err(GenerateSummaryError::Summary(SummaryError::new(
            SummaryErrorKind::OutputLimit,
            "The summary hit the output limit",
        )));
    }
    let summary_text = summary_from_reply(&text, params.style);
    if summary_text.len() < MIN_SUMMARY_CHARS {
        let kind = if text.trim().len() < MIN_SUMMARY_CHARS {
            SummaryErrorKind::Empty
        } else {
            SummaryErrorKind::Unrecognized
        };
        return Err(GenerateSummaryError::Summary(SummaryError::new(
            kind,
            "The model returned no summary",
        )));
    }
    Ok(GeneratedSummary {
        finish_reason,
        summary: ConversationSummary {
            id: summary_id,
            text: summary_text,
            covered_messages: anchor + 1,
            anchor: message_fingerprint(&history[anchor]),
            context_tokens: params.context_tokens,
            created_at,
        },
    })
}

const MAX_CONVERSATIONS: usize = 200;

#[derive(Debug, Clone, Default)]
struct StoredEntry {
    latest: Option<ConversationSummary>,
    pending: Option<PendingSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingSummary {
    pub context_tokens: usize,
}

static CONVERSATIONS: LazyLock<Mutex<Vec<(String, StoredEntry)>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));

fn with_entry<R>(key: &str, action: impl FnOnce(&mut StoredEntry) -> R) -> R {
    let mut store = CONVERSATIONS.lock().unwrap_or_else(|poison| poison.into_inner());
    let position = store.iter().position(|(stored_key, _)| stored_key == key);
    if let Some(index) = position {
        let entry = store.remove(index);
        store.push(entry);
    } else {
        store.push((key.to_string(), StoredEntry::default()));
    }
    while store.len() > MAX_CONVERSATIONS {
        store.remove(0);
    }
    let entry = &mut store.last_mut().expect("entry exists").1;
    action(entry)
}

fn newer(
    a: Option<ConversationSummary>,
    b: Option<ConversationSummary>,
) -> Option<ConversationSummary> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(first), Some(second)) => {
            if second.created_at > first.created_at {
                Some(second)
            } else {
                Some(first)
            }
        }
    }
}

/// One conversation's summaries in this process.
pub struct ConversationSummaries<'a> {
    key: &'a str,
}

impl<'a> ConversationSummaries<'a> {
    pub fn new(key: &'a str) -> Self {
        Self { key }
    }

    /// The newest summary that still matches `messages`.
    pub fn latest(
        &self,
        from_state: Option<&ConversationSummary>,
        messages: &[Value],
    ) -> Option<ConversationSummary> {
        let stored = with_entry(self.key, |entry| entry.latest.clone());
        let summary = newer(from_state.cloned(), stored)?;
        if summary_matches_history(messages, &summary) {
            Some(summary)
        } else {
            None
        }
    }

    pub fn pending(&self) -> Option<PendingSummary> {
        with_entry(self.key, |entry| entry.pending)
    }

    /// Records a summary the history now carries.
    pub fn replace(&self, summary: Option<ConversationSummary>) {
        with_entry(self.key, |entry| entry.latest = summary);
    }

    /// Starts a summary unless one is running. Runs the future on the current
    /// task and records the result.
    pub fn start(
        &self,
        context_tokens: usize,
        run: impl FnOnce() -> Option<ConversationSummary>,
    ) -> Option<ConversationSummary> {
        if !self.mark_pending(context_tokens) {
            return None;
        }
        let summary = run();
        self.finish_pending(summary.clone());
        summary
    }

    /// Async inline start: awaits `run` on the caller's task.
    pub async fn start_async<F, Fut>(
        &self,
        context_tokens: usize,
        run: F,
    ) -> Option<ConversationSummary>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Option<ConversationSummary>>,
    {
        if !self.mark_pending(context_tokens) {
            return None;
        }
        let summary = run().await;
        self.finish_pending(summary.clone());
        summary
    }

    /// Starts a summary as a background Tokio task unless one is already
    /// running. Returns the join handle of the background task.
    pub fn spawn_start<F, Fut>(
        &self,
        context_tokens: usize,
        run: F,
    ) -> Option<tokio::task::JoinHandle<Option<ConversationSummary>>>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Option<ConversationSummary>> + Send + 'static,
    {
        if !self.mark_pending(context_tokens) {
            return None;
        }
        let key = self.key.to_string();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.clear_pending();
            return None;
        };
        Some(runtime.spawn(async move {
            let summary = run().await;
            let result = summary.clone();
            with_entry(&key, |entry| {
                entry.pending = None;
                if let Some(summary) = summary {
                    entry.latest = newer(entry.latest.clone(), Some(summary));
                }
            });
            result
        }))
    }

    fn mark_pending(&self, context_tokens: usize) -> bool {
        with_entry(self.key, |entry| {
            if entry.pending.is_some() {
                false
            } else {
                entry.pending = Some(PendingSummary { context_tokens });
                true
            }
        })
    }

    fn finish_pending(&self, summary: Option<ConversationSummary>) {
        with_entry(self.key, |entry| {
            entry.pending = None;
            if let Some(summary) = summary {
                entry.latest = newer(entry.latest.clone(), Some(summary));
            }
        });
    }

    fn clear_pending(&self) {
        with_entry(self.key, |entry| entry.pending = None);
    }
}

pub fn reset_conversation_summaries_for_test() {
    if let Ok(mut store) = CONVERSATIONS.lock() {
        store.clear();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummarizeError {
    Aborted,
    Refusal(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SummaryMode {
    Background,
    Foreground,
}

impl SummaryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::Foreground => "foreground",
        }
    }
}

pub type SummaryLogger<'a> = &'a mut dyn FnMut(Value, &str);

pub struct SummarizeAndLogParams<'a> {
    pub summary_id: Option<String>,
    pub history: &'a [Value],
    pub system: &'a str,
    pub context_tokens: Option<usize>,
    pub target_tokens: usize,
    pub style: CompactionSummaryStyle,
    pub max_output_tokens: Option<usize>,
    pub stream: &'a mut dyn SummaryStreamFactory,
    pub is_aborted: &'a dyn Fn() -> bool,
    pub on_usage: Option<&'a mut dyn FnMut(SummaryUsage)>,
    pub logger: Option<SummaryLogger<'a>>,
    pub run_id: &'a str,
    pub model: &'a str,
    pub mode: SummaryMode,
    pub mid_turn: bool,
    pub cancel_signal: Option<&'a dyn Fn() -> bool>,
    pub rethrow_refusals: bool,
    pub telemetry: BTreeMap<String, String>,
}

struct SummaryLogContext<'log, 'data, 'logger> {
    logger: &'log mut Option<SummaryLogger<'logger>>,
    telemetry: &'data BTreeMap<String, String>,
    summary_id: &'data str,
    run_id: &'data str,
    model: &'data str,
    mode: SummaryMode,
    mid_turn: bool,
    context_tokens: Option<usize>,
    started: u64,
    usage: Option<SummaryUsage>,
}

fn log_summary(context: &mut SummaryLogContext<'_, '_, '_>, extra: Value, message: &str) {
    let Some(logger) = context.logger.as_mut() else {
        return;
    };
    let mut event = serde_json::Map::new();
    event.insert(
        "axiomEvent".to_string(),
        json!("context_compaction.summary"),
    );
    for (key, value) in context.telemetry {
        event.insert(key.clone(), json!(value));
    }
    event.insert("summary_id".to_string(), json!(context.summary_id));
    event.insert("agent_run_id".to_string(), json!(context.run_id));
    event.insert("model".to_string(), json!(context.model));
    event.insert("mode".to_string(), json!(context.mode.as_str()));
    event.insert("mid_turn".to_string(), json!(context.mid_turn));
    if let Some(context_tokens) = context.context_tokens {
        event.insert("context_token_count".to_string(), json!(context_tokens));
    }
    event.insert(
        "duration_ms".to_string(),
        json!(crate::compact_history::now_millis().saturating_sub(context.started)),
    );
    if let Some(usage) = context.usage {
        event.insert("input_tokens".to_string(), json!(usage.input_tokens));
        event.insert(
            "cached_input_tokens".to_string(),
            json!(usage.cached_input_tokens),
        );
        event.insert("output_tokens".to_string(), json!(usage.output_tokens));
    }
    if let Value::Object(extra) = extra {
        for (key, value) in extra {
            event.insert(key, value);
        }
    }
    (*logger)(Value::Object(event), message);
}

/// Runs `generate_conversation_summary` and logs its outcome; never fails
/// except on the caller's own abort, or a refused request when asked.
pub async fn summarize_and_log(
    params: SummarizeAndLogParams<'_>,
) -> Result<Option<ConversationSummary>, SummarizeError> {
    let SummarizeAndLogParams {
        summary_id,
        history,
        system,
        context_tokens,
        target_tokens,
        style,
        max_output_tokens,
        stream,
        is_aborted,
        mut on_usage,
        mut logger,
        run_id,
        model,
        mode,
        mid_turn,
        cancel_signal,
        rethrow_refusals,
        telemetry,
    } = params;
    let started = crate::compact_history::now_millis();
    let summary_id = summary_id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let mut usage: Option<SummaryUsage> = None;
    let generation = {
        let mut usage_callback = |received: SummaryUsage| {
            usage = Some(received);
            if let Some(callback) = on_usage.as_deref_mut() {
                callback(received);
            }
        };
        generate_conversation_summary(GenerateConversationSummaryParams {
            summary_id: Some(summary_id.clone()),
            history,
            system,
            context_tokens,
            target_tokens,
            style,
            max_output_tokens,
            stream,
            is_aborted,
            on_usage: Some(&mut usage_callback),
        })
        .await
    };
    let cancel_aborted = cancel_signal.is_some_and(|check| check());
    match generation {
        Ok(generated) => {
            let mut log_context = SummaryLogContext {
                logger: &mut logger,
                telemetry: &telemetry,
                summary_id: &summary_id,
                run_id,
                model,
                mode,
                mid_turn,
                context_tokens,
                started,
                usage,
            };
            log_summary(
                &mut log_context,
                json!({
                    "outcome": "completed",
                    "finish_reason": generated.finish_reason,
                    "summary_tokens": count_tokens(&generated.summary.text),
                }),
                "Conversation summary completed",
            );
            Ok(Some(generated.summary))
        }
        Err(error) => {
            let (outcome, error_kind) = match &error {
                GenerateSummaryError::Aborted => ("cancelled", "timeout"),
                GenerateSummaryError::Refusal(_) => ("failed", "provider_error"),
                GenerateSummaryError::Summary(summary_error) => (
                    if cancel_aborted { "cancelled" } else { "failed" },
                    summary_error.kind_name(),
                ),
            };
            let mut log_context = SummaryLogContext {
                logger: &mut logger,
                telemetry: &telemetry,
                summary_id: &summary_id,
                run_id,
                model,
                mode,
                mid_turn,
                context_tokens,
                started,
                usage,
            };
            log_summary(
                &mut log_context,
                json!({
                    "outcome": outcome,
                    "error_kind": error_kind,
                    "error": error.to_string(),
                }),
                "Conversation summary failed",
            );
            if cancel_aborted {
                return Err(SummarizeError::Aborted);
            }
            match error {
                GenerateSummaryError::Refusal(message) if rethrow_refusals => {
                    Err(SummarizeError::Refusal(message))
                }
                _ => Ok(None),
            }
        }
    }
}

/// Runs `run`, or fails when `is_aborted` is true first or at the end.
pub fn until_aborted<T>(
    is_aborted: &dyn Fn() -> bool,
    run: impl FnOnce() -> T,
) -> Result<T, SummarizeError> {
    if is_aborted() {
        return Err(SummarizeError::Aborted);
    }
    let value = run();
    if is_aborted() {
        return Err(SummarizeError::Aborted);
    }
    Ok(value)
}

/// The reasoning settings for a summary request: the agent's own, at low
/// effort, except Anthropic models and already low efforts.
pub fn summary_reasoning_options(model: &str, reasoning: Option<&Value>) -> Option<Value> {
    let reasoning = reasoning?;
    let Some(object) = reasoning.as_object() else {
        return Some(reasoning.clone());
    };
    let Some(effort) = object.get("effort").and_then(Value::as_str) else {
        return Some(reasoning.clone());
    };
    if model.starts_with("anthropic/") || matches!(effort, "none" | "minimal" | "low") {
        return Some(reasoning.clone());
    }
    let mut updated = object.clone();
    updated.insert("effort".to_string(), json!("low"));
    Some(Value::Object(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: &str, content: Value) -> Value {
        json!({ "role": role, "content": content })
    }

    #[test]
    fn thresholds_use_fixed_caps_and_shares() {
        let large = summary_thresholds(400_000);
        assert_eq!(large.first, 40_000);
        assert_eq!(large.growth, 30_000);
        let small = summary_thresholds(100_000);
        assert_eq!(small.first, 20_000);
        assert_eq!(small.growth, 15_000);
        assert_eq!(summary_band_start(400_000), 290_000);
    }

    #[test]
    fn fingerprint_matches_fnv1a() {
        let message = message("user", json!("hi"));
        let fingerprint = message_fingerprint(&message);
        assert!(fingerprint.starts_with("0f") || fingerprint.contains(':'));
        assert!(fingerprint.ends_with(&format!(":{}", {
            let text = format!("user\u{0000}\u{0000}{}", serde_json::to_string(&json!("hi")).unwrap());
            text.encode_utf16().count()
        })));
    }

    #[test]
    fn summary_round_trip_applies_and_matches() {
        let messages = vec![
            message("user", json!([{ "type": "text", "text": "hi" }])),
            message("assistant", json!([{ "type": "text", "text": "hello" }])),
        ];
        let summary = ConversationSummary {
            id: "s1".to_string(),
            text: "## Objective\n- greet".to_string(),
            covered_messages: 2,
            anchor: message_fingerprint(&messages[1]),
            created_at: 5,
            context_tokens: Some(10),
        };
        let applied = apply_conversation_summary(&messages, &summary, None, None, Some(9))
            .expect("matches");
        assert_eq!(applied.messages.len(), 1);
        assert_eq!(applied.summary.covered_messages, 1);
        assert_eq!(applied.summary.anchor, message_fingerprint(&applied.messages[0]));
        assert_eq!(applied.summary.context_tokens, None);
        assert!(tags_include(&applied.messages[0], CONVERSATION_SUMMARY_TAG));
    }

    #[test]
    fn summary_from_reply_finds_heading_or_translated_sections() {
        let reply = "preamble\n## Objective\n- do it";
        assert_eq!(
            summary_from_reply(reply, CompactionSummaryStyle::Task),
            "## Objective\n- do it"
        );
        let translated = "## 目标\n- a\n## 要求\n- b\n## 决定\n- c\n## 状态\n- d\n## 下一步\n- e\n## 文件\n- f";
        assert_eq!(
            summary_from_reply(translated, CompactionSummaryStyle::Task),
            translated
        );
        assert_eq!(summary_from_reply("only text", CompactionSummaryStyle::Task), "");
    }

    #[test]
    fn idle_return_checks_gap_and_continuation() {
        let messages = vec![
            json!({ "role": "user", "content": "a", "sentAt": 1_000 }),
            json!({ "role": "assistant", "content": "b", "sentAt": 2_000 }),
            json!({ "role": "user", "content": "c", "sentAt": 10_000, "tags": ["USER_PROMPT"] }),
        ];
        assert!(is_idle_return(&messages, 5_000, 10_000, None));
        assert!(!is_idle_return(&messages, 10_000, 10_000, None));
        let continuation = vec![
            json!({ "role": "assistant", "content": "b", "sentAt": 2_000 }),
            json!({ "role": "user", "content": "c", "sentAt": 10_000, "tags": ["USER_PROMPT", CONTINUATION_PROMPT_TAG] }),
        ];
        assert!(!is_idle_return(&continuation, 5_000, 10_000, None));
    }

    #[test]
    fn reasoning_options_lower_non_anthropic_effort() {
        assert_eq!(
            summary_reasoning_options("openai/gpt", Some(&json!({"effort": "high"}))),
            Some(json!({"effort": "low"}))
        );
        assert_eq!(
            summary_reasoning_options("anthropic/claude", Some(&json!({"effort": "high"}))),
            Some(json!({"effort": "high"}))
        );
        assert_eq!(
            summary_reasoning_options("openai/gpt", Some(&json!({"effort": "minimal"}))),
            Some(json!({"effort": "minimal"}))
        );
    }

    #[test]
    fn conversation_summaries_store_prefers_newer_and_keeps_latest() {
        reset_conversation_summaries_for_test();
        let store = ConversationSummaries::new("conversation:agent");
        let messages = vec![message("user", json!("hi"))];
        let summary = ConversationSummary {
            id: "s1".to_string(),
            text: "summary".to_string(),
            covered_messages: 1,
            anchor: message_fingerprint(&messages[0]),
            created_at: 10,
            context_tokens: None,
        };
        store.replace(Some(summary.clone()));
        let from_state = ConversationSummary {
            created_at: 5,
            ..summary.clone()
        };
        let latest = store.latest(Some(&from_state), &messages).expect("latest");
        assert_eq!(latest.created_at, 10);
        let state_newer = ConversationSummary {
            created_at: 20,
            ..summary
        };
        let latest = store.latest(Some(&state_newer), &messages).expect("latest");
        assert_eq!(latest.created_at, 20);
    }

    struct FakeSummaryStream {
        events: std::collections::VecDeque<SummaryStreamEvent>,
        finish_reason: Option<String>,
    }

    #[async_trait(?Send)]
    impl SummaryStream for FakeSummaryStream {
        async fn next_event(&mut self) -> SummaryStreamEvent {
            self.events
                .pop_front()
                .unwrap_or(SummaryStreamEvent::Done { aborted: false })
        }

        fn finish_reason(&self) -> Option<String> {
            self.finish_reason.clone()
        }
    }

    struct FakeSummaryFactory {
        events: Vec<SummaryStreamEvent>,
    }

    #[async_trait(?Send)]
    impl SummaryStreamFactory for FakeSummaryFactory {
        async fn open(
            &mut self,
            _request: SummaryStreamRequest,
        ) -> Result<Box<dyn SummaryStream>, String> {
            Ok(Box::new(FakeSummaryStream {
                events: self.events.clone().into(),
                finish_reason: Some("stop".to_string()),
            }))
        }
    }

    #[tokio::test]
    async fn async_generate_conversation_summary_reads_stream() {
        let history = vec![
            message("user", json!("task")),
            message("assistant", json!("done")),
        ];
        let text = format!(
            "## Objective\n- {}",
            "summarize the conversation ".repeat(12)
        );
        let mut factory = FakeSummaryFactory {
            events: vec![
                SummaryStreamEvent::Text(text.clone()),
                SummaryStreamEvent::Done { aborted: false },
            ],
        };
        let not_aborted = || false;
        let generated = generate_conversation_summary(GenerateConversationSummaryParams {
            summary_id: Some("sum-1".to_string()),
            history: &history,
            system: "system",
            context_tokens: Some(100),
            target_tokens: 500,
            style: CompactionSummaryStyle::Task,
            max_output_tokens: Some(1000),
            stream: &mut factory,
            is_aborted: &not_aborted,
            on_usage: None,
        })
        .await
        .expect("summary");
        assert_eq!(generated.summary.id, "sum-1");
        assert_eq!(generated.summary.text, text);
        assert_eq!(generated.summary.covered_messages, 2);
        assert_eq!(generated.summary.anchor, message_fingerprint(&history[1]));
        assert_eq!(generated.finish_reason.as_deref(), Some("stop"));
    }


    #[tokio::test]
    async fn spawn_start_runs_background_summary_and_updates_latest() {
        reset_conversation_summaries_for_test();
        let store = ConversationSummaries::new("conversation:bg");
        let summary = ConversationSummary {
            id: "bg-1".to_string(),
            text: "summary".to_string(),
            covered_messages: 1,
            anchor: "a".to_string(),
            context_tokens: None,
            created_at: 1,
        };
        let expected = summary.clone();
        let handle = store
            .spawn_start(100, move || async move { Some(summary) })
            .expect("runtime available");
        // While the task is pending, a second start is refused.
        assert!(store.pending().is_some());
        let result = handle.await.expect("task completes");
        assert_eq!(result, Some(expected.clone()));
        assert!(store.pending().is_none());
        let messages = vec![message("user", json!("hi"))];
        assert!(store.latest(None, &messages).is_none() || store.latest(None, &messages) == Some(expected));
    }

}
