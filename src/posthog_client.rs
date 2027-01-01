//! Native PostHog HTTP client for CLI analytics.
//! Replaces the `posthog-node` client used by `common/src/analytics-core.ts`.

use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::analytics::AnalyticsClient;
use crate::exception_budget::ExceptionBudget;

pub const DEFAULT_FLUSH_AT: usize = 20;
const MAX_QUEUED_EVENTS: usize = 10_000;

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

fn with_distinct_id(mut properties: Option<Value>, distinct_id: &str) -> Value {
    let mut map = match &mut properties {
        Some(Value::Object(map)) => std::mem::take(map),
        _ => Map::new(),
    };
    map.entry("distinct_id".to_string())
        .or_insert_with(|| Value::String(distinct_id.to_string()));
    map.insert("$lib".to_string(), Value::String("posthog-rust-native".to_string()));
    Value::Object(map)
}

fn exception_type(error: &Value) -> String {
    error
        .get("name")
        .and_then(Value::as_str)
        .or_else(|| error.get("type").and_then(Value::as_str))
        .unwrap_or("Error")
        .to_string()
}

fn exception_value(error: &Value) -> String {
    match error {
        Value::String(text) => text.clone(),
        Value::Object(map) => map
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| error.to_string()),
        other => other.to_string(),
    }
}

pub struct PostHogClient {
    api_key: String,
    host: String,
    queue: Mutex<Vec<Value>>,
    exception_budget: Mutex<ExceptionBudget>,
    flush_at: usize,
    client: reqwest::Client,
}

impl PostHogClient {
    pub fn new(api_key: &str, host: &str) -> Self {
        Self {
            api_key: api_key.to_string(),
            host: host.trim_end_matches('/').to_string(),
            queue: Mutex::new(Vec::new()),
            exception_budget: Mutex::new(ExceptionBudget::new()),
            flush_at: DEFAULT_FLUSH_AT,
            client: reqwest::Client::new(),
        }
    }

    pub fn with_flush_at(mut self, flush_at: usize) -> Self {
        self.flush_at = flush_at.max(1);
        self
    }

    fn enqueue(&self, event: Value) {
        let event = {
            let Ok(mut budget) = self.exception_budget.lock() else {
                return;
            };
            budget.before_send(Some(event))
        };
        let Some(event) = event else {
            return;
        };
        let Ok(mut queue) = self.queue.lock() else {
            return;
        };
        if queue.len() >= MAX_QUEUED_EVENTS {
            queue.remove(0);
        }
        queue.push(event);
    }

    pub fn pending(&self) -> usize {
        self.queue.lock().map(|queue| queue.len()).unwrap_or(0)
    }

    fn base_event(distinct_id: &str, event: &str, properties: Option<Value>) -> Value {
        json!({
            "event": event,
            "distinct_id": distinct_id,
            "properties": with_distinct_id(properties, distinct_id),
            "timestamp": iso_now(),
            "uuid": Uuid::new_v4().to_string(),
        })
    }
}

#[async_trait]
impl AnalyticsClient for PostHogClient {
    fn capture(&self, distinct_id: &str, event: &str, properties: Option<&Value>) {
        self.enqueue(Self::base_event(
            distinct_id,
            event,
            properties.cloned(),
        ));
    }

    fn alias(&self, distinct_id: &str, alias: &str) {
        self.enqueue(Self::base_event(
            distinct_id,
            "$create_alias",
            Some(json!({ "alias": alias })),
        ));
    }

    fn identify(&self, distinct_id: &str, properties: Option<&Value>) {
        let mut props = properties.cloned().unwrap_or_else(|| json!({}));
        if let Some(map) = props.as_object_mut() {
            map.insert("$set".to_string(), properties.cloned().unwrap_or_else(|| json!({})));
        }
        self.enqueue(Self::base_event(distinct_id, "$identify", Some(props)));
    }

    fn capture_exception(&self, error: &Value, user_id: &str, properties: Option<&Value>) {
        let exception = error
            .get("cause")
            .map(|cause| {
                json!([
                    {"type": exception_type(error), "value": exception_value(error)},
                    {"type": exception_type(cause), "value": exception_value(cause)}
                ])
            })
            .unwrap_or_else(|| {
                json!([{"type": exception_type(error), "value": exception_value(error)}])
            });
        let mut props = properties.cloned().unwrap_or_else(|| json!({}));
        if let Some(map) = props.as_object_mut() {
            map.insert("$exception_list".to_string(), exception);
        }
        self.enqueue(Self::base_event(user_id, "$exception", Some(props)));
    }

    async fn flush(&self) {
        let events = {
            let Ok(mut queue) = self.queue.lock() else {
                return;
            };
            if queue.is_empty() {
                return;
            }
            std::mem::take(&mut *queue)
        };
        let body = json!({
            "api_key": self.api_key,
            "batch": events,
            "sent_at": iso_now(),
        });
        let url = format!("{}/batch/", self.host);
        match self.client.post(url).json(&body).send().await {
            Ok(response) if response.status().is_success() => {}
            _ => {
                if let Ok(mut queue) = self.queue.lock() {
                    let mut restored = events;
                    let room = MAX_QUEUED_EVENTS.saturating_sub(queue.len());
                    if restored.len() > room {
                        restored.drain(0..restored.len() - room);
                    }
                    restored.append(&mut queue);
                    *queue = restored;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_and_aliases_into_queue() {
        let client = PostHogClient::new("key", "https://posthog.example");
        client.capture("u1", "message_sent", Some(&json!({"a": 1})));
        client.alias("u1", "anon-1");
        client.identify("u1", Some(&json!({"email": "a@b.c"})));
        assert_eq!(client.pending(), 3);
        let queue = client.queue.lock().unwrap();
        assert_eq!(queue[0].get("event").and_then(Value::as_str), Some("message_sent"));
        assert_eq!(
            queue[0].pointer("/properties/distinct_id").and_then(Value::as_str),
            Some("u1")
        );
        assert_eq!(queue[1].get("event").and_then(Value::as_str), Some("$create_alias"));
        assert_eq!(queue[2].get("event").and_then(Value::as_str), Some("$identify"));
    }

    #[test]
    fn exception_is_budgeted() {
        let client = PostHogClient::new("key", "https://posthog.example");
        let error = json!({"name": "TypeError", "message": "boom"});
        client.capture_exception(&error, "u1", None);
        client.capture_exception(&error, "u1", None);
        assert_eq!(client.pending(), 1);
    }
}
