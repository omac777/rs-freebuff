//! Chat history, chat sidecar metadata, titles, and prompt history.
//!
//! Port of `cli/src/utils/chat-meta.ts`, `chat-title.ts`, `chat-history.ts`,
//! and `message-history.ts`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::thread_title::{sanitize_thread_title, THREAD_TITLE_INPUT_MAX_CHARS};

pub const CHAT_MESSAGES_FILENAME: &str = "chat-messages.json";
pub const CHAT_META_FILENAME: &str = "chat-meta.json";
pub const CHAT_TITLE_FILENAME: &str = "chat-title.txt";
pub const CHAT_LOG_FILENAME: &str = "log.jsonl";

const MAX_LOG_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MIN_LOG_AGE_MS: u64 = 14 * 24 * 60 * 60 * 1000;
const MAX_HISTORY_SIZE: usize = 1000;
const TITLE_TIMEOUT_MS: u64 = 25_000;
pub const WEBSITE_URL: &str = "https://freebuff.com";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMeta {
    pub message_count: i64,
    pub first_prompt: String,
    pub messages_size: u64,
    pub messages_mtime_ms: f64,
}

fn mtime_ms(metadata: &fs::Metadata) -> f64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0)
}

pub fn get_first_user_prompt(messages: &[Value]) -> String {
    for message in messages {
        if message.get("variant").and_then(Value::as_str) == Some("user")
            && let Some(content) = message.get("content").and_then(Value::as_str)
        {
            let content = content.trim();
            if content.chars().count() > 100 {
                let prefix: String = content.chars().take(97).collect();
                return format!("{prefix}...");
            }
            return content.to_string();
        }
    }
    "(empty chat)".to_string()
}

pub fn write_file_atomic(path: &Path, content: &str) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if fs::create_dir_all(parent).is_err() {
        return false;
    }
    let temp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default(),
        std::process::id()
    ));
    if fs::write(&temp, content).is_err() {
        return false;
    }
    if fs::rename(&temp, path).is_err() {
        let _ = fs::remove_file(&temp);
        return false;
    }
    true
}

pub fn write_chat_meta(chat_dir: &Path, messages: &[Value]) -> bool {
    let Ok(stats) = fs::metadata(chat_dir.join(CHAT_MESSAGES_FILENAME)) else {
        return false;
    };
    let meta = ChatMeta {
        message_count: messages.len() as i64,
        first_prompt: get_first_user_prompt(messages),
        messages_size: stats.len(),
        messages_mtime_ms: mtime_ms(&stats),
    };
    let Ok(content) = serde_json::to_string(&meta) else {
        return false;
    };
    write_file_atomic(&chat_dir.join(CHAT_META_FILENAME), &content)
}

pub fn read_chat_meta(chat_dir: &Path) -> Option<ChatMeta> {
    let raw = fs::read_to_string(chat_dir.join(CHAT_META_FILENAME)).ok()?;
    let meta: ChatMeta = serde_json::from_str(&raw).ok()?;
    let stats = fs::metadata(chat_dir.join(CHAT_MESSAGES_FILENAME)).ok()?;
    if stats.len() != meta.messages_size || mtime_ms(&stats) != meta.messages_mtime_ms {
        return None;
    }
    Some(meta)
}

pub fn read_chat_title(chat_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(chat_dir.join(CHAT_TITLE_FILENAME)).ok()?;
    sanitize_thread_title(&raw)
}

/// Ask the free title endpoint for a chat title and save it beside the chat.
pub async fn title_chat(
    client: &reqwest::Client,
    base_url: &str,
    auth_token: Option<&str>,
    chat_dir: &Path,
    prompt: &str,
) -> Option<String> {
    let auth_token = auth_token.filter(|token| !token.is_empty())?;
    if prompt.trim().is_empty() {
        return None;
    }
    let truncated: String = prompt.chars().take(THREAD_TITLE_INPUT_MAX_CHARS).collect();
    let url = format!(
        "{}/api/v1/freebuff/title",
        base_url.trim_end_matches('/')
    );
    let response = client
        .post(url)
        .bearer_auth(auth_token)
        .timeout(Duration::from_millis(TITLE_TIMEOUT_MS))
        .json(&json!({ "prompt": truncated, "surface": "cli" }))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let data: Value = response.json().await.ok()?;
    let title = sanitize_thread_title(data.get("title").and_then(Value::as_str)?)?;
    write_file_atomic(&chat_dir.join(CHAT_TITLE_FILENAME), &title);
    Some(title)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatHistoryEntry {
    pub chat_id: String,
    pub last_prompt: String,
    pub title: Option<String>,
    pub timestamp: SystemTime,
    pub message_count: i64,
    pub unreadable: bool,
}

fn chats_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("chats")
}

