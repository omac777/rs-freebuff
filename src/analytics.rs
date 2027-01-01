//! CLI analytics state, tracking, identification and error capture.
//! Ported from `cli/src/utils/analytics.ts`.

use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};

use crate::analytics_sampling::should_track_analytics_event;
use crate::anonymous_id::{
    get_or_create_persistent_anonymous_id, rotate_persistent_anonymous_id,
};
use crate::log_mirror::{should_mirror_analytics_event, should_send_to_posthog};
use crate::log_shipper::{ClientLogBuffer, LogRecord};

pub const DEBUG_ANALYTICS: bool = false;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalyticsErrorStage {
    Init,
    Track,
    Identify,
    Flush,
    CaptureException,
}

impl AnalyticsErrorStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Init => "init",
            Self::Track => "track",
            Self::Identify => "identify",
            Self::Flush => "flush",
            Self::CaptureException => "captureException",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnalyticsErrorContext {
    pub stage: AnalyticsErrorStage,
    pub event: Option<String>,
    pub missing_env: bool,
    pub properties: Option<Value>,
}

pub type AnalyticsErrorLogger =
    Arc<dyn Fn(&str, &AnalyticsErrorContext) + Send + Sync>;

#[async_trait]
pub trait AnalyticsClient: Send + Sync {
    fn capture(&self, distinct_id: &str, event: &str, properties: Option<&Value>);
    fn alias(&self, distinct_id: &str, alias: &str);
    fn identify(&self, distinct_id: &str, properties: Option<&Value>);
    fn capture_exception(&self, error: &Value, user_id: &str, properties: Option<&Value>);
    async fn flush(&self);
}

pub type CreateAnalyticsClient = Arc<
    dyn Fn(&str, &str, bool) -> Result<Arc<dyn AnalyticsClient>, String> + Send + Sync,
>;

#[derive(Clone)]
pub struct AnalyticsEnv {
    pub posthog_api_key: Option<String>,
    pub posthog_host_url: Option<String>,
}

impl AnalyticsEnv {
    pub fn from_process() -> Self {
        Self {
            posthog_api_key: std::env::var("NEXT_PUBLIC_POSTHOG_API_KEY").ok(),
            posthog_host_url: std::env::var("NEXT_PUBLIC_POSTHOG_HOST_URL").ok(),
        }
    }
}

#[derive(Clone)]
pub struct AnalyticsDeps {
    pub env: AnalyticsEnv,
    pub is_prod: bool,
    pub create_client: CreateAnalyticsClient,
    pub generate_anonymous_id: Arc<dyn Fn() -> String + Send + Sync>,
    pub rotate_anonymous_id: Arc<dyn Fn() -> String + Send + Sync>,
    pub enqueue_client_log: Arc<dyn Fn(LogRecord) + Send + Sync>,
}

impl std::fmt::Debug for AnalyticsDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnalyticsDeps")
            .field("is_prod", &self.is_prod)
            .finish_non_exhaustive()
    }
}

fn default_client_factory(
    api_key: &str,
    host: &str,
    _enable_exception_autocapture: bool,
) -> Result<Arc<dyn AnalyticsClient>, String> {
    if api_key.is_empty() || host.is_empty() {
        return Err("PostHog API key or host is empty".to_string());
    }
    Ok(Arc::new(crate::posthog_client::PostHogClient::new(
        api_key, host,
    )))
}

fn default_enqueue(record: LogRecord) {
    let buffer = mirrored_logs();
    if let Ok(mut buffer) = buffer.lock() {
        buffer.enqueue(record);
    }
}

fn mirrored_logs() -> &'static Mutex<ClientLogBuffer> {
    static BUFFER: OnceLock<Mutex<ClientLogBuffer>> = OnceLock::new();
    BUFFER.get_or_init(|| Mutex::new(ClientLogBuffer::new()))
}

