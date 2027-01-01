//! Fixed-window in-memory rate limiter.
//! Ported from `common/src/util/rate-limit.ts`.

use std::collections::HashMap;

struct Entry {
    count: u64,
    reset_at: f64,
}

pub struct FixedWindowRateLimiter {
    window_ms: f64,
    max: u64,
    max_keys: usize,
    hits: HashMap<String, Entry>,
    last_prune_at: f64,
}

impl FixedWindowRateLimiter {
    pub fn new(window_ms: f64, max: u64, max_keys: Option<usize>) -> Self {
        Self {
            window_ms,
            max,
            max_keys: max_keys.unwrap_or(10_000),
            hits: HashMap::new(),
            last_prune_at: 0.0,
        }
    }

    /// Returns true when `key` has exceeded the window's request budget.
    pub fn limited(&mut self, key: &str, now: f64) -> bool {
        let expired = match self.hits.get(key) {
            Some(entry) => now >= entry.reset_at,
            None => true,
        };
        if expired {
            self.hits.insert(
                key.to_string(),
                Entry {
                    count: 1,
                    reset_at: now + self.window_ms,
                },
            );
            if self.hits.len() > self.max_keys && now - self.last_prune_at >= self.window_ms {
                self.last_prune_at = now;
                let cutoff = now;
                self.hits.retain(|_, entry| cutoff < entry.reset_at);
            }
            return false;
        }
        if let Some(entry) = self.hits.get_mut(key) {
            entry.count += 1;
            return entry.count > self.max;
        }
        false
    }

    /// Takes one request off `key`'s count in its current window.
    pub fn refund(&mut self, key: &str, now: f64) {
        if let Some(entry) = self.hits.get_mut(key)
            && now < entry.reset_at
            && entry.count > 0
        {
            entry.count -= 1;
        }
    }
}