/// List chats, most recent first.
pub fn get_all_chats(data_dir: &Path, max_chats: usize) -> Vec<ChatHistoryEntry> {
    let Ok(entries) = fs::read_dir(chats_dir(data_dir)) else {
        return Vec::new();
    };
    struct Info {
        chat_id: String,
        chat_path: PathBuf,
        messages_path: PathBuf,
        mtime: SystemTime,
    }
    let mut infos: Vec<Info> = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        let chat_path = entry.path();
        let Ok(metadata) = fs::metadata(&chat_path) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let mtime = metadata.modified().unwrap_or(UNIX_EPOCH);
        let messages_path = chat_path.join(CHAT_MESSAGES_FILENAME);
        infos.push(Info {
            chat_id: file_name,
            chat_path,
            messages_path,
            mtime,
        });
    }
    infos.sort_by_key(|info| std::cmp::Reverse(info.mtime));
    infos.truncate(max_chats);
    let mut chats = Vec::new();
    for info in infos {
        let parsed = (|| -> Result<(i64, String), ()> {
            if !info.messages_path.exists() {
                return Ok((0, "(empty chat)".to_string()));
            }
            if let Some(meta) = read_chat_meta(&info.chat_path) {
                return Ok((meta.message_count, meta.first_prompt));
            }
            let content = fs::read_to_string(&info.messages_path).map_err(|_| ())?;
            let messages: Vec<Value> = serde_json::from_str(&content).map_err(|_| ())?;
            Ok((
                messages.len() as i64,
                get_first_user_prompt(&messages),
            ))
        })();
        match parsed {
            Ok((message_count, last_prompt)) => {
                if message_count > 0 {
                    chats.push(ChatHistoryEntry {
                        chat_id: info.chat_id,
                        last_prompt,
                        title: read_chat_title(&info.chat_path),
                        timestamp: info.mtime,
                        message_count,
                        unreadable: false,
                    });
                }
            }
            Err(()) => chats.push(ChatHistoryEntry {
                chat_id: info.chat_id,
                last_prompt: "(unreadable chat)".to_string(),
                title: None,
                timestamp: info.mtime,
                message_count: 0,
                unreadable: true,
            }),
        }
    }
    chats
}

/// Delete oversized old log files. Chat history files are untouched.
pub fn trim_oversized_chat_logs(data_dir: &Path, now_ms: u64) {
    let Ok(entries) = fs::read_dir(chats_dir(data_dir)) else {
        return;
    };
    let delete_before = now_ms.saturating_sub(MIN_LOG_AGE_MS);
    for entry in entries.flatten() {
        let log_file = entry.path().join(CHAT_LOG_FILENAME);
        let Ok(stats) = fs::metadata(&log_file) else {
            continue;
        };
        if stats.len() > MAX_LOG_FILE_BYTES {
            let modified_ms = stats
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as u64)
                .unwrap_or(u64::MAX);
            if modified_ms < delete_before {
                let _ = fs::remove_file(&log_file);
            }
        }
    }
}

pub fn delete_chat_session(data_dir: &Path, chat_id: &str) -> bool {
    let safe_chat_id = chat_id.trim();
    if safe_chat_id.is_empty()
        || safe_chat_id == "."
        || safe_chat_id == ".."
        || Path::new(safe_chat_id).file_name().and_then(|name| name.to_str())
            != Some(safe_chat_id)
    {
        return false;
    }
    let chat_path = chats_dir(data_dir).join(safe_chat_id);
    let Ok(metadata) = fs::metadata(&chat_path) else {
        return false;
    };
    if !metadata.is_dir() {
        return false;
    }
    fs::remove_dir_all(chat_path).is_ok()
}

pub fn format_relative_time(timestamp: SystemTime, now: SystemTime) -> String {
    let diff_secs = now
        .duration_since(timestamp)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let diff_mins = diff_secs / 60;
    let diff_hours = diff_mins / 60;
    let diff_days = diff_hours / 24;
    if diff_secs < 60 {
        "just now".to_string()
    } else if diff_mins < 60 {
        format!("{diff_mins}m ago")
    } else if diff_hours < 24 {
        format!("{diff_hours}h ago")
    } else if diff_days == 1 {
        "yesterday".to_string()
    } else if diff_days < 7 {
        format!("{diff_days}d ago")
    } else {
        let datetime = timestamp
            .duration_since(UNIX_EPOCH)
            .map(|duration| {
                time::OffsetDateTime::from_unix_timestamp(duration.as_secs() as i64)
                    .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
            })
            .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
        format!(
            "{}/{}/{}",
            datetime.month() as u8,
            datetime.day(),
            datetime.year()
        )
    }
}

