//! Fetching, applying, and refreshing the Freebuff server model catalog.
//! Ported from `cli/src/utils/freebuff-model-catalog.ts`.
//!
//! Nothing here is persisted: the catalog carries per-account handles.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::model_catalog::{
    FREEBUFF_CATALOG_PROTOCOL_HEADER, FREEBUFF_CATALOG_PROTOCOL_VERSION,
    FREEBUFF_CATALOG_STALE_ERROR, FREEBUFF_MODEL_CATALOG_PATH, FreebuffModelCatalog,
    listable_freebuff_catalog_rows, parse_freebuff_model_catalog,
};
use crate::terminal_safe_text::sanitize_terminal_strings;

/// Sent as `x-freebuff-client` so the server lists the CLI's rows.
pub const FREEBUFF_CATALOG_CLIENT_HEADER: &str = "x-freebuff-client";
pub const FREEBUFF_CATALOG_CLIENT_CLI: &str = "cli";
pub const FREEBUFF_DEFAULT_API_BASE_URL: &str = "https://codebuff.com";
pub const CATALOG_FETCH_TIMEOUT_MS: u64 = 10_000;
/// How long the first session request waits for the first catalog.
pub const FREEBUFF_CATALOG_INITIAL_WAIT_MS: u64 = 4_000;
pub const MIN_REFRESH_DELAY_MS: u64 = 30_000;
pub const MAX_REFRESH_DELAY_MS: u64 = 6 * 60 * 60 * 1000;
pub const RETRY_BASE_DELAY_MS: u64 = 60_000;
pub const RETRY_MAX_DELAY_MS: u64 = 30 * 60 * 1000;
/// A second stale answer this soon after a refetch means the fresh handle is
/// stale too; refetching again would only loop.
pub const STALE_REFRESH_COOLDOWN_MS: u64 = 5_000;

