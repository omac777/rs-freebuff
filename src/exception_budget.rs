//! Per-process exception occurrence budget for PostHog `$exception` events.
//! Ported from `common/src/util/exception-budget.ts`.

use std::collections::BTreeMap;

use serde_json::Value;

pub const MAX_DISTINCT_FINGERPRINTS: usize = 200;

fn fingerprint(properties: Option<&Value>) -> String {
    let first = properties
        .and_then(|properties| properties.get("$exception_list"))
        .and_then(Value::as_array)
        .and_then(|list| list.first());
    let kind = first
        .and_then(|item| item.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("Error");
    let value = first
        .and_then(|item| item.get("value"))
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .unwrap_or_default();
    format!("{kind}: {value}")
        .chars()
        .take(300)
        .collect()
}

/// True for occurrence counts 1, 10, 100, 1000, ... .
pub fn is_reported_occurrence(mut occurrence: u64) -> bool {
    while occurrence % 10 == 0 {
        occurrence /= 10;
    }
    occurrence == 1
}

#[derive(Default)]
pub struct ExceptionBudget {
    counts: BTreeMap<String, u64>,
}

impl ExceptionBudget {
    pub fn new() -> Self {
        Self::default()
    }

    /// Filter one PostHog event. Non-exception events pass through.
    /// Returns the event with `$exception_occurrence` stamped when kept,
    /// or None when the budget suppresses it.
    pub fn before_send(&mut self, event: Option<Value>) -> Option<Value> {
        let mut event = event?;
        let event_name = event.get("event").and_then(Value::as_str).unwrap_or("");
        if event_name != "$exception" {
            return Some(event);
        }
        let properties = event.get("properties").cloned();
        let key = fingerprint(properties.as_ref());
        let seen = self.counts.get(&key).copied();
        if seen.is_none() && self.counts.len() >= MAX_DISTINCT_FINGERPRINTS {
            return None;
        }
        let occurrence = seen.unwrap_or(0) + 1;
        self.counts.insert(key, occurrence);
        if !is_reported_occurrence(occurrence) {
            return None;
        }
        if let Some(map) = event.get_mut("properties").and_then(Value::as_object_mut) {
            map.insert("$exception_occurrence".to_string(), Value::from(occurrence));
        }
        Some(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ladder_keeps_first_and_tenth() {
        assert!(is_reported_occurrence(1));
        assert!(!is_reported_occurrence(2));
        assert!(is_reported_occurrence(10));
        assert!(is_reported_occurrence(100));
    }

    #[test]
    fn suppresses_repeats_per_fingerprint() {
        let mut budget = ExceptionBudget::new();
        let event = json!({
            "event": "$exception",
            "properties": {"$exception_list": [{"type": "Error", "value": "boom"}]}
        });
        let first = budget.before_send(Some(event.clone())).expect("first");
        assert_eq!(first.pointer("/properties/$exception_occurrence"), Some(&json!(1)));
        assert!(budget.before_send(Some(event.clone())).is_none());
        for _ in 0..8 {
            let _ = budget.before_send(Some(event.clone()));
        }
        let tenth = budget.before_send(Some(event)).expect("tenth");
        assert_eq!(tenth.pointer("/properties/$exception_occurrence"), Some(&json!(10)));
    }

    #[test]
    fn non_exception_passes_through() {
        let mut budget = ExceptionBudget::new();
        let event = json!({"event": "message_sent", "properties": {}});
        assert_eq!(budget.before_send(Some(event.clone())), Some(event));
    }
}