fn timestamp_hhmm() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!("{:02}:{:02}", now.hour(), now.minute())
}

pub fn get_user_message(
    message: &str,
    blocks: Option<Vec<Value>>,
    attachments: Option<Vec<Value>>,
    text_attachments: Option<Vec<Value>>,
    file_attachments: Option<Vec<Value>>,
) -> Value {
    let mut object = serde_json::Map::new();
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    object.insert("id".into(), Value::String(format!("user-{millis}")));
    object.insert("variant".into(), Value::String("user".into()));
    if let Some(blocks) = blocks {
        object.insert("content".into(), Value::String(String::new()));
        object.insert("blocks".into(), Value::Array(blocks));
    } else {
        object.insert("content".into(), Value::String(message.to_string()));
    }
    object.insert("timestamp".into(), Value::String(timestamp_hhmm()));
    for (key, value) in [
        ("attachments", attachments),
        ("textAttachments", text_attachments),
        ("fileAttachments", file_attachments),
    ] {
        if let Some(value) = value.filter(|values| !values.is_empty()) {
            object.insert(key.into(), Value::Array(value));
        }
    }
    Value::Object(object)
}

pub fn get_system_message(content: &str, blocks: Option<Vec<Value>>) -> Value {
    let mut object = serde_json::Map::new();
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    object.insert("id".into(), Value::String(format!("sys-{millis}")));
    object.insert("variant".into(), Value::String("ai".into()));
    if let Some(blocks) = blocks {
        object.insert("content".into(), Value::String(String::new()));
        object.insert("blocks".into(), Value::Array(blocks));
    } else {
        object.insert("content".into(), Value::String(content.to_string()));
    }
    object.insert("timestamp".into(), Value::String(timestamp_hhmm()));
    Value::Object(object)
}

pub fn get_message_history_path(config_dir: &Path) -> PathBuf {
    config_dir.join("message-history.json")
}

pub fn load_message_history(config_dir: &Path) -> Vec<String> {
    let path = get_message_history_path(config_dir);
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

pub fn save_message_history(config_dir: &Path, history: &[String]) {
    let _ = fs::create_dir_all(config_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(config_dir, fs::Permissions::from_mode(0o700));
    }
    let limited: &[String] = if history.len() > MAX_HISTORY_SIZE {
        &history[history.len() - MAX_HISTORY_SIZE..]
    } else {
        history
    };
    let Ok(content) = serde_json::to_string_pretty(limited) else {
        return;
    };
    let path = get_message_history_path(config_dir);
    let temp = config_dir.join(format!(
        "message-history.json.{}.{}.tmp",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let Ok(mut file) = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)
        else {
            return;
        };
        if file.write_all(content.as_bytes()).is_err() {
            let _ = fs::remove_file(&temp);
            return;
        }
    }
    #[cfg(not(unix))]
    {
        if fs::write(&temp, content).is_err() {
            return;
        }
    }
    if fs::rename(&temp, &path).is_err() {
        let _ = fs::remove_file(&temp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_prompt_truncates_and_skips_ai() {
        let messages = vec![
            json!({ "variant": "ai", "content": "hi" }),
            json!({ "variant": "user", "content": "  hello  " }),
        ];
        assert_eq!(get_first_user_prompt(&messages), "hello");
        let long = "x".repeat(150);
        let messages = vec![json!({ "variant": "user", "content": long })];
        let prompt = get_first_user_prompt(&messages);
        assert!(prompt.ends_with("..."));
        assert_eq!(prompt.chars().count(), 100);
        assert_eq!(get_first_user_prompt(&[]), "(empty chat)");
    }

    #[test]
    fn chat_meta_round_trip_and_history() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-chat-history-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let chat_dir = dir.join("chats").join("chat-1");
        fs::create_dir_all(&chat_dir).expect("create chat dir");
        let messages = vec![json!({ "variant": "user", "content": "hello" })];
        fs::write(
            chat_dir.join(CHAT_MESSAGES_FILENAME),
            serde_json::to_string(&messages).unwrap(),
        )
        .unwrap();
        assert!(write_chat_meta(&chat_dir, &messages));
        let meta = read_chat_meta(&chat_dir).expect("meta");
        assert_eq!(meta.message_count, 1);
        assert_eq!(meta.first_prompt, "hello");
        let chats = get_all_chats(&dir, 500);
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].chat_id, "chat-1");
        assert!(delete_chat_session(&dir, "chat-1"));
        assert!(!delete_chat_session(&dir, "../x"));
        let config = dir.join("config");
        save_message_history(&config, &["one".into(), "two".into()]);
        assert_eq!(load_message_history(&config), vec!["one", "two"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
