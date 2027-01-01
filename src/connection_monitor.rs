//! Adaptive connection health monitor state.
//!
//! Port of the scheduling and state logic in
//! `cli/src/utils/connection-monitor.ts`. The timer loop is host-driven here.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::freebuff_poll_backoff::{
    failed_poll_delay_ms, jitter_poll_interval_ms,
};

pub const INITIAL_INTERVAL_MS: i64 = 10_000;
pub const BUSY_RECHECK_INTERVAL_MS: i64 = 5_000;
pub const INTERVALS: [(i64, i64); 5] = [
    (3, 30_000),
    (6, 60_000),
    (10, 120_000),
    (15, 300_000),
    (20, 600_000),
];

/// Next health-check interval for a run of consecutive successes.
pub fn get_next_interval(consecutive_successes: i64) -> i64 {
    for (success_count, interval) in INTERVALS.iter().rev() {
        if consecutive_successes >= *success_count {
            return *interval;
        }
    }
    INITIAL_INTERVAL_MS
}

type ConnectionListener = std::sync::Arc<dyn Fn(bool) + Send + Sync>;

fn next_listener_id() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionSnapshot {
    pub connected: bool,
    pub busy: bool,
    pub stopped: bool,
    pub consecutive_successes: i64,
    pub consecutive_failures: i64,
    pub last_check_at: i64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Connection monitor state with subscribers. The host calls `mark_success`
/// or `mark_failure` after each probe and schedules the returned delay.
pub struct ConnectionMonitor {
    inner: std::sync::Mutex<ConnectionSnapshot>,
    listeners: std::sync::Mutex<BTreeMap<usize, ConnectionListener>>,
}

impl Default for ConnectionMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl ConnectionMonitor {
    pub fn new() -> Self {
        Self {
            inner: std::sync::Mutex::new(ConnectionSnapshot {
                connected: true,
                ..Default::default()
            }),
            listeners: std::sync::Mutex::new(BTreeMap::new()),
        }
    }

    pub fn snapshot(&self) -> ConnectionSnapshot {
        self.inner
            .lock()
            .map(|inner| inner.clone())
            .unwrap_or_default()
    }

    pub fn get_connected(&self) -> bool {
        self.snapshot().connected
    }

    fn emit(&self, connected: bool) {
        let callbacks: Vec<ConnectionListener> = self
            .listeners
            .lock()
            .map(|listeners| listeners.values().cloned().collect())
            .unwrap_or_default();
        for listener in callbacks {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                listener(connected);
            }));
        }
    }

    /// Subscribe to changes; returns the listener id and the current snapshot.
    pub fn subscribe(
        &self,
        listener: impl Fn(bool) + Send + Sync + 'static,
    ) -> (usize, bool) {
        let id = next_listener_id();
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.insert(id, std::sync::Arc::new(listener));
        }
        let connected = self.get_connected();
        self.emit(connected);
        (id, connected)
    }

    pub fn unsubscribe(&self, listener_id: usize) {
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.remove(&listener_id);
        }
    }

    pub fn listener_count(&self) -> usize {
        self.listeners
            .lock()
            .map(|listeners| listeners.len())
            .unwrap_or(0)
    }

    pub fn set_busy(&self, busy: bool) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.busy = busy;
        }
    }

    pub fn stop(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.stopped = true;
        }
        if let Ok(mut listeners) = self.listeners.lock() {
            listeners.clear();
        }
    }

    /// True when the host should recheck soon instead of probing.
    pub fn should_skip_probe(&self) -> bool {
        let inner = self.snapshot();
        inner.busy && inner.connected
    }

    /// Record a successful probe; returns the next jittered delay in ms.
    pub fn mark_success(&self, random: f64) -> Option<i64> {
        let mut inner = self.inner.lock().ok()?;
        if inner.stopped {
            return None;
        }
        inner.last_check_at = now_ms();
        inner.consecutive_failures = 0;
        inner.consecutive_successes += 1;
        let count = inner.consecutive_successes;
        let connected_changed = !inner.connected;
        inner.connected = true;
        drop(inner);
        if connected_changed {
            self.emit(true);
        }
        Some(jitter_poll_interval_ms(get_next_interval(count), 0.2, random))
    }

    /// Record a failed probe; returns the backoff delay in ms.
    pub fn mark_failure(&self, random: f64) -> Option<i64> {
        let mut inner = self.inner.lock().ok()?;
        if inner.stopped {
            return None;
        }
        inner.last_check_at = now_ms();
        inner.consecutive_successes = 0;
        inner.consecutive_failures += 1;
        let failures = inner.consecutive_failures;
        let connected_changed = inner.connected;
        inner.connected = false;
        drop(inner);
        if connected_changed {
            self.emit(false);
        }
        Some(failed_poll_delay_ms(failures, None, || random))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_intervals_and_notifies() {
        assert_eq!(get_next_interval(0), INITIAL_INTERVAL_MS);
        assert_eq!(get_next_interval(3), 30_000);
        assert_eq!(get_next_interval(10), 120_000);
        assert_eq!(get_next_interval(20), 600_000);
        let monitor = ConnectionMonitor::new();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let (id, connected) = monitor.subscribe(move |value| {
            sink.lock().unwrap().push(value);
        });
        assert!(connected);
        monitor.mark_failure(0.0).unwrap();
        assert!(!monitor.get_connected());
        monitor.unsubscribe(id);
        assert_eq!(monitor.listener_count(), 0);
        assert_eq!(*seen.lock().unwrap(), vec![true, true, false]);
    }
}