#[derive(Debug, Clone, PartialEq)]
pub enum CatalogFetchResult {
    Ok(Box<FreebuffModelCatalog>),
    Unsupported { status: Option<u16> },
    Error { status: Option<u16>, message: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogFetchKind {
    Ok,
    Unsupported,
    Error,
}

impl CatalogFetchResult {
    pub fn kind(&self) -> CatalogFetchKind {
        match self {
            Self::Ok(_) => CatalogFetchKind::Ok,
            Self::Unsupported { .. } => CatalogFetchKind::Unsupported,
            Self::Error { .. } => CatalogFetchKind::Error,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct FetchCatalogOptions {
    pub base_url: Option<String>,
    pub timeout_ms: Option<u64>,
    /// The device headers for this GET, supplied by the caller's signer.
    pub device_headers: BTreeMap<String, String>,
}

fn api_base_url(options: &FetchCatalogOptions) -> String {
    let base = options
        .base_url
        .clone()
        .or_else(|| {
            std::env::var("NEXT_PUBLIC_CODEBUFF_APP_URL")
                .ok()
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_else(|| FREEBUFF_DEFAULT_API_BASE_URL.to_string());
    base.trim_end_matches('/').to_string()
}

/// Fetch `GET /api/v1/freebuff/models` for this token.
pub async fn fetch_freebuff_model_catalog(
    token: &str,
    options: FetchCatalogOptions,
) -> CatalogFetchResult {
    let url = format!("{}{}", api_base_url(&options), FREEBUFF_MODEL_CATALOG_PATH);
    let timeout_ms = options.timeout_ms.unwrap_or(CATALOG_FETCH_TIMEOUT_MS);
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            return CatalogFetchResult::Error {
                status: None,
                message: Some(error.to_string()),
            };
        }
    };
    let mut request = client
        .get(&url)
        .bearer_auth(token)
        .header(FREEBUFF_CATALOG_PROTOCOL_HEADER, FREEBUFF_CATALOG_PROTOCOL_VERSION)
        .header(FREEBUFF_CATALOG_CLIENT_HEADER, FREEBUFF_CATALOG_CLIENT_CLI);
    for (name, value) in &options.device_headers {
        request = request.header(name, value);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => {
            return CatalogFetchResult::Error {
                status: None,
                message: Some(error.to_string()),
            };
        }
    };
    let status = response.status().as_u16();
    if status == 408 || status == 429 || status >= 500 {
        return CatalogFetchResult::Error {
            status: Some(status),
            message: None,
        };
    }
    if !response.status().is_success() {
        // Drain the body for the device-key error note; the caller only sees
        // that the server answered without a catalog.
        let _: Option<Value> = response.json().await.ok();
        return CatalogFetchResult::Unsupported {
            status: Some(status),
        };
    }
    let body: Value = match response.json().await {
        Ok(body) => body,
        Err(_) => {
            return CatalogFetchResult::Unsupported {
                status: Some(status),
            };
        }
    };
    let catalog = parse_freebuff_model_catalog(&sanitize_terminal_strings(body));
    match catalog {
        Some(catalog)
            if !listable_freebuff_catalog_rows(
                &catalog,
                crate::compact_history::now_millis() as f64,
            )
            .is_empty() =>
        {
            CatalogFetchResult::Ok(Box::new(catalog))
        }
        _ => CatalogFetchResult::Unsupported {
            status: Some(status),
        },
    }
}

/// Whether an error value is the server saying the handle we sent is stale.
/// The code can sit on several fields depending on which layer surfaced it.
pub fn is_freebuff_catalog_stale_error(error: &Value) -> bool {
    let mut seen: HashSet<usize> = HashSet::new();
    fn visit(value: &Value, depth: usize, seen: &mut HashSet<usize>) -> bool {
        match value {
            Value::String(text) => text.contains(FREEBUFF_CATALOG_STALE_ERROR),
            Value::Object(map) => {
                let pointer = map as *const _ as usize;
                if depth > 3 || !seen.insert(pointer) {
                    return false;
                }
                [
                    "error",
                    "errorCode",
                    "code",
                    "message",
                    "responseBody",
                    "body",
                    "data",
                    "cause",
                ]
                .iter()
                .any(|field| map.get(*field).is_some_and(|item| visit(item, depth + 1, seen)))
            }
            Value::Array(items) => {
                let pointer = items as *const _ as usize;
                if depth > 3 || !seen.insert(pointer) {
                    return false;
                }
                items.iter().any(|item| visit(item, depth + 1, seen))
            }
            _ => false,
        }
    }
    visit(error, 0, &mut seen)
}

/// What the server builds a catalog from that a session response reveals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogViewer {
    pub access_tier: Option<String>,
    /// Outer None: not in this response. Some(None): null (no plan).
    pub subscription_tier_id: Option<Option<String>>,
}

#[async_trait]
pub trait CatalogClient: Send + Sync {
    async fn fetch(&self, token: &str) -> CatalogFetchResult;
}

/// HTTP client that calls [`fetch_freebuff_model_catalog`].
pub struct ReqwestCatalogClient {
    pub options: FetchCatalogOptions,
}

#[async_trait]
impl CatalogClient for ReqwestCatalogClient {
    async fn fetch(&self, token: &str) -> CatalogFetchResult {
        fetch_freebuff_model_catalog(token, self.options.clone()).await
    }
}

pub struct CatalogControllerDeps {
    pub client: Arc<dyn CatalogClient>,
    pub apply_catalog: Arc<dyn Fn(Option<FreebuffModelCatalog>) + Send + Sync>,
    pub get_catalog: Arc<dyn Fn() -> Option<FreebuffModelCatalog> + Send + Sync>,
    pub now: Arc<dyn Fn() -> f64 + Send + Sync>,
}

enum Waiter {
    Refresh(oneshot::Sender<CatalogFetchKind>),
    Stale(oneshot::Sender<bool>),
}

enum ActorMsg {
    Command(Command),
    FetchDone(u64, CatalogFetchResult),
}

enum Command {
    Load(oneshot::Sender<()>),
    Refresh(oneshot::Sender<CatalogFetchKind>),
    RefreshAfterStale(oneshot::Sender<bool>),
    NoteViewer(CatalogViewer),
    Dispose,
}

/// The running controller handle. Clones share one actor.
#[derive(Clone)]
pub struct FreebuffCatalogController {
    tx: mpsc::UnboundedSender<ActorMsg>,
}

impl FreebuffCatalogController {
    pub fn spawn(token: String, deps: CatalogControllerDeps) -> Self {
        let (tx, rx) = mpsc::unbounded_channel::<ActorMsg>();
        tokio::spawn(actor_loop(token, deps, rx, tx.clone()));
        Self { tx }
    }

    /// The first fetch. Idempotent: every call resolves on the same result.
    pub async fn load(&self) {
        let (done_tx, done_rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::Command(Command::Load(done_tx)))
            .is_err()
        {
            return;
        }
        let _ = done_rx.await;
    }

    /// Fetch now (joining one already in flight) and apply the answer.
    pub async fn refresh(&self) -> CatalogFetchKind {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::Command(Command::Refresh(tx)))
            .is_err()
        {
            return CatalogFetchKind::Error;
        }
        rx.await.unwrap_or(CatalogFetchKind::Error)
    }

    /// After a `freebuff_catalog_stale`: true when a fresh catalog is held.
    pub async fn refresh_after_stale(&self) -> bool {
        let (tx, rx) = oneshot::channel();
        if self
            .tx
            .send(ActorMsg::Command(Command::RefreshAfterStale(tx)))
            .is_err()
        {
            return false;
        }
        rx.await.unwrap_or(false)
    }

    /// Refetch when the viewer the catalog was built for has changed.
    pub fn note_viewer(&self, viewer: CatalogViewer) {
        let _ = self
            .tx
            .send(ActorMsg::Command(Command::NoteViewer(viewer)));
    }

    pub fn dispose(&self) {
        let _ = self.tx.send(ActorMsg::Command(Command::Dispose));
    }
}

struct ActorState {
    disposed: bool,
    consecutive_errors: u32,
    last_stale_refresh_at: f64,
    viewer: CatalogViewer,
    next_fetch_id: u64,
    in_flight: Option<u64>,
    in_flight_task: Option<JoinHandle<()>>,
    waiters: HashMap<u64, Vec<Waiter>>,
    load_waiters: Vec<oneshot::Sender<()>>,
    initial_started: bool,
    initial_done: bool,
    timer_deadline: Option<Instant>,
}

async fn actor_loop(
    token: String,
    deps: CatalogControllerDeps,
    mut rx: mpsc::UnboundedReceiver<ActorMsg>,
    tx: mpsc::UnboundedSender<ActorMsg>,
) {
    let mut state = ActorState {
        disposed: false,
        consecutive_errors: 0,
        last_stale_refresh_at: f64::NEG_INFINITY,
        viewer: CatalogViewer::default(),
        next_fetch_id: 1,
        in_flight: None,
        in_flight_task: None,
        waiters: HashMap::new(),
        load_waiters: Vec::new(),
        initial_started: false,
        initial_done: false,
        timer_deadline: None,
    };
    loop {
        let deadline = state.timer_deadline;
        let sleep = async {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            message = rx.recv() => {
                let Some(message) = message else { break; };
                match message {
                    ActorMsg::Command(command) => {
                        if handle_command(command, &mut state, &token, &deps, &tx) {
                            break;
                        }
                    }
                    ActorMsg::FetchDone(id, result) => {
                        if state.in_flight != Some(id) {
                            continue;
                        }
                        state.in_flight = None;
                        state.in_flight_task = None;
                        let kind = result.kind();
                        match &result {
                            CatalogFetchResult::Ok(catalog) => {
                                state.consecutive_errors = 0;
                                (deps.apply_catalog)(Some((**catalog).clone()));
                                let delay = catalog.refresh_at - (deps.now)();
                                let delay = delay.clamp(
                                    MIN_REFRESH_DELAY_MS as f64,
                                    MAX_REFRESH_DELAY_MS as f64,
                                ) as u64;
                                state.timer_deadline = Some(
                                    Instant::now() + Duration::from_millis(delay),
                                );
                            }
                            CatalogFetchResult::Unsupported { .. } => {
                                state.consecutive_errors = 0;
                                (deps.apply_catalog)(None);
                                state.timer_deadline = None;
                            }
                            CatalogFetchResult::Error { .. } => {
                                state.consecutive_errors += 1;
                                let exponent = state.consecutive_errors.saturating_sub(1).min(30);
                                let delay = RETRY_BASE_DELAY_MS
                                    .saturating_mul(1u64 << exponent)
                                    .min(RETRY_MAX_DELAY_MS);
                                state.timer_deadline = Some(
                                    Instant::now() + Duration::from_millis(delay),
                                );
                            }
                        }
                        let waiters = state.waiters.remove(&id).unwrap_or_default();
                        let catalog_held = kind == CatalogFetchKind::Ok
                            && (deps.get_catalog)().is_some();
                        for waiter in waiters {
                            match waiter {
                                Waiter::Refresh(sender) => {
                                    let _ = sender.send(kind);
                                }
                                Waiter::Stale(sender) => {
                                    let _ = sender.send(catalog_held);
                                }
                            }
                        }
                        if state.initial_started && !state.initial_done {
                            state.initial_done = true;
                            for sender in state.load_waiters.drain(..) {
                                let _ = sender.send(());
                            }
                        }
                    }
                }
            }
            _ = sleep, if state.timer_deadline.is_some() => {
                state.timer_deadline = None;
                if !state.disposed && state.in_flight.is_none() {
                    start_fetch(&mut state, &token, &deps, &tx, Vec::new());
                }
            }
        }
    }
}

fn start_fetch(
    state: &mut ActorState,
    token: &str,
    deps: &CatalogControllerDeps,
    tx: &mpsc::UnboundedSender<ActorMsg>,
    waiters: Vec<Waiter>,
) -> u64 {
    let id = state.next_fetch_id;
    state.next_fetch_id += 1;
    state.in_flight = Some(id);
    state.timer_deadline = None;
    if !waiters.is_empty() {
        state.waiters.insert(id, waiters);
    }
    let client = deps.client.clone();
    let token = token.to_string();
    let tx = tx.clone();
    let handle = tokio::spawn(async move {
        let result = client.fetch(&token).await;
        let _ = tx.send(ActorMsg::FetchDone(id, result));
    });
    state.in_flight_task = Some(handle);
    id
}

/// Returns true when the actor should stop.
fn handle_command(
    command: Command,
    state: &mut ActorState,
    token: &str,
    deps: &CatalogControllerDeps,
    tx: &mpsc::UnboundedSender<ActorMsg>,
) -> bool {
    match command {
        Command::Load(done) => {
            if state.initial_done || state.disposed {
                let _ = done.send(());
                return false;
            }
            state.initial_started = true;
            state.load_waiters.push(done);
            if state.in_flight.is_none() {
                start_fetch(state, token, deps, tx, Vec::new());
            }
            false
        }
        Command::Refresh(sender) => {
            if state.disposed {
                let _ = sender.send(CatalogFetchKind::Error);
                return false;
            }
            match state.in_flight {
                Some(id) => {
                    state
                        .waiters
                        .entry(id)
                        .or_default()
                        .push(Waiter::Refresh(sender));
                }
                None => {
                    start_fetch(state, token, deps, tx, vec![Waiter::Refresh(sender)]);
                }
            }
            false
        }
        Command::RefreshAfterStale(sender) => {
            if state.disposed {
                let _ = sender.send(false);
                return false;
            }
            let now = (deps.now)();
            if state.in_flight.is_none()
                && now - state.last_stale_refresh_at < STALE_REFRESH_COOLDOWN_MS as f64
            {
                let _ = sender.send(false);
                return false;
            }
            state.last_stale_refresh_at = now;
            match state.in_flight {
                Some(id) => {
                    state
                        .waiters
                        .entry(id)
                        .or_default()
                        .push(Waiter::Stale(sender));
                }
                None => {
                    start_fetch(state, token, deps, tx, vec![Waiter::Stale(sender)]);
                }
            }
            false
        }
        Command::NoteViewer(next) => {
            let mut changed = false;
            if let Some(access_tier) = next.access_tier {
                changed |= state.viewer.access_tier.is_some()
                    && state.viewer.access_tier.as_deref() != Some(access_tier.as_str());
                state.viewer.access_tier = Some(access_tier);
            }
            if let Some(subscription) = next.subscription_tier_id {
                changed |= state.viewer.subscription_tier_id.is_some()
                    && state.viewer.subscription_tier_id != Some(subscription.clone());
                state.viewer.subscription_tier_id = Some(subscription);
            }
            if changed && !state.disposed && state.in_flight.is_none() {
                start_fetch(state, token, deps, tx, Vec::new());
            }
            false
        }
        Command::Dispose => {
            state.disposed = true;
            state.timer_deadline = None;
            if let Some(task) = state.in_flight_task.take() {
                task.abort();
            }
            if let Some(id) = state.in_flight.take() {
                for waiter in state.waiters.remove(&id).unwrap_or_default() {
                    match waiter {
                        Waiter::Refresh(sender) => {
                            let _ = sender.send(CatalogFetchKind::Error);
                        }
                        Waiter::Stale(sender) => {
                            let _ = sender.send(false);
                        }
                    }
                }
            }
            for sender in state.load_waiters.drain(..) {
                let _ = sender.send(());
            }
            true
        }
    }
}

/// Bounded wait for the first catalog fetch, or `None` when there is nothing
/// to wait for.
pub async fn wait_for_initial_catalog(controller: &FreebuffCatalogController) {
    let _ = tokio::time::timeout(
        Duration::from_millis(FREEBUFF_CATALOG_INITIAL_WAIT_MS),
        controller.load(),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn sample_catalog(refresh_at: f64) -> FreebuffModelCatalog {
        parse_freebuff_model_catalog(&json!({
            "protocol": 1,
            "version": "v1",
            "issuedAt": 1000,
            "refreshAt": refresh_at,
            "plansUrl": "https://freebuff.com/plans",
            "recommendedKey": "k1",
            "rows": [{
                "key": "k1",
                "handle": "fbm1.abc",
                "displayName": "Sample",
                "tagline": "A sample",
                "badges": [],
                "multimodal": false,
                "premium": false,
                "dataUse": "service",
                "access": "open",
                "sortOrder": 1
            }]
        }))
        .unwrap()
    }

    #[test]
    fn stale_error_detection_checks_nested_fields() {
        assert!(is_freebuff_catalog_stale_error(&json!("freebuff_catalog_stale")));
        assert!(is_freebuff_catalog_stale_error(&json!({
            "error": {"message": "failed: freebuff_catalog_stale"}
        })));
        assert!(is_freebuff_catalog_stale_error(&json!({
            "responseBody": {"errorCode": "freebuff_catalog_stale"}
        })));
        assert!(!is_freebuff_catalog_stale_error(&json!({"error": "other"})));
        // A string on an object at depth 4 is still visited; deeper objects
        // stop the walk.
        assert!(is_freebuff_catalog_stale_error(&json!({
            "a": {"a": {"a": {"a": {"message": "freebuff_catalog_stale"}}}}
        })));
        assert!(!is_freebuff_catalog_stale_error(&json!({
            "a": {"a": {"a": {"a": {"a": {"message": "freebuff_catalog_stale"}}}}}
        })));
    }

    struct FakeClient {
        calls: AtomicUsize,
        result: Mutex<Option<CatalogFetchResult>>,
    }

    #[async_trait]
    impl CatalogClient for FakeClient {
        async fn fetch(&self, _token: &str) -> CatalogFetchResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(CatalogFetchResult::Unsupported { status: Some(404) })
        }
    }

    fn test_deps(client: Arc<FakeClient>, held: Arc<Mutex<Option<FreebuffModelCatalog>>>) -> CatalogControllerDeps {
        let held_apply = held.clone();
        let held_get = held.clone();
        CatalogControllerDeps {
            client,
            apply_catalog: Arc::new(move |catalog| {
                *held_apply.lock().unwrap() = catalog;
            }),
            get_catalog: Arc::new(move || held_get.lock().unwrap().clone()),
            now: Arc::new(|| 1_000_000.0),
        }
    }

    #[tokio::test]
    async fn refresh_applies_catalog_and_shares_in_flight_fetch() {
        let client = Arc::new(FakeClient {
            calls: AtomicUsize::new(0),
            result: Mutex::new(Some(CatalogFetchResult::Ok(Box::new(sample_catalog(
                9_999_999_999.0,
            ))))),
        });
        let held = Arc::new(Mutex::new(None));
        let controller =
            FreebuffCatalogController::spawn("token".to_string(), test_deps(client.clone(), held.clone()));
        controller.load().await;
        assert!(held.lock().unwrap().is_some());
        assert_eq!(client.calls.load(Ordering::SeqCst), 1);

        let (a, b) = tokio::join!(controller.refresh(), controller.refresh());
        assert_eq!(a, CatalogFetchKind::Ok);
        assert_eq!(b, CatalogFetchKind::Ok);
        // The two refreshes shared one in-flight fetch.
        assert_eq!(client.calls.load(Ordering::SeqCst), 2);
        controller.dispose();
    }

    #[tokio::test]
    async fn unsupported_answer_clears_held_catalog() {
        let client = Arc::new(FakeClient {
            calls: AtomicUsize::new(0),
            result: Mutex::new(Some(CatalogFetchResult::Unsupported { status: Some(404) })),
        });
        let held = Arc::new(Mutex::new(Some(sample_catalog(0.0))));
        let controller =
            FreebuffCatalogController::spawn("token".to_string(), test_deps(client, held.clone()));
        assert_eq!(controller.refresh().await, CatalogFetchKind::Unsupported);
        assert!(held.lock().unwrap().is_none());
        controller.dispose();
    }
}
