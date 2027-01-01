//! CLI logger with JSONL file sink and remote payload shaping.
//!
//! Port of the logger core in `cli/src/utils/logger.ts`. Analytics event
//! dispatch and Axiom shipping are host hooks in this crate.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use crate::error_log_redaction::{
    clip_error_log_string, sanitize_error_log_data, summarize_analytics_value,
};

pub const CHAT_LOG_FILENAME: &str = "log.jsonl";
pub const LOGGING_LEVELS: [&str; 5] = ["info", "debug", "warn", "error", "fatal"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Info,
    Debug,
    Warn,
    Error,
    Fatal,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
            LogLevel::Warn => "warn",
            LogLevel::Error => "error",
            LogLevel::Fatal => "fatal",
        }
    }

    pub fn as_upper(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Debug => "DEBUG",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
            LogLevel::Fatal => "FATAL",
        }
    }

    pub fn is_error_level(self) -> bool {
        matches!(self, LogLevel::Error | LogLevel::Fatal)
    }
}

pub type LoggerContext = BTreeMap<String, String>;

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

/// Serialize a JSON value with no failure path.
pub fn safe_stringify(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

pub fn is_empty_object(value: &Value) -> bool {
    value.as_object().is_some_and(Map::is_empty)
}

/// What a record sends off the machine: errors and fatal records are
/// sanitized and messages are clipped.
pub fn remote_log_payload(
    level: LogLevel,
    data: Option<Value>,
    message: &str,
) -> (Option<Value>, String) {
    if !level.is_error_level() {
        return (data, message.to_string());
    }
    (
        data.map(sanitize_error_log_data),
        clip_error_log_string(message),
    )
}

/// The `data` an Axiom mirror record carries.
pub fn select_axiom_log_data(
    level: LogLevel,
    data: Option<Value>,
    full_telemetry: bool,
    sanitized_error_data: Option<Value>,
) -> Option<Value> {
    if level.is_error_level() {
        return match sanitized_error_data {
            Some(data) => Some(data),
            None => data.map(sanitize_error_log_data),
        };
    }
    match data {
        None => None,
        Some(data) if full_telemetry => Some(data),
        Some(data) => Some(summarize_analytics_value(&data)),
    }
}

pub struct CliLogger {
    context: Mutex<LoggerContext>,
    log_path: Mutex<Option<PathBuf>>,
}

impl Default for CliLogger {
    fn default() -> Self {
        Self::new()
    }
}

impl CliLogger {
    pub fn new() -> Self {
        Self {
            context: Mutex::new(LoggerContext::new()),
            log_path: Mutex::new(None),
        }
    }

    pub fn set_context(&self, key: &str, value: Option<&str>) {
        if let Ok(mut context) = self.context.lock() {
            match value {
                Some(value) => {
                    context.insert(key.to_string(), value.to_string());
                }
                None => {
                    context.remove(key);
                }
            }
        }
    }

    pub fn context(&self) -> LoggerContext {
        self.context
            .lock()
            .map(|context| context.clone())
            .unwrap_or_default()
    }

    pub fn set_log_path(&self, path: Option<&Path>) {
        if let Ok(mut log_path) = self.log_path.lock() {
            *log_path = path.map(Path::to_path_buf);
        }
    }

    fn write_line(&self, level: LogLevel, data: Option<&Value>, message: &str) {
        let Ok(path) = self.log_path.lock() else {
            return;
        };
        let Some(path) = path.as_ref() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut object = Map::new();
        object.insert("level".into(), json!(level.as_upper()));
        object.insert("timestamp".into(), json!(iso_now()));
        if let Ok(context) = self.context.lock() {
            for (key, value) in context.iter() {
                object.insert(key.clone(), json!(value));
            }
        }
        if let Some(data) = data
            && !is_empty_object(data)
        {
            object.insert("data".into(), data.clone());
        }
        object.insert("msg".into(), json!(message));
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{}", safe_stringify(&Value::Object(object)));
        }
    }

    /// Log a record to the configured file sink. Network and analytics
    /// delivery are host hooks.
    pub fn log(&self, level: LogLevel, data: Option<Value>, message: &str) {
        self.write_line(level, data.as_ref(), message);
    }

    pub fn info(&self, data: Option<Value>, message: &str) {
        self.log(LogLevel::Info, data, message);
    }

    pub fn debug(&self, data: Option<Value>, message: &str) {
        self.log(LogLevel::Debug, data, message);
    }

    pub fn warn(&self, data: Option<Value>, message: &str) {
        self.log(LogLevel::Warn, data, message);
    }

    pub fn error(&self, data: Option<Value>, message: &str) {
        self.log(LogLevel::Error, data, message);
    }

    pub fn fatal(&self, data: Option<Value>, message: &str) {
        self.log(LogLevel::Fatal, data, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_remote_payloads() {
        let (data, message) = remote_log_payload(
            LogLevel::Error,
            Some(json!({ "messages": [1, 2], "code": "x" })),
            &"m".repeat(2_100),
        );
        assert!(message.ends_with("chars omitted]"));
        assert_eq!(
            data.as_ref()
                .and_then(|value| value.pointer("/messages/kind"))
                .and_then(Value::as_str),
            Some("array")
        );
        let summary = select_axiom_log_data(LogLevel::Info, Some(json!("text")), false, None)
            .unwrap();
        assert_eq!(summary.get("kind").and_then(Value::as_str), Some("string"));
        let full = select_axiom_log_data(LogLevel::Info, Some(json!("text")), true, None)
            .unwrap();
        assert_eq!(full.as_str(), Some("text"));
    }

    #[test]
    fn writes_json_lines() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-logger-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let logger = CliLogger::new();
        logger.set_context("clientSessionId", Some("s1"));
        logger.set_log_path(Some(&dir.join("log.jsonl")));
        logger.info(Some(json!({ "x": 1 })), "hello");
        let text = fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let line: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(line.get("level").and_then(Value::as_str), Some("INFO"));
        assert_eq!(line.get("clientSessionId").and_then(Value::as_str), Some("s1"));
        let _ = fs::remove_dir_all(&dir);
    }
}
