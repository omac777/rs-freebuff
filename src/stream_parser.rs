//! Stream parser constants, recovery streak detection, and response caps.
//! Ported from the pure parts of
//! `packages/agent-runtime/src/tools/stream-parser.ts`.

use serde_json::Value;

use crate::stream_chunk::StreamRecoverySource;

/// History tag for a step whose stream ended mid-response.
pub const STREAM_INTERRUPTED_TAG: &str = "STREAM_INTERRUPTED";
/// History tag for a step that hit the output limit.
pub const OUTPUT_LIMIT_TAG: &str = "OUTPUT_LIMIT";
/// History tag for a retryable provider failure mid-stream.
pub const PROVIDER_ERROR_TAG: &str = "PROVIDER_ERROR";

/// How many back-to-back recovery retries run before the turn fails loudly.
pub const MAX_CONSECUTIVE_STREAM_RECOVERIES: usize = 3;

pub const REPEATED_STREAM_INTERRUPTIONS_MESSAGE: &str =
    "Freebuff could not confirm that the provider finished its response after several retries. This can be a connection problem or an incompatible provider response. Check the provider settings or try a different model.";

pub const REPEATED_OUTPUT_LIMIT_MESSAGE: &str =
    "The model kept ending after reasoning without producing a response. Try a simpler request or a different model.";

pub const REPEATED_PROVIDER_ERRORS_MESSAGE: &str =
    "The model provider kept returning errors mid-response after several retries. Try again in a moment, or switch to a different model.";

pub const FOLLOWUP_SUGGESTION_LIMIT_TAG: &str = "FOLLOWUP_SUGGESTION_LIMIT";
pub const FOLLOWUP_SUGGESTION_LIMIT_MESSAGE: &str = "Your previous response was cut off because it called a follow-up suggestion tool more than 8 times. The first 8 suggestions were shown to the user. Do not suggest more follow-ups this turn.";

/// Any tool, once a single response has made this many calls.
pub const MAX_TOOL_CALLS_PER_RESPONSE: usize = 100;
/// Tools that change nothing on disk: adjacent calls run at once.
pub const CONCURRENT_READ_TOOLS: [&str; 5] = [
    "read_files",
    "code_search",
    "glob",
    "list_directory",
    "generate_image",
];
pub const MAX_CONCURRENT_READS: usize = 8;
pub const TOOL_CALL_LIMIT_TAG: &str = "TOOL_CALL_LIMIT";
pub const TOOL_CALL_LIMIT_MESSAGE: &str = "Your previous response was cut off because it made more than 100 tool calls. The first 100 ran and their results are above. Do not repeat a call whose result you already have; if more work is needed, make fewer calls per response.";

pub fn is_concurrent_read_tool(tool_name: &str) -> bool {
    CONCURRENT_READ_TOOLS.contains(&tool_name)
}

/// The tag and give-up message for one recovery source.
pub fn recovery_for_source(source: StreamRecoverySource) -> (&'static str, &'static str) {
    match source {
        StreamRecoverySource::StreamInterrupted => (
            STREAM_INTERRUPTED_TAG,
            REPEATED_STREAM_INTERRUPTIONS_MESSAGE,
        ),
        StreamRecoverySource::OutputLimit => (OUTPUT_LIMIT_TAG, REPEATED_OUTPUT_LIMIT_MESSAGE),
        StreamRecoverySource::ProviderError => {
            (PROVIDER_ERROR_TAG, REPEATED_PROVIDER_ERRORS_MESSAGE)
        }
    }
}

/// Map a history recovery tag back to its source.
pub fn recovery_source_for_tag(tag: &str) -> Option<StreamRecoverySource> {
    match tag {
        STREAM_INTERRUPTED_TAG => Some(StreamRecoverySource::StreamInterrupted),
        OUTPUT_LIMIT_TAG => Some(StreamRecoverySource::OutputLimit),
        PROVIDER_ERROR_TAG => Some(StreamRecoverySource::ProviderError),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrailingStreamRecoveryStreak {
    /// How many recovery notes are stacked at the tail.
    pub count: usize,
    /// The kind of the most recent one.
    pub last_source: Option<StreamRecoverySource>,
}

fn tags_include(message: &Value, tag: &str) -> bool {
    message
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|item| item.as_str() == Some(tag)))
}

/// Walk the tail of the conversation and measure the current recovery streak.
/// Assistant/system content between notes is partial output, and STEP_PROMPT
/// messages are scaffolding; neither breaks the streak. A completed tool
/// exchange or any other user message resets it.
pub fn trailing_stream_recovery_streak(messages: &[Value]) -> TrailingStreamRecoveryStreak {
    let mut count = 0usize;
    let mut last_source = None;
    for message in messages.iter().rev() {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "tool" {
            break;
        }
        if role != "user" {
            continue;
        }
        if tags_include(message, "STEP_PROMPT") {
            continue;
        }
        let Some(tags) = message.get("tags").and_then(Value::as_array) else {
            break;
        };
        let source = tags.iter().find_map(|tag| {
            tag.as_str().and_then(recovery_source_for_tag)
        });
        let Some(source) = source else {
            break;
        };
        if count == 0 {
            last_source = Some(source);
        }
        count += 1;
    }
    TrailingStreamRecoveryStreak { count, last_source }
}

/// Message for a stream recovery error, with the last failure's words when
/// there are any.
pub fn recovery_give_up_message(source: StreamRecoverySource, detail: Option<&str>) -> String {
    let (_, message) = recovery_for_source(source);
    match detail {
        Some(detail) if !detail.is_empty() => format!("{message}\n\nLast error: {detail}"),
        _ => message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recovery_streak_counts_notes_past_step_prompts_and_partial_output() {
        let messages = vec![
            json!({"role": "user", "content": "go"}),
            json!({"role": "user", "content": "note", "tags": ["STREAM_INTERRUPTED"]}),
            json!({"role": "assistant", "content": [{"type": "text", "text": "partial"}]}),
            json!({"role": "user", "content": "step", "tags": ["STEP_PROMPT"]}),
            json!({"role": "user", "content": "note", "tags": ["OUTPUT_LIMIT"]}),
        ];
        let streak = trailing_stream_recovery_streak(&messages);
        assert_eq!(streak.count, 2);
        assert_eq!(streak.last_source, Some(StreamRecoverySource::OutputLimit));

        let reset = vec![
            json!({"role": "user", "content": "note", "tags": ["STREAM_INTERRUPTED"]}),
            json!({"role": "tool", "toolName": "read_files", "toolCallId": "c1", "content": []}),
        ];
        assert_eq!(trailing_stream_recovery_streak(&reset).count, 0);
    }

    #[test]
    fn recovery_tags_round_trip_and_messages_include_detail() {
        for source in [
            StreamRecoverySource::StreamInterrupted,
            StreamRecoverySource::OutputLimit,
            StreamRecoverySource::ProviderError,
        ] {
            let (tag, _) = recovery_for_source(source);
            assert_eq!(recovery_source_for_tag(tag), Some(source));
        }
        let message = recovery_give_up_message(StreamRecoverySource::ProviderError, Some("502"));
        assert!(message.ends_with("\n\nLast error: 502"));
        assert_eq!(
            recovery_give_up_message(StreamRecoverySource::OutputLimit, None),
            REPEATED_OUTPUT_LIMIT_MESSAGE
        );
    }
}
