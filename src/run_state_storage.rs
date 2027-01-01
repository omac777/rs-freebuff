//! Persistence for chat run state and message transcripts.
//!
//! Port of `cli/src/utils/run-state-storage.ts`.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::chat_history::{CHAT_MESSAGES_FILENAME, write_chat_meta};
use crate::project_files::{
    get_current_chat_dir, get_most_recent_chat_dir, get_project_data_dir, most_recent_chat_dir_in,
};
use crate::safe_json::{classify_stringify_error, serialize_for_persistence};
use crate::write_file_atomic::{write_file_atomic, write_file_atomic_async};

pub const RUN_STATE_FILENAME: &str = "run-state.json";
pub const SAVE_LOG_INTERVAL_MS: f64 = (5 * 60 * 1000) as f64;

#[derive(Debug, Clone, PartialEq)]
pub struct SavedChatState {
    pub run_state: Value,
    pub messages: Vec<Value>,
    pub chat_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveChatState {
    pub run_state: Value,
    pub messages: Vec<Value>,
}

type LiveProviderFn = Box<dyn Fn() -> Option<LiveChatState> + Send + Sync>;

struct LiveChatStateProvider {
    owner_id: String,
    chat_dir: PathBuf,
    provide: LiveProviderFn,
}

fn live_provider_slot() -> &'static Mutex<Option<LiveChatStateProvider>> {
    static SLOT: OnceLock<Mutex<Option<LiveChatStateProvider>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn pending_checkpoints() -> &'static Mutex<BTreeMap<PathBuf, LiveChatState>> {
    static PENDING: OnceLock<Mutex<BTreeMap<PathBuf, LiveChatState>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn drain_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn chat_dir_override_slot() -> &'static Mutex<Option<PathBuf>> {
    static SLOT: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn save_issue_last_logged_at() -> &'static Mutex<HashMap<String, f64>> {
    static MAP: OnceLock<Mutex<HashMap<String, f64>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or(0.0)
}

/// Register a provider for the in-flight chat state.
pub fn set_live_chat_state_provider(owner_id: &str, provide: LiveProviderFn) {
    if let Ok(mut slot) = live_provider_slot().lock() {
        let chat_dir = resolve_current_chat_dir();
        *slot = Some(LiveChatStateProvider {
            owner_id: owner_id.to_string(),
            chat_dir,
            provide,
        });
    }
}

pub fn clear_live_chat_state_provider(owner_id: &str) {
    if let Ok(mut slot) = live_provider_slot().lock()
        && slot
            .as_ref()
            .map(|provider| provider.owner_id == owner_id)
            .unwrap_or(false)
    {
        *slot = None;
    }
}

/// Synchronously persist the in-flight chat state.
pub fn flush_live_chat_state() {
    let pending: Vec<(PathBuf, LiveChatState)> = match pending_checkpoints().lock() {
        Ok(map) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Err(_) => return,
    };
    let _ = pending_checkpoints().lock().map(|mut map| map.clear());
    for (chat_dir, state) in pending {
        save_chat_state(&state.run_state, &state.messages, &chat_dir);
    }
    let provider_state = {
        let Ok(slot) = live_provider_slot().lock() else {
            return;
        };
        let Some(provider) = slot.as_ref() else {
            return;
        };
        if provider.chat_dir != resolve_current_chat_dir() {
            return;
        }
        let state = (provider.provide)();
        state.map(|state| (provider.chat_dir.clone(), state))
    };
    if let Some((chat_dir, state)) = provider_state {
        save_chat_state(&state.run_state, &state.messages, &chat_dir);
    }
}

pub fn set_chat_dir_override_for_testing(dir: Option<&Path>) {
    if let Ok(mut slot) = chat_dir_override_slot().lock() {
        *slot = dir.map(Path::to_path_buf);
    }
}

/// Resolve the directory of the currently active chat.
pub fn resolve_current_chat_dir() -> PathBuf {
    if let Ok(slot) = chat_dir_override_slot().lock()
        && let Some(dir) = slot.as_ref()
    {
        let _ = fs::create_dir_all(dir);
        return dir.clone();
    }
    get_current_chat_dir().unwrap_or_else(|| std::env::temp_dir().join("freebuff-chat"))
}

pub fn should_log_save_issue(key: &str) -> bool {
    let now = now_ms();
    let Ok(mut map) = save_issue_last_logged_at().lock() else {
        return true;
    };
    if let Some(last) = map.get(key)
        && now - *last < SAVE_LOG_INTERVAL_MS
    {
        return false;
    }
    map.insert(key.to_string(), now);
    true
}

pub fn classify_save_error(error: &str) -> &'static str {
    if let Some(kind) = classify_stringify_error(error) {
        return kind;
    }
    const DISK_ERRORS: [&str; 8] = [
        "ENOSPC", "EDQUOT", "EROFS", "EPERM", "EACCES", "EBUSY", "EMFILE", "ENFILE",
    ];
    if DISK_ERRORS.iter().any(|code| error.contains(code)) {
        return "disk";
    }
    "other"
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatShapeSummary {
    pub message_count: Option<usize>,
    pub block_count: usize,
    pub run_state_keys: Vec<String>,
}