/// Drain mirrored analytics log rows for the host log sender.
pub fn take_mirrored_logs() -> Vec<LogRecord> {
    let Ok(mut buffer) = mirrored_logs().lock() else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    while buffer.has_pending() {
        rows.extend(buffer.take_batch());
    }
    rows
}

pub fn default_analytics_deps() -> AnalyticsDeps {
    let is_prod = std::env::var("NEXT_PUBLIC_CB_ENVIRONMENT")
        .map(|value| value == "prod")
        .unwrap_or(false);
    AnalyticsDeps {
        env: AnalyticsEnv::from_process(),
        is_prod,
        create_client: Arc::new(default_client_factory),
        generate_anonymous_id: Arc::new(get_or_create_persistent_anonymous_id),
        rotate_anonymous_id: Arc::new(rotate_persistent_anonymous_id),
        enqueue_client_log: Arc::new(default_enqueue),
    }
}

struct AnalyticsState {
    anonymous_id: Option<String>,
    current_user_id: Option<String>,
    client: Option<Arc<dyn AnalyticsClient>>,
    initialization_state: &'static str,
    injected_deps: Option<AnalyticsDeps>,
    identified: bool,
    error_logger: Option<AnalyticsErrorLogger>,
}

impl Default for AnalyticsState {
    fn default() -> Self {
        Self {
            anonymous_id: None,
            current_user_id: None,
            client: None,
            initialization_state: "not_started",
            injected_deps: None,
            identified: false,
            error_logger: None,
        }
    }
}

impl AnalyticsState {
    fn resolve_deps(&self) -> AnalyticsDeps {
        self.injected_deps
            .clone()
            .unwrap_or_else(default_analytics_deps)
    }

    fn distinct_id(&self) -> Option<String> {
        self.current_user_id
            .clone()
            .or_else(|| self.anonymous_id.clone())
    }

    fn log_error(&self, error: &str, context: AnalyticsErrorContext) {
        if let Some(logger) = &self.error_logger {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                logger(error, &context);
            }));
        }
    }
}

fn state() -> &'static Mutex<AnalyticsState> {
    static STATE: OnceLock<Mutex<AnalyticsState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(AnalyticsState::default()))
}

fn context(stage: AnalyticsErrorStage) -> AnalyticsErrorContext {
    AnalyticsErrorContext {
        stage,
        event: None,
        missing_env: false,
        properties: None,
    }
}

/// Sign-out: rotate the anonymous person and forget the signed-in user.
pub fn reset_analytics_identity() {
    let deps = {
        let Ok(state) = state().lock() else {
            return;
        };
        let deps = state.resolve_deps();
        drop(state);
        deps
    };
    let rotated = (deps.rotate_anonymous_id)();
    if let Ok(mut state) = state().lock() {
        state.current_user_id = None;
        state.identified = false;
        state.anonymous_id = Some(rotated);
    }
}

pub fn reset_analytics_state(deps: Option<AnalyticsDeps>) {
    if let Ok(mut state) = state().lock() {
        *state = AnalyticsState {
            injected_deps: deps,
            ..AnalyticsState::default()
        };
    }
}

pub fn identified() -> bool {
    state().lock().map(|state| state.identified).unwrap_or(false)
}

pub fn set_analytics_error_logger(logger: AnalyticsErrorLogger) {
    if let Ok(mut state) = state().lock() {
        state.error_logger = Some(logger);
    }
}

