//! Session response accessors, compact merge, and gate codes.
//!
//! Port of the helper surface of `common/src/types/freebuff-session.ts` and
//! `cli/src/utils/freebuff-session-api.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::freebuff_session_pools::{
    apply_freebucks_price_changes, FreebuffFreebucksInfo, FreebuffSessionRateLimit,
};

pub const QUIET_DAILY_METER_SHOWS_AT: f64 = 0.75;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffSubscriptionUsage {
    #[serde(default)]
    pub day_used: f64,
    #[serde(default)]
    pub day_limit: f64,
    #[serde(default)]
    pub five_day_used: f64,
    #[serde(default)]
    pub five_day_limit: f64,
    #[serde(default)]
    pub month_used: f64,
    #[serde(default)]
    pub month_limit: f64,
    #[serde(default)]
    pub day_premium_used: f64,
    #[serde(default)]
    pub day_premium_limit: f64,
    #[serde(default)]
    pub day_reset_at: Option<String>,
    #[serde(default)]
    pub period_ends_at: Option<String>,
    #[serde(default)]
    pub free_day_used: Option<f64>,
    #[serde(default)]
    pub free_day_limit: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffSubscriptionInfo {
    #[serde(default)]
    pub tier_id: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub billing_interval: Option<String>,
    #[serde(default)]
    pub renews_at: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub payment_failed_tier_id: Option<String>,
    #[serde(default)]
    pub usage: Option<FreebuffSubscriptionUsage>,
    #[serde(default)]
    pub upgrade_hidden: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffLimitedModelOffer {
    pub model: String,
    pub remaining: i64,
    pub total: i64,
    pub user_remaining: i64,
    #[serde(default)]
    pub user_reset_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionFreebucks {
    Missing,
    Null,
    Info(Box<FreebuffFreebucksInfo>),
}

impl SessionFreebucks {
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    pub fn as_ref(&self) -> Option<&FreebuffFreebucksInfo> {
        match self {
            Self::Info(info) => Some(info),
            _ => None,
        }
    }
}

fn session_status(session: Option<&Value>) -> Option<&str> {
    session?.get("status").and_then(Value::as_str)
}

pub fn get_freebucks_info(session: Option<&Value>, now_ms: i64) -> SessionFreebucks {
    let Some(session) = session else {
        return SessionFreebucks::Missing;
    };
    let Some(value) = session.get("freebucks") else {
        return SessionFreebucks::Missing;
    };
    if value.is_null() {
        return SessionFreebucks::Null;
    }
    match serde_json::from_value::<FreebuffFreebucksInfo>(value.clone()) {
        Ok(info) => SessionFreebucks::Info(Box::new(apply_freebucks_price_changes(&info, now_ms))),
        Err(_) => SessionFreebucks::Missing,
    }
}

pub fn get_freebuff_server_access_tier(session: Option<&Value>) -> Option<String> {
    session?
        .get("accessTier")
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub fn get_free_windows_info(session: Option<&Value>) -> Option<Value> {
    session?.get("freeWindows").cloned()
}

pub fn get_subscription_info(session: Option<&Value>) -> Option<FreebuffSubscriptionInfo> {
    let value = session?.get("subscription")?;
    serde_json::from_value(value.clone()).ok()
}

pub fn get_rate_limits_by_model(
    session: Option<&Value>,
) -> Option<BTreeMap<String, FreebuffSessionRateLimit>> {
    let value = session?.get("rateLimitsByModel")?;
    serde_json::from_value(value.clone()).ok()
}

pub fn get_referral_info(session: Option<&Value>) -> Option<Value> {
    session?.get("referral").cloned()
}

pub fn get_glm_promo(session: Option<&Value>) -> Option<Value> {
    session?.get("glmPromo").cloned()
}

pub fn get_limited_model_offers(session: Option<&Value>) -> Vec<FreebuffLimitedModelOffer> {
    session
        .and_then(|session| session.get("limitedModelOffers"))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

pub fn reads_usage(info: Option<&FreebuffFreebucksInfo>) -> bool {
    info.and_then(|info| info.quiet_daily_meter) == Some(true)
}

pub fn daily_meter_quiet(info: &FreebuffFreebucksInfo) -> bool {
    info.quiet_daily_meter == Some(true)
        && info.daily.spent < info.daily.limit * QUIET_DAILY_METER_SHOWS_AT
}

pub fn billing_settings_hidden(
    freebucks: Option<&FreebuffFreebucksInfo>,
    subscription: Option<&FreebuffSubscriptionInfo>,
) -> bool {
    let Some(freebucks) = freebucks else {
        return false;
    };
    freebucks.upgrade_hidden == Some(true)
        && freebucks.plan_id.as_deref().is_none_or(str::is_empty)
        && subscription
            .and_then(|subscription| subscription.tier_id.as_deref())
            .is_none_or(str::is_empty)
        && subscription
            .and_then(|subscription| subscription.payment_failed_tier_id.as_deref())
            .is_none_or(str::is_empty)
}

/// Keep fields a compact poll omits, only for the same active session.
pub fn merge_compact_active_session(current: Option<&Value>, next: &Value) -> Option<Value> {
    let current = current?;
    if session_status(Some(current)) != Some("active")
        || session_status(Some(next)) != Some("active")
        || current.get("instanceId") != next.get("instanceId")
        || current.get("model") != next.get("model")
    {
        return None;
    }
    let mut merged = next.as_object()?.clone();
    let carry = |merged: &mut serde_json::Map<String, Value>, key: &str, check_null: bool| {
        let next_value = merged.get(key);
        let needs = match next_value {
            None => true,
            Some(Value::Null) => check_null,
            Some(_) => false,
        };
        if needs
            && let Some(previous) = current.get(key)
        {
            merged.insert(key.to_string(), previous.clone());
        }
    };
    carry(&mut merged, "rateLimit", false);
    carry(&mut merged, "rateLimitsByModel", false);
    carry(&mut merged, "subscription", false);
    // `freebucks` carries only when the key is absent, not when it is null.
    if !merged.contains_key("freebucks")
        && let Some(previous) = current.get("freebucks")
    {
        merged.insert("freebucks".to_string(), previous.clone());
    }
    Some(Value::Object(merged))
}

pub fn holds_live_freebuff_slot(current: Option<&Value>) -> bool {
    let Some(current) = current else {
        return false;
    };
    match session_status(Some(current)) {
        Some("active") => true,
        Some("ended") => current
            .get("instanceId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreebuffGateInfo {
    pub status: u16,
    pub ends_the_session: bool,
}

pub fn freebuff_gate_code(code: &str) -> Option<FreebuffGateInfo> {
    match code {
        "waiting_room_required" => Some(FreebuffGateInfo {
            status: 428,
            ends_the_session: true,
        }),
        "session_expired" => Some(FreebuffGateInfo {
            status: 410,
            ends_the_session: true,
        }),
        "session_superseded" => Some(FreebuffGateInfo {
            status: 409,
            ends_the_session: true,
        }),
        "session_model_mismatch" => Some(FreebuffGateInfo {
            status: 409,
            ends_the_session: true,
        }),
        "session_limit_reached" => Some(FreebuffGateInfo {
            status: 409,
            ends_the_session: false,
        }),
        "waiting_room_queued" => Some(FreebuffGateInfo {
            status: 429,
            ends_the_session: false,
        }),
        "model_unavailable" => Some(FreebuffGateInfo {
            status: 410,
            ends_the_session: false,
        }),
        _ => None,
    }
}

/// The gate code an error/status pair names, or `None` for anything else.
pub fn get_freebuff_gate_code(error: Option<&str>, status_code: Option<u16>) -> Option<String> {
    let error = error?;
    let info = freebuff_gate_code(error)?;
    (Some(info.status) == status_code).then(|| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accessors_read_session_fields() {
        let session = json!({
            "status": "active",
            "accessTier": "limited",
            "instanceId": "cli:1",
            "model": "deepseek/deepseek-v4-flash",
            "freebucks": { "balance": 5.0, "prices": { "m": 5.0 } },
            "subscription": { "tierId": "pro" },
            "rateLimitsByModel": {
                "m": { "model": "m", "limit": 5, "recentCount": 1 }
            },
            "limitedModelOffers": [
                { "model": "anthropic/claude-fable-5.1", "remaining": 1, "total": 2, "userRemaining": 0 }
            ]
        });
        assert_eq!(
            get_freebuff_server_access_tier(Some(&session)).as_deref(),
            Some("limited")
        );
        assert!(matches!(
            get_freebucks_info(Some(&session), 0),
            SessionFreebucks::Info(_)
        ));
        assert_eq!(
            get_subscription_info(Some(&session))
                .unwrap()
                .tier_id
                .as_deref(),
            Some("pro")
        );
        assert_eq!(
            get_rate_limits_by_model(Some(&session))
                .unwrap()
                .get("m")
                .unwrap()
                .limit,
            5
        );
        assert_eq!(get_limited_model_offers(Some(&session)).len(), 1);
        assert!(holds_live_freebuff_slot(Some(&session)));
    }

    #[test]
    fn compact_merge_carries_only_missing_fields() {
        let current = json!({
            "status": "active",
            "instanceId": "a",
            "model": "m",
            "rateLimitsByModel": { "m": { "model": "m", "limit": 1, "recentCount": 0 } },
            "freebucks": { "balance": 5.0, "prices": {} }
        });
        let next = json!({
            "status": "active",
            "instanceId": "a",
            "model": "m"
        });
        let merged = merge_compact_active_session(Some(&current), &next).unwrap();
        assert!(merged.get("rateLimitsByModel").is_some());
        assert!(merged.get("freebucks").is_some());
        let mut other = next.clone();
        other["instanceId"] = json!("b");
        assert!(merge_compact_active_session(Some(&current), &other).is_none());
        let mut null_next = next.clone();
        null_next["freebucks"] = Value::Null;
        let merged = merge_compact_active_session(Some(&current), &null_next).unwrap();
        assert!(merged["freebucks"].is_null());
    }

    #[test]
    fn gate_codes_and_quiet_meter() {
        assert_eq!(freebuff_gate_code("model_unavailable").unwrap().status, 410);
        assert!(!freebuff_gate_code("model_unavailable").unwrap().ends_the_session);
        assert_eq!(
            get_freebuff_gate_code(Some("session_expired"), Some(410)).as_deref(),
            Some("session_expired")
        );
        assert_eq!(get_freebuff_gate_code(Some("nope"), Some(400)), None);
    }
}
