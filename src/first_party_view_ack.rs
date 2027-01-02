//! Best-effort acknowledgement transport for first-party ad views.
//! Ported from `common/src/ads/first-party-view-ack.ts`.
//!
//! One acknowledgement sequence is started while its token remains in the
//! bounded module-lifetime registry; each sequence makes up to three HTTP
//! attempts. Concurrent mounts share in-flight work.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::ad_event_hygiene::{
    AD_EVENT_SAMPLE_RATE, FREEBUFF_EVENT_ID_HEADER, FREEBUFF_RENDER_DELAY_HEADER,
};

pub const FIRST_PARTY_VIEW_ACK_OUTCOMES: &[&str] = &[
    "accepted",
    "deduped",
    "client_error",
    "server_error",
    "timeout",
    "network_error",
];

pub const FIRST_PARTY_VIEW_ACK_CLIENT_FAMILIES: &[&str] = &["cli", "desktop", "web", "chat"];
pub const FIRST_PARTY_VIEW_ACK_CLIENT_APPS: &[&str] = &["desktop", "web"];

pub const FIRST_PARTY_VIEW_ACK_TIMEOUT_MS: u64 = 2_000;
pub const FIRST_PARTY_VIEW_ACK_MAX_DURATION_MS: u64 = 10_000;
pub const MAX_COMPLETED_FIRST_PARTY_VIEW_ACK_TOKENS: usize = 1_024;
pub const FIRST_PARTY_VIEW_BEFORE_CLICK_WAIT_MS: u64 = 2_500;
const RETRY_DELAYS_MS: [u64; 2] = [250, 1_000];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FirstPartyViewAckObservation {
    pub surface: String,
    pub placement_id: String,
    pub outcome: String,
    pub attempt: u8,
    pub duration_ms: u64,
    pub client_family: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_event_id: Option<String>,
    pub sample_rate: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_app: Option<String>,
}

pub type FirstPartyAckAttemptCallback =
    Arc<dyn Fn(&FirstPartyViewAckObservation) + Send + Sync>;

#[derive(Clone)]
pub struct FirstPartyViewAckRequest {
    pub token: String,
    pub url: String,
    pub surface: String,
    pub placement_id: String,
    pub client_family: String,
    pub client_app: Option<String>,
    pub method: Option<String>,
    pub body: Option<String>,
    pub headers: Vec<(String, String)>,
    pub client_event_id: Option<String>,
    pub render_delay_ms: Option<f64>,
    pub keepalive: bool,
    pub attempt_timeout_ms: Option<u64>,
    pub on_attempt: Option<FirstPartyAckAttemptCallback>,
}

struct AckRegistry {
    completed: Vec<String>,
    in_flight: HashMap<String, tokio::sync::watch::Sender<bool>>,
}

impl AckRegistry {
    fn new() -> Self {
        Self {
            completed: Vec::new(),
            in_flight: HashMap::new(),
        }
    }

    fn mark_completed(&mut self, token: &str) {
        self.completed.retain(|known| known != token);
        while self.completed.len() >= MAX_COMPLETED_FIRST_PARTY_VIEW_ACK_TOKENS {
            self.completed.remove(0);
        }
        self.completed.push(token.to_string());
    }
}

static REGISTRY: LazyLock<Mutex<AckRegistry>> =
    LazyLock::new(|| Mutex::new(AckRegistry::new()));

/// `X-Freebuff-Ack-Outcome` of a response, if any.
fn ack_outcome_header(headers: &[(String, String)]) -> Option<&str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("X-Freebuff-Ack-Outcome"))
        .map(|(_, value)| value.as_str())
}

/// Whether a 2xx response reports an already-recorded acknowledgement.
pub fn is_deduped_response(
    status: u16,
    headers: &[(String, String)],
    body: Option<&Value>,
) -> bool {
    if status == 208 || ack_outcome_header(headers) == Some("deduped") {
        return true;
    }
    let Some(body) = body.and_then(Value::as_object) else {
        return false;
    };
    body.get("acknowledgement").and_then(Value::as_str) == Some("deduped")
        || body.get("alreadyRecorded").and_then(Value::as_bool) == Some(true)
}

fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: String) {
    headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
    headers.push((name.to_string(), value));
}

