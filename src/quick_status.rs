//! Quick status line helpers for in-flight replies.
//!
//! Port of `cli/src/utils/quick-status.ts` and
//! `cli/src/utils/ai-message-id.ts`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};

use crate::chat_history::WEBSITE_URL;

pub const AI_MESSAGE_ID_PREFIX: &str = "ai-";
pub const QUICK_STATUS_PATH: &str = "/api/v1/cloud/quick-status";
pub const QUICK_STATUS_PROMPT_MAX_CHARS: usize = 2_000;
pub const QUICK_STATUS_PREVIOUS_MAX_CHARS: usize = 1_500;
const REQUEST_TIMEOUT_MS: u64 = 6_000;
const MAX_REPLIES: usize = 64;

type Listener = Arc<dyn Fn() + Send + Sync>;

fn lines_slot() -> &'static Mutex<BTreeMap<String, Option<String>>> {
    static LINES: OnceLock<Mutex<BTreeMap<String, Option<String>>>> = OnceLock::new();
    LINES.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn listeners_slot() -> &'static Mutex<BTreeMap<usize, Listener>> {
    static LISTENERS: OnceLock<Mutex<BTreeMap<usize, Listener>>> = OnceLock::new();
    LISTENERS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn next_listener_id() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

/// Subscribe to line changes. Returns a listener id.
pub fn subscribe(listener: impl Fn() + Send + Sync + 'static) -> usize {
    let id = next_listener_id();
    if let Ok(mut listeners) = listeners_slot().lock() {
        listeners.insert(id, Arc::new(listener));
    }
    id
}

pub fn unsubscribe(listener_id: usize) {
    if let Ok(mut listeners) = listeners_slot().lock() {
        listeners.remove(&listener_id);
    }
}

fn notify() {
    let current: Vec<Listener> = listeners_slot()
        .lock()
        .map(|listeners| listeners.values().cloned().collect())
        .unwrap_or_default();
    for listener in current {
        listener();
    }
}

/// Generate a streamed AI message id.
pub fn generate_ai_message_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let random = uuid::Uuid::new_v4().simple().to_string();
    format!("{AI_MESSAGE_ID_PREFIX}{now}-{}", &random[..8])
}

/// True for the `/compact` command prompt.
pub fn is_cloud_compact_prompt(prompt: &str) -> bool {
    prompt.trim() == "/compact"
}

/// The prompt a send asks its line for, or None when it asks for none.
pub fn quick_status_prompt(content: &str, byok: bool, sponsored: bool, wake: bool) -> Option<String> {
    if byok || sponsored || wake {
        return None;
    }
    let prompt = content.trim();
    if prompt.is_empty() || is_cloud_compact_prompt(content) {
        return None;
    }
    Some(prompt.to_string())
}

/// True once the reply has a non-reasoning text block with content.
pub fn reply_started(blocks: Option<&[Value]>) -> bool {
    blocks
        .unwrap_or(&[])
        .iter()
        .any(|block| {
            block.get("type").and_then(Value::as_str) == Some("text")
                && block.get("textType").and_then(Value::as_str) != Some("reasoning")
                && block
                    .get("content")
                    .and_then(Value::as_str)
                    .map(|content| !content.trim().is_empty())
                    .unwrap_or(false)
        })
}

