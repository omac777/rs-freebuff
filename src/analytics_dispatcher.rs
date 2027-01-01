//! Runtime-agnostic analytics log dispatcher.
//! Ported from `common/src/util/analytics-dispatcher.ts`.

use serde_json::Value;

use crate::analytics_log::{
    TrackableAnalyticsPayload, get_analytics_event_id, to_trackable_analytics_payload,
};

pub struct AnalyticsDispatchInput {
    pub data: Value,
    pub level: String,
    pub msg: String,
    pub fallback_user_id: Option<String>,
}

pub struct AnalyticsDispatcher {
    is_dev_env: bool,
    buffer_when_no_user: bool,
    buffered: Vec<AnalyticsDispatchInput>,
}

impl AnalyticsDispatcher {
    pub fn new(env_name: &str, buffer_when_no_user: bool) -> Self {
        Self {
            is_dev_env: env_name == "dev",
            buffer_when_no_user,
            buffered: Vec::new(),
        }
    }

    fn flush_buffer_with_user(&mut self, user_id: &str) -> Vec<TrackableAnalyticsPayload> {
        if self.buffered.is_empty() {
            return Vec::new();
        }
        let mut to_send = Vec::new();
        for item in self.buffered.drain(..) {
            if let Some(payload) = to_trackable_analytics_payload(
                Some(&item.data),
                &item.level,
                &item.msg,
                Some(user_id),
            ) {
                to_send.push(payload);
            }
        }
        to_send
    }

    pub fn process(&mut self, input: AnalyticsDispatchInput) -> Vec<TrackableAnalyticsPayload> {
        if self.is_dev_env {
            return Vec::new();
        }
        if let Some(payload) = to_trackable_analytics_payload(
            Some(&input.data),
            &input.level,
            &input.msg,
            input.fallback_user_id.as_deref(),
        ) {
            let user_id = payload.user_id.clone();
            let mut to_send = self.flush_buffer_with_user(&user_id);
            to_send.push(payload);
            return to_send;
        }
        if self.buffer_when_no_user && get_analytics_event_id(Some(&input.data)).is_some() {
            self.buffered.push(input);
        }
        Vec::new()
    }

    pub fn buffered_len(&self) -> usize {
        self.buffered.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dev_env_is_noop() {
        let mut dispatcher = AnalyticsDispatcher::new("dev", true);
        let input = AnalyticsDispatchInput {
            data: json!({"eventId": "message_sent", "userId": "u1"}),
            level: "info".into(),
            msg: "sent".into(),
            fallback_user_id: None,
        };
        assert!(dispatcher.process(input).is_empty());
    }

    #[test]
    fn buffers_until_user() {
        let mut dispatcher = AnalyticsDispatcher::new("prod", true);
        let no_user = AnalyticsDispatchInput {
            data: json!({"eventId": "message_sent"}),
            level: "info".into(),
            msg: "sent".into(),
            fallback_user_id: None,
        };
        assert!(dispatcher.process(no_user).is_empty());
        assert_eq!(dispatcher.buffered_len(), 1);
        let with_user = AnalyticsDispatchInput {
            data: json!({"eventId": "message_sent", "userId": "u1"}),
            level: "info".into(),
            msg: "sent".into(),
            fallback_user_id: None,
        };
        let sent = dispatcher.process(with_user);
        assert_eq!(sent.len(), 2);
        assert_eq!(dispatcher.buffered_len(), 0);
    }
}