pub fn init_analytics() -> Result<(), String> {
    let deps = {
        let Ok(mut state) = state().lock() else {
            return Err("analytics state lock failed".to_string());
        };
        state.client = None;
        state.resolve_deps()
    };
    let (Some(api_key), Some(host)) = (
        deps.env.posthog_api_key.as_deref().filter(|v| !v.is_empty()),
        deps.env
            .posthog_host_url
            .as_deref()
            .filter(|v| !v.is_empty()),
    ) else {
        if let Ok(mut state) = state().lock() {
            state.initialization_state = "failed";
            state.log_error(
                "NEXT_PUBLIC_POSTHOG_API_KEY or NEXT_PUBLIC_POSTHOG_HOST_URL is not set",
                AnalyticsErrorContext {
                    missing_env: true,
                    ..context(AnalyticsErrorStage::Init)
                },
            );
        }
        return Err(
            "NEXT_PUBLIC_POSTHOG_API_KEY or NEXT_PUBLIC_POSTHOG_HOST_URL is not set".to_string(),
        );
    };
    let anonymous_id = (deps.generate_anonymous_id)();
    if let Ok(mut state) = state().lock() {
        state.anonymous_id = Some(anonymous_id);
        state.identified = false;
    }
    match (deps.create_client)(api_key, host, deps.is_prod) {
        Ok(client) => {
            if let Ok(mut state) = state().lock() {
                state.client = Some(client);
                state.initialization_state = "ready";
            }
            Ok(())
        }
        Err(error) => {
            if let Ok(mut state) = state().lock() {
                state.initialization_state = "failed";
                state.log_error(&error, context(AnalyticsErrorStage::Init));
            }
            Err(error)
        }
    }
}

pub async fn flush_analytics() {
    let client = state()
        .lock()
        .ok()
        .and_then(|state| state.client.clone());
    let Some(client) = client else {
        return;
    };
    if let Err(error) = run_flush(client).await
        && let Ok(state) = state().lock()
    {
        state.log_error(&error, context(AnalyticsErrorStage::Flush));
    }
}

async fn run_flush(client: Arc<dyn AnalyticsClient>) -> Result<(), String> {
    let mut task = tokio::spawn(async move {
        client.flush().await;
    });
    match tokio::time::timeout(std::time::Duration::from_secs(30), &mut task).await {
        Ok(_) => Ok(()),
        Err(_) => {
            task.abort();
            Ok(())
        }
    }
}

pub fn track_event(event: &str, properties: Option<&Value>) -> bool {
    let (is_prod, client, initialization_state, mut distinct_id, generate_anonymous_id, enqueue) = {
        let Ok(mut state) = state().lock() else {
            return false;
        };
        let deps = state.resolve_deps();
        let mut distinct_id = state.distinct_id();
        if state.client.is_none() {
            if state.initialization_state == "failed" {
                if distinct_id.is_none() {
                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        (deps.generate_anonymous_id)()
                    })) {
                        Ok(value) => {
                            state.anonymous_id = Some(value.clone());
                            distinct_id = Some(value);
                        }
                        Err(_) => return false,
                    }
                }
            } else if deps.is_prod {
                state.log_error(
                    "Analytics client not initialized",
                    AnalyticsErrorContext {
                        event: Some(event.to_string()),
                        properties: properties.cloned(),
                        ..context(AnalyticsErrorStage::Track)
                    },
                );
                return false;
            } else {
                return false;
            }
        }
        (
            deps.is_prod,
            state.client.clone(),
            state.initialization_state,
            distinct_id,
            deps.generate_anonymous_id,
            deps.enqueue_client_log,
        )
    };
    let _ = (initialization_state, &generate_anonymous_id);
    let Some(distinct_id) = distinct_id.take() else {
        return false;
    };
    if !is_prod {
        if DEBUG_ANALYTICS {
            let _ = json!({"event": event, "properties": properties, "distinctId": distinct_id});
        }
        return false;
    }
    if !should_track_analytics_event(event, Some(&distinct_id), properties) {
        return false;
    }
    if let Some(client) = &client
        && should_send_to_posthog(Some(event))
    {
        client.capture(&distinct_id, event, properties);
    }
    if should_mirror_analytics_event(Some(event)) {
        let session_id = state()
            .lock()
            .ok()
            .and_then(|state| state.anonymous_id.clone().or(state.current_user_id.clone()));
        enqueue(LogRecord {
            level: "info".to_string(),
            event: Some(event.to_string()),
            message: event.to_string(),
            client_session_id: session_id,
            data: properties.cloned(),
            ..Default::default()
        });
        return true;
    }
    false
}

