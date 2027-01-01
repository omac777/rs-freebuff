//! Ad expiry policy and per-impression clock.
//! Ported from `common/src/ads/ad-expiry.ts` and
//! `cli/src/ads/ad-expiry-clock.ts`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

pub const AD_EXPIRY_DEFAULT_ROTATION_MS: i64 = 180_000;
pub const AD_EXPIRY_CHECK_MS: i64 = 15_000;
pub const AD_AWAY_IDLE_MS: i64 = 30_000;
const MAX_TRACKED: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdExpiryLimits {
    pub max_shown_ms: i64,
    pub away_expiry_ms: i64,
}

fn rotation(rotation_ms: Option<i64>) -> i64 {
    rotation_ms.filter(|value| *value > 0).unwrap_or(AD_EXPIRY_DEFAULT_ROTATION_MS)
}

pub fn ad_expiry_limits(rotation_ms: Option<i64>) -> AdExpiryLimits {
    let rotation = rotation(rotation_ms);
    AdExpiryLimits {
        max_shown_ms: 2 * rotation,
        away_expiry_ms: rotation,
    }
}

pub fn ad_expired(shown_at: Option<i64>, now: i64, away: bool, limits: AdExpiryLimits) -> bool {
    let Some(shown_at) = shown_at else {
        return false;
    };
    let shown = now - shown_at;
    shown >= limits.max_shown_ms || (away && shown >= limits.away_expiry_ms)
}

fn positive_ms(value: Option<&Value>) -> Option<i64> {
    value
        .filter(|value| value.is_number())
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| value as i64)
}

pub fn ad_expiry_limits_from_policy(body: &Value) -> AdExpiryLimits {
    let fallback = ad_expiry_limits(None);
    AdExpiryLimits {
        max_shown_ms: positive_ms(body.get("adMaxShownMs")).unwrap_or(fallback.max_shown_ms),
        away_expiry_ms: positive_ms(body.get("adAwayExpiryMs")).unwrap_or(fallback.away_expiry_ms),
    }
}

pub fn ad_away(focused: Option<bool>, active: bool) -> bool {
    focused == Some(false) || !active
}

pub struct AdExpiryClock {
    policy_limits: Option<AdExpiryLimits>,
    shown_at: BTreeMap<String, i64>,
    expired: BTreeSet<String>,
}

impl AdExpiryClock {
    pub fn new() -> Self {
        Self {
            policy_limits: None,
            shown_at: BTreeMap::new(),
            expired: BTreeSet::new(),
        }
    }

    pub fn set_policy(&mut self, body: Option<&Value>) {
        self.policy_limits = body.map(ad_expiry_limits_from_policy);
    }

    pub fn limits(&self) -> AdExpiryLimits {
        self.policy_limits.unwrap_or_else(|| ad_expiry_limits(None))
    }

    pub fn note_drawn(&mut self, imp_url: &str, now: i64) {
        if imp_url.is_empty() || self.shown_at.contains_key(imp_url) {
            return;
        }
        if self.shown_at.len() >= MAX_TRACKED
            && let Some(oldest) = self.shown_at.keys().next().cloned()
        {
            self.shown_at.remove(&oldest);
            self.expired.remove(&oldest);
        }
        self.shown_at.insert(imp_url.to_string(), now);
    }

    pub fn shown_at(&self, imp_url: &str) -> Option<i64> {
        self.shown_at.get(imp_url).copied()
    }

    pub fn is_expired(&mut self, imp_url: &str, now: i64, away: bool) -> bool {
        if imp_url.is_empty() {
            return false;
        }
        if self.expired.contains(imp_url) {
            return true;
        }
        let Some(first) = self.shown_at.get(imp_url).copied() else {
            return false;
        };
        let gone = ad_expired(Some(first), now, away, self.limits());
        if gone {
            self.expired.insert(imp_url.to_string());
        }
        gone
    }

    pub fn reset(&mut self) {
        self.policy_limits = None;
        self.shown_at.clear();
        self.expired.clear();
    }
}

impl Default for AdExpiryClock {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_falls_back_to_defaults() {
        let limits = ad_expiry_limits_from_policy(&serde_json::json!({"adMaxShownMs": 1000}));
        assert_eq!(limits.max_shown_ms, 1000);
        assert_eq!(limits.away_expiry_ms, AD_EXPIRY_DEFAULT_ROTATION_MS);
        let bad = ad_expiry_limits_from_policy(&serde_json::json!({"adMaxShownMs": 0}));
        assert_eq!(bad.max_shown_ms, 2 * AD_EXPIRY_DEFAULT_ROTATION_MS);
    }

    #[test]
    fn expired_impression_stays_expired() {
        let mut clock = AdExpiryClock::new();
        clock.note_drawn("u", 0);
        assert!(!clock.is_expired("u", 1000, false));
        assert!(clock.is_expired("u", 360_000, false));
        assert!(clock.is_expired("u", 0, false));
    }
}
