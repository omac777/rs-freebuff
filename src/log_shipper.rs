//! Client log shipping buffer and tunables.
//!
//! Port of the buffering core in `cli/src/utils/log-shipper.ts`. The HTTP
//! sender and background timer are host hooks here.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_BATCH: usize = 50;
pub const FLUSH_INTERVAL_MS: i64 = 10_000;
pub const MAX_BUFFER: usize = 1_000;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LogRecord {
    pub timestamp: String,
    pub level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprint_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Whether client log shipping is enabled for the given process environment.
pub fn should_ship_logs(env: &BTreeMap<String, String>) -> bool {
    match env.get("CODEBUFF_SHIP_LOGS").map(String::as_str) {
        Some("true") => true,
        Some("false") => false,
        _ => {
            let environment = env
                .get("NEXT_PUBLIC_CB_ENVIRONMENT")
                .map(String::as_str)
                .unwrap_or("prod");
            let is_dev = environment == "dev";
            let is_test = environment == "test";
            let is_ci = env
                .get("CODEBUFF_GITHUB_ACTIONS")
                .is_some_and(|value| value == "true");
            !is_dev && !is_test && !is_ci
        }
    }
}

/// One record ready for the wire. JSON data is already JSON-safe.
pub fn to_shippable_record(record: LogRecord) -> LogRecord {
    record
}

#[derive(Debug, Default)]
pub struct ClientLogBuffer {
    buffer: VecDeque<LogRecord>,
}

impl ClientLogBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Buffer one record, dropping the oldest past the cap.
    pub fn enqueue(&mut self, record: LogRecord) {
        while self.buffer.len() >= MAX_BUFFER {
            self.buffer.pop_front();
        }
        self.buffer.push_back(to_shippable_record(record));
    }

    pub fn take_batch(&mut self) -> Vec<LogRecord> {
        let count = self.buffer.len().min(MAX_BATCH);
        self.buffer.drain(..count).collect()
    }

    pub fn has_pending(&self) -> bool {
        !self.buffer.is_empty()
    }

    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    pub fn should_flush_now(&self) -> bool {
        self.buffer.len() >= MAX_BATCH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ships_by_env_and_batches() {
        let mut env = BTreeMap::new();
        assert!(should_ship_logs(&env));
        env.insert("CODEBUFF_GITHUB_ACTIONS".into(), "true".into());
        assert!(!should_ship_logs(&env));
        env.insert("CODEBUFF_SHIP_LOGS".into(), "true".into());
        assert!(should_ship_logs(&env));
        let mut buffer = ClientLogBuffer::new();
        for index in 0..51 {
            buffer.enqueue(LogRecord {
                message: format!("m{index}"),
                ..Default::default()
            });
        }
        assert!(buffer.should_flush_now());
        let batch = buffer.take_batch();
        assert_eq!(batch.len(), MAX_BATCH);
        assert!(batch[0].message.starts_with('m'));
    }
}