pub fn identify_user(user_id: &str, properties: Option<&Value>) {
    let (client, deps, previous_anonymous_id) = {
        let Ok(mut state) = state().lock() else {
            return;
        };
        let deps = state.resolve_deps();
        if state.client.is_none() {
            if state.initialization_state == "failed" {
                state.current_user_id = Some(user_id.to_string());
                state.identified = true;
                return;
            }
            let context = AnalyticsErrorContext {
                properties: properties.cloned(),
                ..context(AnalyticsErrorStage::Identify)
            };
            state.log_error("Analytics client not initialized", context);
            return;
        }
        let previous = state.anonymous_id.clone();
        state.current_user_id = Some(user_id.to_string());
        state.identified = true;
        (state.client.clone(), deps, previous)
    };
    let _ = deps.is_prod;
    if !deps.is_prod {
        return;
    }
    if let Some(client) = client {
        if let Some(previous) = previous_anonymous_id {
            client.alias(user_id, &previous);
        }
        client.identify(user_id, properties);
    }
}

pub fn log_error(error: &Value, user_id: Option<&str>, properties: Option<&Value>) {
    let (client, current_user_id) = match state().lock() {
        Ok(state) => (state.client.clone(), state.current_user_id.clone()),
        Err(_) => return,
    };
    let Some(client) = client else {
        return;
    };
    let target = user_id
        .map(str::to_string)
        .or(current_user_id)
        .unwrap_or_else(|| "unknown".to_string());
    client.capture_exception(error, &target, properties);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RecordingClient {
        captured: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl AnalyticsClient for RecordingClient {
        fn capture(&self, _distinct_id: &str, event: &str, _properties: Option<&Value>) {
            self.captured.lock().unwrap().push(event.to_string());
        }
        fn alias(&self, _distinct_id: &str, _alias: &str) {}
        fn identify(&self, _distinct_id: &str, _properties: Option<&Value>) {}
        fn capture_exception(&self, _error: &Value, _user_id: &str, _properties: Option<&Value>) {}
        async fn flush(&self) {}
    }

    fn test_deps(client: Arc<RecordingClient>) -> AnalyticsDeps {
        AnalyticsDeps {
            env: AnalyticsEnv {
                posthog_api_key: Some("key".into()),
                posthog_host_url: Some("https://host".into()),
            },
            is_prod: true,
            create_client: Arc::new(move |_, _, _| {
                Ok(client.clone() as Arc<dyn AnalyticsClient>)
            }),
            generate_anonymous_id: Arc::new(|| "anon-1".to_string()),
            rotate_anonymous_id: Arc::new(|| "anon-2".to_string()),
            enqueue_client_log: Arc::new(|_| {}),
        }
    }

    #[test]
    fn tracks_event_in_prod() {
        let client = Arc::new(RecordingClient {
            captured: Mutex::new(Vec::new()),
        });
        reset_analytics_state(Some(test_deps(client.clone())));
        init_analytics().expect("init");
        assert!(track_event("message_sent", Some(&json!({"a": 1}))));
        assert_eq!(client.captured.lock().unwrap().as_slice(), ["message_sent"]);
    }

    #[test]
    fn reset_identity_rotates_anonymous_id() {
        let client = Arc::new(RecordingClient {
            captured: Mutex::new(Vec::new()),
        });
        reset_analytics_state(Some(test_deps(client)));
        init_analytics().expect("init");
        identify_user("u1", None);
        assert!(identified());
        reset_analytics_identity();
        assert!(!identified());
        assert_eq!(
            state().lock().unwrap().anonymous_id.as_deref(),
            Some("anon-2")
        );
    }
}
