//! Poll timing and retry backoff.
//!
//! Port of `cli/src/utils/polling-backoff.ts` and `nextDelayMs` from
//! `cli/src/hooks/use-freebuff-session.ts`.

use serde_json::Value;

pub const FAILURE_BACKOFF_BASE_MS: i64 = 20_000;
pub const FAILURE_BACKOFF_MAX_MS: i64 = 300_000;
pub const POLL_INTERVAL_ACTIVE_MS: i64 = 30_000;
pub const RUNNING_TURN_RENEWAL_LEAD_MS: i64 = 60_000;
pub const RENEWAL_TIMER_MS: i64 = 30_000;

fn unit_interval(random: f64) -> f64 {
    random.clamp(0.0, 1.0)
}

fn js_round(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

/// Exponential retry delay with equal jitter, plus optional Retry-After.
pub fn failed_poll_delay_ms(
    consecutive_failures: i64,
    retry_after_ms: Option<f64>,
    mut random: impl FnMut() -> f64,
) -> i64 {
    let exponent = (consecutive_failures - 1).max(0);
    let cap = FAILURE_BACKOFF_MAX_MS.min(
        (FAILURE_BACKOFF_BASE_MS as f64 * 2f64.powi(exponent.min(30) as i32))
            .round()
            .min(FAILURE_BACKOFF_MAX_MS as f64) as i64,
    );
    let half = cap as f64 / 2.0;
    let backoff_ms = js_round(half + half * unit_interval(random())).max(1);
    let Some(retry_after_ms) = retry_after_ms else {
        return backoff_ms;
    };
    let bounded = if retry_after_ms.is_finite() {
        retry_after_ms.clamp(0.0, FAILURE_BACKOFF_MAX_MS as f64)
    } else {
        0.0
    };
    let jittered = js_round(bounded * (1.0 + 0.2 * unit_interval(random()))).max(1);
    FAILURE_BACKOFF_MAX_MS.min(backoff_ms.max(jittered))
}

/// Add symmetric jitter to a successful polling cadence.
pub fn jitter_poll_interval_ms(
    interval_ms: i64,
    jitter_ratio: f64,
    random: f64,
) -> i64 {
    let ratio = jitter_ratio.clamp(0.0, 1.0);
    let multiplier = 1.0 - ratio + 2.0 * ratio * unit_interval(random);
    js_round(interval_ms as f64 * multiplier).max(1)
}

/// Poll delay after a successful tick; `None` means the state is terminal.
pub fn next_poll_delay_ms(session: &Value, random: f64) -> Option<i64> {
    let active_cadence = jitter_poll_interval_ms(POLL_INTERVAL_ACTIVE_MS, 0.2, random);
    match session.get("status").and_then(Value::as_str) {
        Some("active") => {
            let remaining = session
                .get("remainingMs")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            Some(js_round((remaining + 1000.0).min(active_cadence as f64)).max(1000))
        }
        Some("ended") => {
            if session.get("instanceId").and_then(Value::as_str).is_some() {
                Some(active_cadence)
            } else {
                None
            }
        }
        Some(
            "none" | "superseded" | "takeover_prompt" | "country_blocked" | "banned"
            | "model_locked" | "rate_limited" | "spend_limited" | "ip_capped"
            | "model_unavailable" | "premium_slot_taken" | "purchase_claim_released"
            | "purchase_in_use" | "purchase_capacity",
        ) => None,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn backoff_bounds_and_retry_after() {
        let low = failed_poll_delay_ms(1, None, || 0.0);
        assert_eq!(low, 10_000);
        let high = failed_poll_delay_ms(1, None, || 1.0);
        assert_eq!(high, 20_000);
        assert_eq!(failed_poll_delay_ms(10, None, || 0.0), 150_000);
        assert_eq!(failed_poll_delay_ms(100, None, || 1.0), 300_000);
        let with_retry = failed_poll_delay_ms(1, Some(60_000.0), || 0.0);
        assert_eq!(with_retry, 60_000);
    }

    #[test]
    fn next_delay_by_status() {
        let active = json!({ "status": "active", "remainingMs": 10_000 });
        assert_eq!(next_poll_delay_ms(&active, 0.5), Some(11_000));
        assert_eq!(next_poll_delay_ms(&json!({ "status": "ended" }), 0.5), None);
        assert_eq!(
            next_poll_delay_ms(&json!({ "status": "ended", "instanceId": "x" }), 0.5),
            Some(30_000)
        );
        assert_eq!(next_poll_delay_ms(&json!({ "status": "none" }), 0.5), None);
    }
}
