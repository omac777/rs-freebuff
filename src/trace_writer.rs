//! Per-step agent trace writer.
//!
//! Port of `cli/src/utils/trace-writer.ts`.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use crate::project_files::{get_current_chat_dir, get_project_root};

const TRACE_FILENAME: &str = "trace.jsonl";

#[derive(Debug, Clone, Default)]
struct AgentTraceState {
    written_roles: Vec<String>,
    system: Option<String>,
    step_prompt: Option<String>,
}

fn iso_now() -> String {
    let now = OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.millisecond()
    )
}

fn is_dev(env: &BTreeMap<String, String>) -> bool {
    env.get("NEXT_PUBLIC_CB_ENVIRONMENT").map(String::as_str) == Some("dev")
}

/// Whether trace writing is enabled: always in dev, opt-in via CODEBUFF_TRACE.
pub fn is_trace_enabled(env: &BTreeMap<String, String>) -> bool {
    if is_dev(env) {
        return true;
    }
    env.get("CODEBUFF_TRACE").is_some_and(|value| {
        matches!(value.as_str(), "1" | "true" | "yes")
    })
}

pub fn is_trace_enabled_from_process_env() -> bool {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    is_trace_enabled(&env)
}

pub fn default_trace_file_path() -> Option<PathBuf> {
    let environment = std::env::var("NEXT_PUBLIC_CB_ENVIRONMENT").unwrap_or_default();
    if environment == "dev" {
        let root = get_project_root()?;
        Some(root.join("debug").join(TRACE_FILENAME))
    } else {
        Some(get_current_chat_dir()?.join(TRACE_FILENAME))
    }
}

pub struct TraceStepParams<'a> {
    pub agent_id: &'a str,
    pub agent_type: &'a str,
    pub run_id: &'a str,
    pub user_input_id: &'a str,
    pub step: i64,
    pub system: Option<&'a str>,
    pub messages: &'a [Value],
}

type ResolvePathFn = Box<dyn Fn() -> Option<PathBuf>>;

pub struct TraceWriter {
    resolve_trace_file_path: ResolvePathFn,
    agent_states: BTreeMap<String, AgentTraceState>,
    ensured_dir: Option<PathBuf>,
}

impl TraceWriter {
    pub fn new(resolve_trace_file_path: impl Fn() -> Option<PathBuf> + 'static) -> Self {
        Self {
            resolve_trace_file_path: Box::new(resolve_trace_file_path),
            agent_states: BTreeMap::new(),
            ensured_dir: None,
        }
    }

    /// Create a trace writer, or None when tracing is disabled.
    pub fn create(
        resolve_trace_file_path: impl Fn() -> Option<PathBuf> + 'static,
    ) -> Option<Self> {
        if !is_trace_enabled_from_process_env() {
            return None;
        }
        Some(Self::new(resolve_trace_file_path))
    }

    pub fn record_step(&mut self, params: &TraceStepParams<'_>) {
        let state = self
            .agent_states
            .entry(params.agent_id.to_string())
            .or_default();
        let base = json!({
            "agentId": params.agent_id,
            "agentType": params.agent_type,
            "runId": params.run_id,
            "userInputId": params.user_input_id,
            "step": params.step,
        });
        let timestamp = iso_now();
        let mut lines: Vec<String> = Vec::new();
        let append_line = |lines: &mut Vec<String>, mut value: Map<String, Value>| {
            let mut object = Map::new();
            object.insert("timestamp".to_string(), json!(timestamp));
            object.append(&mut value);
            lines.push(
                serde_json::to_string(&Value::Object(object)).unwrap_or_default(),
            );
        };
        let has_step_prompt = |message: &Value| {
            message
                .get("tags")
                .and_then(Value::as_array)
                .is_some_and(|tags| {
                    tags.iter().any(|tag| tag.as_str() == Some("STEP_PROMPT"))
                })
        };
        let history: Vec<&Value> = params
            .messages
            .iter()
            .filter(|message| !has_step_prompt(message))
            .collect();
        let step_prompt = params.messages.iter().find(|message| has_step_prompt(message));
        let rewritten = history.len() < state.written_roles.len()
            || state.written_roles.iter().enumerate().any(|(index, role)| {
                history
                    .get(index)
                    .and_then(|message| message.get("role"))
                    .and_then(Value::as_str)
                    != Some(role.as_str())
            });
        if rewritten {
            let mut record = base.clone();
            if let Some(object) = record.as_object_mut() {
                object.insert("type".into(), json!("history_rewritten"));
                object.insert(
                    "previousMessageCount".into(),
                    json!(state.written_roles.len()),
                );
                object.insert("messageCount".into(), json!(history.len()));
            }
            append_line(&mut lines, record.as_object().cloned().unwrap_or_default());
            state.written_roles.clear();
        }
        if let Some(system) = params.system
            && state.system.as_deref() != Some(system)
        {
            let mut record = base.clone();
            if let Some(object) = record.as_object_mut() {
                object.insert("type".into(), json!("system"));
                object.insert("system".into(), json!(system));
            }
            append_line(&mut lines, record.as_object().cloned().unwrap_or_default());
            state.system = Some(system.to_string());
        }
        if let Some(step_prompt) = step_prompt {
            let step_prompt_text = step_prompt
                .get("content")
                .map(serde_json::to_string)
                .and_then(Result::ok)
                .filter(|text| !text.is_empty());
            if let Some(step_prompt_text) = step_prompt_text
                && state.step_prompt.as_deref() != Some(step_prompt_text.as_str())
            {
                let mut record = base.clone();
                if let Some(object) = record.as_object_mut() {
                    object.insert("type".into(), json!("step_prompt"));
                    object.insert("message".into(), step_prompt.clone());
                }
                append_line(&mut lines, record.as_object().cloned().unwrap_or_default());
                state.step_prompt = Some(step_prompt_text);
            }
        }
        for (index, message) in history
            .iter()
            .enumerate()
            .skip(state.written_roles.len())
        {
            let mut record = base.clone();
            if let Some(object) = record.as_object_mut() {
                object.insert("type".into(), json!("message"));
                object.insert("index".into(), json!(index));
                object.insert("message".into(), (*message).clone());
            }
            append_line(&mut lines, record.as_object().cloned().unwrap_or_default());
        }
        state.written_roles = history
            .iter()
            .map(|message| {
                message
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        if lines.is_empty() {
            return;
        }
        let Some(file_path) = (self.resolve_trace_file_path)() else {
            return;
        };
        if let Some(dir) = file_path.parent()
            && self.ensured_dir.as_deref() != Some(dir)
        {
            let _ = fs::create_dir_all(dir);
            self.ensured_dir = Some(dir.to_path_buf());
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&file_path) {
            let _ = writeln!(file, "{}", lines.join("\n"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_new_messages_once() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-trace-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join(TRACE_FILENAME);
        let mut writer = TraceWriter::new({
            let path = path.clone();
            move || Some(path.clone())
        });
        let messages = vec![
            json!({ "role": "user", "content": "hi" }),
            json!({ "role": "system", "content": "step", "tags": ["STEP_PROMPT"] }),
        ];
        let params = TraceStepParams {
            agent_id: "a1",
            agent_type: "base",
            run_id: "r1",
            user_input_id: "u1",
            step: 0,
            system: Some("sys"),
            messages: &messages,
        };
        writer.record_step(&params);
        writer.record_step(&params);
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("history_rewritten") || lines[0].contains("system"));
        let _ = fs::remove_dir_all(&dir);
    }
}
