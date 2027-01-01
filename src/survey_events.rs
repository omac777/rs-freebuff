//! Sponsored survey event batching, tracking and HTTP transport.
//! Ported from `common/src/constants/freebuff-survey-events-client.ts` and
//! `cli/src/utils/survey-events.ts`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Client;
use serde_json::{Value, json};

use crate::ad_client_identity::get_cli_ad_request_user_agent;
use crate::login::DEFAULT_FREEBUFF_WEB_URL;

pub const SURVEY_EVENTS_PATH: &str = "/api/survey-events";
pub const SURVEY_EVENT_FLUSH_INTERVAL_MS: u64 = 5_000;
pub const SURVEY_EVENT_FLUSH_AT: usize = 10;
pub const SURVEY_EVENT_BUFFER_MAX: usize = 200;
pub const SURVEY_EVENT_BATCH_MAX: usize = 20;
pub const SURVEY_EVENT_DWELL_MS_MAX: i64 = 3_600_000;
const REQUEST_TIMEOUT_SECS: u64 = 5;

pub fn clamp_dwell(ms: i64) -> i64 {
    ms.clamp(0, SURVEY_EVENT_DWELL_MS_MAX)
}

fn timestamp_iso(ms: i64) -> String {
    let Ok(datetime) = time::OffsetDateTime::from_unix_timestamp(ms / 1000) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        datetime.year(),
        u8::from(datetime.month()),
        datetime.day(),
        datetime.hour(),
        datetime.minute(),
        datetime.second(),
        ms.rem_euclid(1000)
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct SurveyEvent {
    pub survey_kind: String,
    pub survey_ref: String,
    pub event_type: String,
    pub surface: String,
    pub client_ts: String,
    pub question_id: Option<String>,
    pub question_index: Option<usize>,
    pub dwell_ms: Option<i64>,
}

impl SurveyEvent {
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("surveyKind".into(), json!(self.survey_kind));
        map.insert("surveyRef".into(), json!(self.survey_ref));
        map.insert("eventType".into(), json!(self.event_type));
        map.insert("surface".into(), json!(self.surface));
        map.insert("clientTs".into(), json!(self.client_ts));
        if let Some(question_id) = &self.question_id {
            map.insert("questionId".into(), json!(question_id));
        }
        if let Some(index) = self.question_index {
            map.insert("questionIndex".into(), json!(index));
        }
        if let Some(dwell) = self.dwell_ms {
            map.insert("dwellMs".into(), json!(dwell));
        }
        Value::Object(map)
    }
}

pub type SurveyEventSender =
    Arc<dyn Fn(Vec<SurveyEvent>, bool) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>;

pub struct SurveyEventSink {
    buffer: Mutex<Vec<SurveyEvent>>,
    send: SurveyEventSender,
    flush_at: usize,
    buffer_max: usize,
}

impl SurveyEventSink {
    pub fn new(send: SurveyEventSender, flush_at: Option<usize>, buffer_max: Option<usize>) -> Self {
        Self {
            buffer: Mutex::new(Vec::new()),
            send,
            flush_at: flush_at.unwrap_or(SURVEY_EVENT_FLUSH_AT).min(SURVEY_EVENT_BATCH_MAX),
            buffer_max: buffer_max.unwrap_or(SURVEY_EVENT_BUFFER_MAX),
        }
    }

    pub fn push(&self, event: SurveyEvent) {
        let mut buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        buffer.push(event);
        if buffer.len() > self.buffer_max {
            let drop_count = buffer.len() - self.buffer_max;
            buffer.drain(0..drop_count);
        }
    }

    pub fn pending(&self) -> usize {
        self.buffer.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn should_flush(&self) -> bool {
        self.pending() >= self.flush_at
    }

    pub async fn flush(&self, unloading: bool) {
        let events = {
            let mut buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *buffer)
        };
        if events.is_empty() {
            return;
        }
        let mut sends = Vec::new();
        for batch in events.chunks(SURVEY_EVENT_BATCH_MAX) {
            sends.push((self.send)(batch.to_vec(), unloading));
        }
        for send in sends {
            send.await;
        }
    }
}

pub struct SurveyCardTracker {
    sink: Arc<SurveyEventSink>,
    survey_kind: String,
    survey_ref: String,
    surface: String,
    rendered: bool,
    finished: bool,
    current: Option<(usize, String, i64, bool)>,
}

