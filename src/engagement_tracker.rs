//! Cross-surface engaged-time tracker.
//! Ported from `common/src/util/engagement-tracker.ts`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub const ENGAGEMENT_INTERVAL_MS: u64 = 60_000;
pub const ENGAGEMENT_IDLE_THRESHOLD_MS: u64 = 5 * 60_000;

pub trait EngagementScheduler: Send + Sync {
    fn set_interval(&self, callback: Box<dyn Fn() + Send + Sync>, ms: u64) -> u64;
    fn clear_interval(&self, handle: u64);
}

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;
type Emit = Arc<dyn Fn() + Send + Sync>;

pub struct EngagementTracker {
    emit: Emit,
    interval_ms: u64,
    idle_threshold_ms: u64,
    now: Clock,
    scheduler: Option<Arc<dyn EngagementScheduler>>,
    last_activity_ms: u64,
    visible: bool,
    handle: Option<u64>,
}

impl EngagementTracker {
    pub fn new(
        emit: Emit,
        now: Clock,
        scheduler: Option<Arc<dyn EngagementScheduler>>,
        interval_ms: Option<u64>,
        idle_threshold_ms: Option<u64>,
    ) -> Self {
        let now_ms = now();
        Self {
            emit,
            interval_ms: interval_ms.unwrap_or(ENGAGEMENT_INTERVAL_MS),
            idle_threshold_ms: idle_threshold_ms.unwrap_or(ENGAGEMENT_IDLE_THRESHOLD_MS),
            now,
            scheduler,
            last_activity_ms: now_ms,
            visible: true,
            handle: None,
        }
    }

    pub fn record_activity(&mut self) {
        self.last_activity_ms = (self.now)();
    }

    pub fn set_visible(&mut self, visible: bool) {
        if visible && !self.visible {
            self.last_activity_ms = (self.now)();
        }
        self.visible = visible;
    }

    /// Start the heartbeat through the tracker's scheduler. Uses a weak
    /// self-reference from `start_with_scheduler` when the tracker is shared.
    pub fn set_scheduler(&mut self, scheduler: Arc<dyn EngagementScheduler>) {
        self.scheduler = Some(scheduler);
    }

    pub fn stop(&mut self) {
        if let Some(handle) = self.handle.take()
            && let Some(scheduler) = &self.scheduler
        {
            scheduler.clear_interval(handle);
        }
    }

    pub fn tick(&self) -> bool {
        if !self.visible {
            return false;
        }
        if (self.now)() - self.last_activity_ms >= self.idle_threshold_ms {
            return false;
        }
        (self.emit)();
        true
    }

    /// Start with a shared tracker reference and a scheduler callback that can
    /// invoke `tick`. Returns the interval handle when started.
    pub fn start_with_scheduler(
        tracker: &Arc<std::sync::Mutex<EngagementTracker>>,
        scheduler: &dyn EngagementScheduler,
    ) -> Option<u64> {
        let already_started = tracker.lock().ok().and_then(|t| t.handle).is_some();
        if already_started {
            return None;
        }
        if let Ok(mut guard) = tracker.lock() {
            guard.last_activity_ms = (guard.now)();
        }
        let interval_ms = tracker
            .lock()
            .map(|guard| guard.interval_ms)
            .unwrap_or(ENGAGEMENT_INTERVAL_MS);
        let weak = Arc::downgrade(tracker);
        let handle = scheduler.set_interval(
            Box::new(move || {
                if let Some(tracker) = weak.upgrade()
                    && let Ok(guard) = tracker.lock()
                {
                    guard.tick();
                }
            }),
            interval_ms,
        );
        if let Ok(mut guard) = tracker.lock() {
            guard.handle = Some(handle);
        }
        Some(handle)
    }
}

/// Stable per-session engagement id.
pub fn create_engagement_session_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Convenience marker to keep the atomic import available for future scheduler hooks.
pub fn engagement_started_flag() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

pub fn _mark_started(flag: &AtomicBool) {
    flag.store(true, Ordering::Relaxed);
}
