//! Idempotent exit cleanup orchestration.
//! Ported from `cli/src/utils/exit-cleanly.ts`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;

pub const EXIT_CLEANUP_TIMEOUT_MS: u64 = 1_000;

#[async_trait]
pub trait ExitCliDependencies: Send + Sync {
    fn cleanup_local(&self);
    fn stop_engagement_tracking(&self);
    async fn flush_analytics(&self);
    async fn drain_client_logs(&self);
    async fn flush_ad_engagement(&self);
    async fn flush_survey_events(&self);
    async fn end_freebuff_session(&self);
    /// Bring a sponsored run to a terminal state. Returns a notice to print.
    async fn settle_sponsored_run(&self) -> Option<String>;
    fn write_notice(&self, text: &str);
    fn exit(&self, code: i32);
}

static LOCAL_EXIT_CLEANUP: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

/// Register the synchronous renderer/terminal finalizer.
pub fn register_exit_cleanup(cleanup: Arc<dyn Fn() + Send + Sync>) {
    if let Ok(mut slot) = LOCAL_EXIT_CLEANUP.lock() {
        *slot = Some(cleanup);
    }
}

pub fn run_local_exit_cleanup() {
    let cleanup = LOCAL_EXIT_CLEANUP
        .lock()
        .ok()
        .and_then(|slot| slot.clone());
    if let Some(cleanup) = cleanup {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cleanup()));
    }
}

/// Run one exit cleanup sequence and call `deps.exit` once at the end.
pub async fn exit_cli_cleanly(deps: &dyn ExitCliDependencies, exit_code: i32) {
    // Start sponsored settlement and ad engagement before local teardown.
    let sponsored = deps.settle_sponsored_run();
    let ad_engagement = deps.flush_ad_engagement();

    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| deps.cleanup_local()));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        deps.stop_engagement_tracking()
    }));

    let mut tasks: Vec<Pin<Box<dyn Future<Output = ()> + '_>>> = Vec::new();
    tasks.push(Box::pin(async {
        deps.flush_analytics().await;
    }));
    tasks.push(Box::pin(async {
        deps.drain_client_logs().await;
    }));
    tasks.push(Box::pin(async {
        let _ = ad_engagement.await;
    }));
    tasks.push(Box::pin(async {
        deps.flush_survey_events().await;
    }));
    tasks.push(Box::pin(async {
        if let Some(notice) = sponsored.await {
            deps.write_notice(&notice);
        }
    }));
    tasks.push(Box::pin(async {
        deps.end_freebuff_session().await;
    }));

    let joined = join_all(tasks);
    let _ = tokio::time::timeout(Duration::from_millis(EXIT_CLEANUP_TIMEOUT_MS), joined).await;
    deps.exit(exit_code);
}