impl SurveyCardTracker {
    pub fn new(
        sink: Arc<SurveyEventSink>,
        survey_kind: &str,
        survey_ref: &str,
        surface: &str,
    ) -> Self {
        Self {
            sink,
            survey_kind: survey_kind.to_string(),
            survey_ref: survey_ref.to_string(),
            surface: surface.to_string(),
            rendered: false,
            finished: false,
            current: None,
        }
    }

    fn question_fields(&self) -> (Option<String>, Option<usize>) {
        match &self.current {
            Some((index, question_id, _, _)) => (Some(question_id.clone()), Some(*index)),
            None => (None, None),
        }
    }

    fn dwell_since_view(&self, now: i64) -> Option<i64> {
        self.current
            .as_ref()
            .map(|(_, _, viewed_at, _)| clamp_dwell(now - viewed_at))
    }

    fn emit(
        &self,
        event_type: &str,
        now: i64,
        dwell_ms: Option<i64>,
    ) {
        let (question_id, question_index) = self.question_fields();
        self.sink.push(SurveyEvent {
            survey_kind: self.survey_kind.clone(),
            survey_ref: self.survey_ref.clone(),
            event_type: event_type.to_string(),
            surface: self.surface.clone(),
            client_ts: timestamp_iso(now),
            question_id,
            question_index,
            dwell_ms,
        });
    }

    pub fn rendered(&mut self, now: i64) {
        if self.rendered || self.finished {
            return;
        }
        self.rendered = true;
        self.emit("card_rendered", now, None);
    }

    pub fn viewed(&mut self, index: usize, question_id: &str, now: i64) {
        if self.finished {
            return;
        }
        if let Some((current_index, current_id, _, _)) = &self.current
            && *current_index == index
            && current_id == question_id
        {
            return;
        }
        self.current = Some((index, question_id.to_string(), now, false));
        self.emit("question_viewed", now, None);
    }

    pub fn answered(&mut self, dwell_ms: Option<i64>, now: i64) {
        if self.finished || self.current.is_none() {
            return;
        }
        let dwell = dwell_ms.map(clamp_dwell).or_else(|| self.dwell_since_view(now));
        self.emit("answered", now, dwell);
        if let Some(current) = &mut self.current {
            current.3 = true;
        }
    }

    pub fn dismissed(&mut self, now: i64) {
        if self.finished {
            return;
        }
        let dwell = self.dwell_since_view(now);
        self.emit("dismissed", now, dwell);
        self.finished = true;
    }

    pub fn completed(&mut self) {
        self.finished = true;
    }

    pub fn ended(&mut self, now: i64) {
        if self.finished {
            return;
        }
        self.finished = true;
        let unanswered = self.current.as_ref().is_some_and(|(_, _, _, answered)| !answered);
        if unanswered {
            let dwell = self.dwell_since_view(now);
            self.emit("abandoned", now, dwell);
        }
    }
}

pub struct CliSurveyEventSender {
    base_url: String,
    token: Option<String>,
    client: Client,
}

impl CliSurveyEventSender {
    pub fn new(base_url: Option<&str>, token: Option<String>) -> Self {
        let base = base_url
            .unwrap_or(DEFAULT_FREEBUFF_WEB_URL)
            .trim_end_matches('/')
            .to_string();
        let client = Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            base_url: base,
            token,
            client,
        }
    }

    pub fn sender(self) -> SurveyEventSender {
        let this = Arc::new(self);
        Arc::new(move |batch: Vec<SurveyEvent>, _unloading: bool| {
            let this = Arc::clone(&this);
            Box::pin(async move {
                let Some(token) = this.token.as_deref().filter(|t| !t.is_empty()) else {
                    return;
                };
                let payload = json!({
                    "events": batch.iter().map(SurveyEvent::to_json).collect::<Vec<_>>()
                });
                let _ = this
                    .client
                    .post(format!("{}{}", this.base_url, SURVEY_EVENTS_PATH))
                    .header("authorization", format!("Bearer {token}"))
                    .header("user-agent", get_cli_ad_request_user_agent())
                    .header("content-type", "application/json")
                    .json(&payload)
                    .send()
                    .await;
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwell_is_clamped() {
        assert_eq!(clamp_dwell(-5), 0);
        assert_eq!(clamp_dwell(SURVEY_EVENT_DWELL_MS_MAX + 10), SURVEY_EVENT_DWELL_MS_MAX);
    }
}