pub fn chat_shape_summary(run_state: &Value, messages: &[Value]) -> ChatShapeSummary {
    let block_count = messages
        .iter()
        .map(|message| {
            message
                .get("blocks")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0)
        })
        .sum();
    let run_state_keys = run_state
        .as_object()
        .map(|object| object.keys().take(20).cloned().collect())
        .unwrap_or_default();
    ChatShapeSummary {
        message_count: Some(messages.len()),
        block_count,
        run_state_keys,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SerializedChatState {
    pub run_state_json: Option<String>,
    pub messages_json: Option<String>,
}

fn is_persistable_json(json: &str, part: &str) -> bool {
    let prefix = if part == "messages" { '[' } else { '{' };
    json.starts_with(prefix)
}

fn serialize_chat_state(
    run_state: &Value,
    messages: &[Value],
    _chat_dir: &Path,
) -> SerializedChatState {
    let mut result = SerializedChatState::default();
    for part in ["runState", "messages"] {
        let value = if part == "runState" {
            run_state.clone()
        } else {
            Value::Array(messages.to_vec())
        };
        let Ok(serialized) = serialize_for_persistence(&value) else {
            continue;
        };
        if !is_persistable_json(&serialized.json, part) {
            continue;
        }
        if part == "runState" {
            result.run_state_json = Some(serialized.json);
        } else {
            result.messages_json = Some(serialized.json);
        }
    }
    result
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Save both the run state and messages to disk.
pub fn save_chat_state(run_state: &Value, messages: &[Value], chat_dir: &Path) -> bool {
    let serialized = serialize_chat_state(run_state, messages, chat_dir);
    if serialized.run_state_json.is_none() && serialized.messages_json.is_none() {
        return false;
    }
    let result = (|| -> std::io::Result<()> {
        ensure_private_dir(chat_dir)?;
        if let Some(json) = &serialized.run_state_json {
            write_file_atomic(&chat_dir.join(RUN_STATE_FILENAME), json)?;
        }
        if let Some(json) = &serialized.messages_json {
            write_file_atomic(&chat_dir.join(CHAT_MESSAGES_FILENAME), json)?;
            write_chat_meta(chat_dir, messages);
        }
        Ok(())
    })();
    result.is_ok()
}

async fn save_chat_state_async(run_state: &Value, messages: &[Value], chat_dir: &Path) -> bool {
    let serialized = serialize_chat_state(run_state, messages, chat_dir);
    if serialized.run_state_json.is_none() && serialized.messages_json.is_none() {
        return false;
    }
    let result = async {
        ensure_private_dir(chat_dir)?;
        if let Some(json) = &serialized.run_state_json {
            write_file_atomic_async(&chat_dir.join(RUN_STATE_FILENAME), json).await?;
        }
        if let Some(json) = &serialized.messages_json {
            write_file_atomic_async(&chat_dir.join(CHAT_MESSAGES_FILENAME), json).await?;
            write_chat_meta(chat_dir, messages);
        }
        Ok::<(), std::io::Error>(())
    }
    .await;
    result.is_ok()
}

async fn drain_checkpoints() {
    let _guard = drain_lock().lock().await;
    loop {
        // Yield so serialization does not run on the scheduling tick.
        tokio::task::yield_now().await;
        let next = {
            let Ok(mut map) = pending_checkpoints().lock() else {
                return;
            };
            let Some(key) = map.keys().next().cloned() else {
                return;
            };
            let Some(state) = map.remove(&key) else {
                return;
            };
            (key, state)
        };
        let (chat_dir, state) = next;
        save_chat_state_async(&state.run_state, &state.messages, &chat_dir).await;
    }
}

/// Schedule an asynchronous, coalescing checkpoint save.
pub fn schedule_checkpoint_save(run_state: &Value, messages: &[Value], chat_dir: &Path) {
    if let Ok(mut map) = pending_checkpoints().lock() {
        map.insert(
            chat_dir.to_path_buf(),
            LiveChatState {
                run_state: run_state.clone(),
                messages: messages.to_vec(),
            },
        );
    }
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async {
            drain_checkpoints().await;
        });
    }
}

