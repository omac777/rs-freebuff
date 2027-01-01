//! Feedback payload helpers.
//!
//! Port of `cli/src/utils/feedback-helpers.ts`.

use serde_json::{Map, Value, json};

pub const MAX_RECENT_MESSAGES: usize = 10;
pub const MAX_ERRORS: usize = 50;
pub const MAX_ERROR_MESSAGE_LENGTH: usize = 2_000;
pub const MAX_ERROR_ID_LENGTH: usize = 200;
pub const MAX_RATED_MESSAGE_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq)]
pub struct RecentMessageSummary {
    pub message_type: String,
    pub id: String,
    pub completion_time: Option<String>,
    pub credits: Option<f64>,
}

impl RecentMessageSummary {
    pub fn to_json(&self) -> Value {
        let mut object = Map::new();
        object.insert("type".into(), Value::String(self.message_type.clone()));
        object.insert("id".into(), Value::String(self.id.clone()));
        if let Some(completion_time) = &self.completion_time {
            object.insert(
                "completionTime".into(),
                Value::String(completion_time.clone()),
            );
        }
        if let Some(credits) = self.credits {
            object.insert("credits".into(), json!(credits));
        }
        Value::Object(object)
    }
}

fn to_recent_message_summary(message: &Value) -> RecentMessageSummary {
    RecentMessageSummary {
        message_type: message
            .get("variant")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        id: message
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        completion_time: message
            .get("completionTime")
            .and_then(Value::as_str)
            .map(str::to_string),
        credits: message.get("credits").and_then(Value::as_f64),
    }
}

pub fn build_message_context(
    messages: &[Value],
    target_message_id: Option<&str>,
) -> (Option<Value>, Vec<RecentMessageSummary>) {
    let Some(target_message_id) = target_message_id else {
        let start = messages.len().saturating_sub(MAX_RECENT_MESSAGES);
        return (
            None,
            messages[start..]
                .iter()
                .map(to_recent_message_summary)
                .collect(),
        );
    };
    let Some(target_index) = messages.iter().position(|message| {
        message.get("id").and_then(Value::as_str) == Some(target_message_id)
    }) else {
        return (None, Vec::new());
    };
    let start = (target_index + 1).saturating_sub(MAX_RECENT_MESSAGES);
    let summaries = messages[start..=target_index]
        .iter()
        .map(to_recent_message_summary)
        .collect();
    (Some(messages[target_index].clone()), summaries)
}

/// The words of the message feedback is about, without reasoning.
pub fn feedback_message_text(message: &Value) -> String {
    let from_blocks = message
        .get("blocks")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| {
                    block.get("type").and_then(Value::as_str) == Some("text")
                        && block.get("textType").and_then(Value::as_str) != Some("reasoning")
                })
                .filter_map(|block| block.get("content").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .unwrap_or_default();
    let text = if from_blocks.trim().is_empty() {
        message
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    } else {
        from_blocks.trim().to_string()
    };
    text.chars().take(MAX_RATED_MESSAGE_CHARS).collect()
}

pub struct BuildFeedbackPayloadParams<'a> {
    pub text: &'a str,
    pub category: &'a str,
    pub feedback_message_id: Option<&'a str>,
    pub target: Option<&'a Value>,
    pub recent_messages: &'a [RecentMessageSummary],
    pub agent_mode: Option<&'a str>,
    pub session_credits_used: Option<f64>,
    pub errors: Option<&'a [(String, String)]>,
    pub client_feedback_id: &'a str,
}

pub fn build_feedback_payload(params: BuildFeedbackPayloadParams<'_>) -> Value {
    let has_message_id = params
        .feedback_message_id
        .is_some_and(|id| !id.is_empty());
    let feedback_type = if has_message_id { "message" } else { "general" };
    let message_text = if has_message_id {
        params
            .target
            .map(feedback_message_text)
            .unwrap_or_default()
    } else {
        String::new()
    };
    let mut object = Map::new();
    object.insert("text".into(), json!(params.text));
    object.insert("category".into(), json!(params.category));
    object.insert("type".into(), json!(feedback_type));
    object.insert("clientFeedbackId".into(), json!(params.client_feedback_id));
    object.insert("source".into(), json!("cli"));
    if has_message_id && let Some(id) = params.feedback_message_id {
        object.insert("messageId".into(), json!(id));
    }
    if let Some(variant) = params
        .target
        .and_then(|target| target.get("variant"))
        .and_then(Value::as_str)
    {
        object.insert("messageVariant".into(), json!(variant));
    }
    if !message_text.is_empty() {
        object.insert("messageText".into(), json!(message_text));
    }
    if let Some(completion_time) = params
        .target
        .and_then(|target| target.get("completionTime"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
    {
        object.insert("completionTime".into(), json!(completion_time));
    }
    if let Some(credits) = params
        .target
        .and_then(|target| target.get("credits"))
        .and_then(Value::as_f64)
    {
        object.insert("credits".into(), json!(credits));
    }
    if let Some(agent_mode) = params.agent_mode.filter(|mode| !mode.is_empty()) {
        object.insert("agentMode".into(), json!(agent_mode));
    }
    if let Some(credits) = params.session_credits_used {
        object.insert("sessionCreditsUsed".into(), json!(credits));
    }
    if !params.recent_messages.is_empty() {
        object.insert(
            "recentMessages".into(),
            Value::Array(
                params
                    .recent_messages
                    .iter()
                    .map(RecentMessageSummary::to_json)
                    .collect(),
            ),
        );
    }
    if let Some(errors) = params.errors {
        let truncated: Vec<Value> = errors
            .iter()
            .take(MAX_ERRORS)
            .map(|(id, message)| {
                json!({
                    "id": id.chars().take(MAX_ERROR_ID_LENGTH).collect::<String>(),
                    "message": message.chars().take(MAX_ERROR_MESSAGE_LENGTH).collect::<String>(),
                })
            })
            .collect();
        if !truncated.is_empty() {
            object.insert("errors".into(), Value::Array(truncated));
        }
    }
    Value::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_context_and_payload() {
        let messages = vec![json!({
            "id": "m1",
            "variant": "ai",
            "completionTime": "1s",
            "credits": 2.0,
            "blocks": [
                { "type": "text", "textType": "reasoning", "content": "hidden" },
                { "type": "text", "content": "answer" }
            ]
        })];
        let (target, recent) = build_message_context(&messages, Some("m1"));
        assert!(target.is_some());
        assert_eq!(recent.len(), 1);
        let payload = build_feedback_payload(BuildFeedbackPayloadParams {
            text: "good",
            category: "good_result",
            feedback_message_id: Some("m1"),
            target: target.as_ref(),
            recent_messages: &recent,
            agent_mode: Some("LITE"),
            session_credits_used: None,
            errors: None,
            client_feedback_id: "cid",
        });
        assert_eq!(payload.get("type").and_then(Value::as_str), Some("message"));
        assert_eq!(payload.get("messageText").and_then(Value::as_str), Some("answer"));
        assert_eq!(payload.get("agentMode").and_then(Value::as_str), Some("LITE"));
        let _ = crate::message_block_helpers::with_field(json!({}), "x", json!(1));
    }
}