/// Capture the headers once for every attempt: event id and render delay.
pub fn prepare_ack_headers(
    headers: &[(String, String)],
    client_event_id: &str,
    render_delay_ms: Option<f64>,
) -> Vec<(String, String)> {
    let mut out = headers.to_vec();
    set_header(&mut out, FREEBUFF_EVENT_ID_HEADER, client_event_id.to_string());
    if let Some(delay) = render_delay_ms
        && delay.is_finite()
    {
        set_header(
            &mut out,
            FREEBUFF_RENDER_DELAY_HEADER,
            delay.round().max(0.0).to_string(),
        );
    }
    out
}

/// One attempt's outcome from the HTTP response and its body.
pub fn response_outcome(
    status: u16,
    headers: &[(String, String)],
    body: Option<&Value>,
) -> &'static str {
    let ok = (200..300).contains(&status);
    if ok {
        if is_deduped_response(status, headers, body) {
            "deduped"
        } else {
            "accepted"
        }
    } else if status >= 500 {
        "server_error"
    } else {
        "client_error"
    }
}

/// The client event id every attempt of this sequence carries.
pub fn ensure_client_event_id(client_event_id: Option<&str>) -> String {
    match client_event_id.filter(|value| !value.is_empty()) {
        Some(id) => id.to_string(),
        None => Uuid::new_v4().to_string(),
    }
}

async fn response_body(response: reqwest::Response) -> Option<Value> {
    let is_json = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("application/json"));
    if !is_json {
        return None;
    }
    response.json::<Value>().await.ok()
}

fn response_headers(response: &reqwest::Response) -> Vec<(String, String)> {
    response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

async fn run_ack_sequence(request: FirstPartyViewAckRequest) {
    let client_event_id = ensure_client_event_id(request.client_event_id.as_deref());
    let headers = prepare_ack_headers(
        &request.headers,
        &client_event_id,
        request.render_delay_ms,
    );
    let timeout_ms = request
        .attempt_timeout_ms
        .unwrap_or(FIRST_PARTY_VIEW_ACK_TIMEOUT_MS);
    let client = reqwest::Client::new();
    let started = Instant::now();
    for index in 0..3u8 {
        let attempt = index + 1;
        let method = reqwest::Method::from_bytes(
            request
                .method
                .as_deref()
                .unwrap_or("POST")
                .to_uppercase()
                .as_bytes(),
        )
        .unwrap_or(reqwest::Method::POST);
        let mut builder = client.request(method, &request.url);
        for (name, value) in &headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        if let Some(body) = &request.body {
            builder = builder.body(body.clone());
        }
        let send = tokio::time::timeout(
            Duration::from_millis(timeout_ms),
            builder.send(),
        )
        .await;
        let outcome: &'static str = match send {
            Err(_) => "timeout",
            Ok(Err(_)) => "network_error",
            Ok(Ok(response)) => {
                let status = response.status().as_u16();
                let header_pairs = response_headers(&response);
                let ok = (200..300).contains(&status);
                let body = if ok { response_body(response).await } else { None };
                response_outcome(status, &header_pairs, body.as_ref())
            }
        };
        if let Some(callback) = &request.on_attempt {
            let observation = FirstPartyViewAckObservation {
                surface: request.surface.clone(),
                placement_id: request.placement_id.clone(),
                outcome: outcome.to_string(),
                attempt,
                duration_ms: (started.elapsed().as_millis() as u64)
                    .min(FIRST_PARTY_VIEW_ACK_MAX_DURATION_MS),
                client_family: request.client_family.clone(),
                client_event_id: Some(client_event_id.clone()),
                sample_rate: AD_EVENT_SAMPLE_RATE,
                client_app: request.client_app.clone(),
            };
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                callback(&observation);
            }));
        }
        let retryable =
            outcome == "server_error" || outcome == "timeout" || outcome == "network_error";
        if !retryable || attempt == 3 {
            return;
        }
        let delay = if attempt == 1 {
            RETRY_DELAYS_MS[0]
        } else {
            RETRY_DELAYS_MS[1]
        };
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}