/// Wait until all queued checkpoint writes have flushed.
pub async fn settle_checkpoint_save() {
    drain_checkpoints().await;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistedOutcome {
    Ok,
    Missing,
    Damaged,
    Unpreserved,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PersistedChatFile {
    pub value: Option<Value>,
    pub outcome: PersistedOutcome,
}

fn quarantine_persisted_chat_file(file_path: &Path) -> PersistedChatFile {
    let quarantine = format!(
        "{}.corrupt-{}",
        file_path.display(),
        uuid::Uuid::new_v4()
    );
    if fs::rename(file_path, &quarantine).is_err() {
        return PersistedChatFile {
            value: None,
            outcome: PersistedOutcome::Unpreserved,
        };
    }
    PersistedChatFile {
        value: None,
        outcome: PersistedOutcome::Damaged,
    }
}

/// Read one chat-state file and quarantine damaged bytes before replacing.
pub fn read_persisted_chat_file(file_path: &Path, part: &str) -> PersistedChatFile {
    let raw = match fs::read_to_string(file_path) {
        Ok(raw) => raw,
        Err(error) => {
            if error.kind() == std::io::ErrorKind::NotFound {
                return PersistedChatFile {
                    value: None,
                    outcome: PersistedOutcome::Missing,
                };
            }
            return PersistedChatFile {
                value: None,
                outcome: PersistedOutcome::Unreadable,
            };
        }
    };
    let parsed: Value = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(_) => return quarantine_persisted_chat_file(file_path),
    };
    let shape_ok = if part == "messages" {
        parsed.is_array()
    } else {
        parsed.is_object()
    };
    if !shape_ok {
        return quarantine_persisted_chat_file(file_path);
    }
    PersistedChatFile {
        value: Some(parsed),
        outcome: PersistedOutcome::Ok,
    }
}

/// Resolve a chat id inside a chats directory, following links safely.
pub fn resolve_requested_chat_dir(chats_dir: &Path, chat_id: &str) -> Option<PathBuf> {
    let id = chat_id.trim();
    if id.is_empty() || id == "." || id == ".." {
        return None;
    }
    if id.contains('/') || id.contains('\\') {
        return None;
    }
    if Path::new(id).file_name().and_then(|name| name.to_str()) != Some(id) {
        return None;
    }
    let candidate_dir = chats_dir.join(id);
    let metadata = fs::metadata(&candidate_dir).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let real_chats = fs::canonicalize(chats_dir).ok()?;
    let real_candidate = fs::canonicalize(&candidate_dir).ok()?;
    if real_candidate.parent()? != real_chats {
        return None;
    }
    Some(candidate_dir)
}

/// Load run state and messages from a specific chat id or the most recent chat.
pub fn load_most_recent_chat_state(chat_id: Option<&str>) -> Option<SavedChatState> {
    let mut chat_dir: Option<PathBuf> = chat_dir_override_slot()
        .lock()
        .ok()
        .and_then(|slot| slot.clone());

    if chat_dir.is_none()
        && let Some(chat_id) = chat_id
        && !chat_id.trim().is_empty()
    {
        let base_dir = get_project_data_dir()
            .map(|data_dir| data_dir.join("chats"))
            .unwrap_or_else(resolve_current_chat_dir);
        chat_dir = resolve_requested_chat_dir(&base_dir, chat_id);
    }

    if chat_dir.is_none() {
        chat_dir = get_most_recent_chat_dir().or_else(|| {
            get_project_data_dir().and_then(|dir| most_recent_chat_dir_in(&dir))
        });
    }

    let chat_dir = chat_dir?;
    let run_state_path = chat_dir.join(RUN_STATE_FILENAME);
    let messages_path = chat_dir.join(CHAT_MESSAGES_FILENAME);

    let loaded_run_state = read_persisted_chat_file(&run_state_path, "runState");
    let loaded_messages = read_persisted_chat_file(&messages_path, "messages");

    let unsafe_outcome = |outcome: PersistedOutcome| {
        matches!(
            outcome,
            PersistedOutcome::Unpreserved | PersistedOutcome::Unreadable
        )
    };
    if unsafe_outcome(loaded_run_state.outcome) || unsafe_outcome(loaded_messages.outcome) {
        return None;
    }

    if loaded_run_state.value.is_none() && loaded_messages.value.is_none() {
        return None;
    }

    let mut run_state = loaded_run_state.value.unwrap_or_else(|| {
        json!({
            "output": {
                "type": "error",
                "message": "Previous run state could not be restored.",
            }
        })
    });
    if let Some(object) = run_state.as_object_mut()
        && !object.contains_key("traceSessionId")
    {
        object.insert(
            "traceSessionId".to_string(),
            Value::String(uuid::Uuid::new_v4().to_string()),
        );
    }
    let messages = loaded_messages
        .value
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let resolved_chat_id = chat_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string());

    Some(SavedChatState {
        run_state,
        messages,
        chat_id: resolved_chat_id,
    })
}

/// Duration helper matching the checkpoint log window.
pub fn save_log_interval() -> Duration {
    Duration::from_millis(SAVE_LOG_INTERVAL_MS as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_shape_summary_counts_blocks() {
        let run_state = json!({ "a": 1 });
        let messages = vec![json!({ "blocks": [1, 2, 3] })];
        let summary = chat_shape_summary(&run_state, &messages);
        assert_eq!(summary.message_count, Some(1));
        assert_eq!(summary.block_count, 3);
        assert_eq!(summary.run_state_keys, vec!["a".to_string()]);
    }

    #[test]
    fn requested_chat_dir_rejects_traversal() {
        let chats = std::env::temp_dir().join(format!(
            "rs-freebuff-chats-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&chats);
        fs::create_dir_all(chats.join("chat-1")).unwrap();
        assert!(resolve_requested_chat_dir(&chats, "../chat-1").is_none());
        assert_eq!(
            resolve_requested_chat_dir(&chats, "chat-1"),
            Some(chats.join("chat-1"))
        );
        let _ = fs::remove_dir_all(&chats);
    }
}
