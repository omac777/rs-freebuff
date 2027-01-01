//! Streaming stop-sequence handler with partial-tag buffering.
//! Ported from `common/src/util/stop-sequence.ts`.

use std::collections::BTreeMap;

fn suffix_prefix_overlap(text: &str, pattern: &str) -> String {
    let max_len = text.len().min(pattern.len());
    for len in (1..=max_len).rev() {
        if !text.is_char_boundary(text.len() - len) || !pattern.is_char_boundary(len) {
            continue;
        }
        if text[text.len() - len..] == pattern[..len] {
            return pattern[..len].to_string();
        }
    }
    String::new()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopSequenceResult {
    pub text: Option<String>,
    pub end_of_stream: bool,
}

pub struct StopSequenceHandler {
    buffer: String,
    finished: bool,
    stop_sequences: Vec<String>,
}

impl StopSequenceHandler {
    pub fn new(stop_sequences: Option<Vec<String>>) -> Self {
        Self {
            buffer: String::new(),
            finished: false,
            stop_sequences: stop_sequences.unwrap_or_default(),
        }
    }

    pub fn process(&mut self, text: &str) -> StopSequenceResult {
        if self.finished {
            return StopSequenceResult {
                text: None,
                end_of_stream: true,
            };
        }
        self.buffer.push_str(text);
        let mut longest_overlap = String::new();
        for stop_sequence in &self.stop_sequences {
            if let Some(index) = self.buffer.find(stop_sequence) {
                self.finished = true;
                return StopSequenceResult {
                    text: Some(self.buffer[..index].to_string()),
                    end_of_stream: true,
                };
            }
        }
        for stop_sequence in &self.stop_sequences {
            let overlap = suffix_prefix_overlap(&self.buffer, stop_sequence);
            if overlap.len() > longest_overlap.len() {
                longest_overlap = overlap;
            }
        }
        let index = self.buffer.len() - longest_overlap.len();
        let processed = self.buffer[..index].to_string();
        self.buffer = self.buffer[index..].to_string();
        StopSequenceResult {
            text: Some(processed),
            end_of_stream: false,
        }
    }

    pub fn flush(&mut self) -> String {
        if self.finished {
            return String::new();
        }
        std::mem::take(&mut self.buffer)
    }
}

/// Map form matching the reference object shape.
pub fn stop_sequence_json(result: &StopSequenceResult) -> BTreeMap<String, serde_json::Value> {
    let mut out = BTreeMap::new();
    out.insert(
        "text".to_string(),
        result
            .text
            .clone()
            .map(serde_json::Value::String)
            .unwrap_or(serde_json::Value::Null),
    );
    out.insert(
        "endOfStream".to_string(),
        serde_json::Value::Bool(result.end_of_stream),
    );
    out
}