/// Start or join one acknowledgement sequence for the request's token.
pub async fn acknowledge_first_party_view(request: FirstPartyViewAckRequest) {
    if request.token.is_empty() {
        return;
    }
    let existing_receiver = {
        let mut registry = REGISTRY.lock().await;
        if registry.completed.iter().any(|token| token == &request.token) {
            return;
        }
        if let Some(sender) = registry.in_flight.get(&request.token) {
            Some(sender.subscribe())
        } else {
            let (sender, _receiver) = tokio::sync::watch::channel(false);
            registry
                .in_flight
                .insert(request.token.clone(), sender);
            None
        }
    };
    if let Some(mut receiver) = existing_receiver {
        while !*receiver.borrow() {
            if receiver.changed().await.is_err() {
                break;
            }
        }
        return;
    }
    run_ack_sequence(request.clone()).await;
    let mut registry = REGISTRY.lock().await;
    registry.mark_completed(&request.token);
    if let Some(sender) = registry.in_flight.remove(&request.token) {
        let _ = sender.send(true);
    }
}

/// Resolve once this token's in-flight view ack has settled, or after
/// `max_wait_ms`, whichever comes first; at once when none is in flight.
pub async fn first_party_view_ack_settled(token: &str, max_wait_ms: u64) {
    if token.is_empty() || max_wait_ms == 0 {
        return;
    }
    let receiver = {
        let registry = REGISTRY.lock().await;
        registry.in_flight.get(token).map(|sender| sender.subscribe())
    };
    let Some(mut receiver) = receiver else {
        return;
    };
    if *receiver.borrow() {
        return;
    }
    let _ = tokio::time::timeout(Duration::from_millis(max_wait_ms), async {
        while !*receiver.borrow() {
            if receiver.changed().await.is_err() {
                break;
            }
        }
    })
    .await;
}

/// Focused unit-test seam for the module-lifetime registry.
pub async fn reset_first_party_view_ack_registry_for_tests() {
    let mut registry = REGISTRY.lock().await;
    registry.completed.clear();
    registry.in_flight.clear();
}

/// Focused unit-test seam for asserting the completed-token bound.
pub async fn get_completed_first_party_view_ack_token_count_for_tests() -> usize {
    REGISTRY.lock().await.completed.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn headers_are_captured_once_and_render_delay_clamped() {
        let headers = prepare_ack_headers(
            &[("X-Other".to_string(), "1".to_string())],
            "event-1",
            Some(12.6),
        );
        assert!(headers
            .iter()
            .any(|(name, value)| name == FREEBUFF_EVENT_ID_HEADER && value == "event-1"));
        assert!(headers
            .iter()
            .any(|(name, value)| name == FREEBUFF_RENDER_DELAY_HEADER && value == "13"));
        let no_delay = prepare_ack_headers(&[], "event-2", Some(f64::NAN));
        assert!(!no_delay
            .iter()
            .any(|(name, _)| name == FREEBUFF_RENDER_DELAY_HEADER));
        assert_eq!(ensure_client_event_id(Some("id")), "id");
        assert!(!ensure_client_event_id(None).is_empty());
    }

    #[test]
    fn outcomes_and_dedupe_detection() {
        assert!(is_deduped_response(208, &[], None));
        assert!(is_deduped_response(
            200,
            &[("x-freebuff-ack-outcome".to_string(), "deduped".to_string())],
            None
        ));
        assert!(is_deduped_response(200, &[], Some(&json!({"alreadyRecorded": true}))));
        assert!(is_deduped_response(200, &[], Some(&json!({"acknowledgement": "deduped"}))));
        assert!(!is_deduped_response(200, &[], Some(&json!({"acknowledgement": "accepted"}))));
        assert_eq!(response_outcome(200, &[], None), "accepted");
        assert_eq!(response_outcome(208, &[], None), "deduped");
        assert_eq!(response_outcome(503, &[], None), "server_error");
        assert_eq!(response_outcome(404, &[], None), "client_error");
    }

    #[test]
    fn registry_bounds_completed_tokens() {
        let mut registry = AckRegistry::new();
        for index in 0..MAX_COMPLETED_FIRST_PARTY_VIEW_ACK_TOKENS + 5 {
            registry.mark_completed(&index.to_string());
        }
        assert_eq!(
            registry.completed.len(),
            MAX_COMPLETED_FIRST_PARTY_VIEW_ACK_TOKENS
        );
        assert!(!registry.completed.iter().any(|token| token == "0"));
        registry.mark_completed("3");
        let last = registry.completed.last().expect("non-empty");
        assert_eq!(last, "3");
        assert_eq!(
            registry
                .completed
                .iter()
                .filter(|token| *token == "3")
                .count(),
            1
        );
    }
}