/// The end of the chat's last streamed reply text.
pub fn last_reply_text(messages: &[Value]) -> Option<String> {
    let reply = messages.iter().rev().find(|message| {
        message
            .get("id")
            .and_then(Value::as_str)
            .map(|id| id.starts_with(AI_MESSAGE_ID_PREFIX))
            .unwrap_or(false)
            && reply_started(message.get("blocks").and_then(Value::as_array).map(Vec::as_slice))
    })?;
    let blocks = reply
        .get("blocks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut texts: Vec<String> = Vec::new();
    for block in blocks.iter().rev() {
        let block_type = block.get("type").and_then(Value::as_str);
        let is_reasoning = block.get("textType").and_then(Value::as_str) == Some("reasoning");
        if block_type != Some("text") || is_reasoning {
            if !texts.is_empty() {
                break;
            }
            continue;
        }
        texts.insert(
            0,
            block
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
    }
    let text = texts.join("").trim().to_string();
    if text.is_empty() {
        return None;
    }
    let count = text.chars().count();
    if count > QUICK_STATUS_PREVIOUS_MAX_CHARS {
        Some(
            text.chars()
                .skip(count - QUICK_STATUS_PREVIOUS_MAX_CHARS)
                .collect(),
        )
    } else {
        Some(text)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReplySnapshot {
    pub blocks: Vec<Value>,
    pub is_complete: bool,
}

pub struct QuickStatusRequest {
    pub message_id: String,
    pub prompt: String,
    pub model: String,
    pub previous: Option<String>,
    pub read_reply: Box<dyn Fn() -> Option<ReplySnapshot> + Send + Sync>,
    pub auth_token: Option<String>,
}

fn default_auth_token() -> Option<String> {
    let home = crate::config::home_dir_from_env(|key| std::env::var(key).ok())?;
    let mut config = crate::config::Config::new(
        "freebuff",
        std::env::consts::OS,
        &home,
        std::process::id(),
        false,
    );
    config.config_dir = crate::project_files::get_config_dir();
    crate::login::read_auth_token(&config)
}

fn take_chars_from_start(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// Ask once for a reply's quick status line. Never throws.
pub async fn request_quick_status(request: QuickStatusRequest) {
    let message_id = request.message_id.clone();
    if lines_slot()
        .lock()
        .map(|lines| lines.contains_key(&message_id))
        .unwrap_or(false)
    {
        return;
    }
    let Some(auth_token) = request.auth_token.clone().or_else(default_auth_token) else {
        return;
    };
    if let Ok(mut lines) = lines_slot().lock() {
        lines.insert(message_id.clone(), None);
        while lines.len() > MAX_REPLIES {
            let Some(first_key) = lines.keys().next().cloned() else {
                break;
            };
            lines.remove(&first_key);
        }
    }
    let client = reqwest::Client::new();
    let url = format!("{}{QUICK_STATUS_PATH}", WEBSITE_URL);
    let prompt = take_chars_from_start(&request.prompt, QUICK_STATUS_PROMPT_MAX_CHARS);
    let previous = request.previous.as_deref().map(|previous| {
        let count = previous.chars().count();
        if count > QUICK_STATUS_PREVIOUS_MAX_CHARS {
            previous
                .chars()
                .skip(count - QUICK_STATUS_PREVIOUS_MAX_CHARS)
                .collect::<String>()
        } else {
            previous.to_string()
        }
    });
    let response = client
        .post(url)
        .bearer_auth(&auth_token)
        .timeout(Duration::from_millis(REQUEST_TIMEOUT_MS))
        .json(&json!({
            "prompt": prompt,
            "model": request.model,
            "previous": previous,
            "surface": "cli",
        }))
        .send()
        .await;
    let Ok(response) = response else {
        return;
    };
    if !response.status().is_success() {
        return;
    }
    let Ok(answer) = response.json::<Value>().await else {
        return;
    };
    let text = answer
        .get("text")
        .and_then(Value::as_str)
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    if text.is_empty() {
        return;
    }
    let still_pending = lines_slot()
        .lock()
        .map(|lines| lines.contains_key(&message_id))
        .unwrap_or(false);
    if !still_pending {
        return;
    }
    let reply = (request.read_reply)();
    if reply.as_ref().is_some_and(|reply| reply.is_complete) {
        return;
    }
    if let Some(reply) = reply.as_ref()
        && reply_started(Some(reply.blocks.as_slice()))
    {
        return;
    }
    if let Ok(mut lines) = lines_slot().lock() {
        lines.insert(message_id, Some(text));
    }
    notify();
}

/// Take a reply's line down and drop one still on its way.
pub fn forget_quick_status(message_id: &str) {
    let line = lines_slot()
        .lock()
        .ok()
        .and_then(|mut lines| lines.remove(message_id));
    if line.flatten().is_some() {
        notify();
    }
}

/// The reply's line, once it has one.
pub fn quick_status_line(message_id: &str) -> Option<String> {
    lines_slot()
        .lock()
        .ok()
        .and_then(|lines| lines.get(message_id).cloned().flatten())
}

/// The reply's line while its turn works, else None.
pub fn use_quick_status_line(message_id: &str, is_complete: Option<bool>) -> Option<String> {
    if is_complete == Some(true) {
        return None;
    }
    quick_status_line(message_id)
}

pub fn reset_quick_status_for_tests() {
    if let Ok(mut lines) = lines_slot().lock() {
        lines.clear();
    }
    notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_and_reply_helpers() {
        assert_eq!(
            quick_status_prompt("  hello ", false, false, false).as_deref(),
            Some("hello")
        );
        assert_eq!(quick_status_prompt("hello", true, false, false), None);
        assert_eq!(quick_status_prompt("/compact", false, false, false), None);
        let messages = vec![json!({
            "id": "ai-1",
            "blocks": [{ "type": "text", "content": "answer" }]
        })];
        assert_eq!(last_reply_text(&messages).as_deref(), Some("answer"));
    }
}
