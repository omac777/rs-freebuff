//! Shared Freebuff session state and lifecycle transforms.
//!
//! Port of `cli/src/state/freebuff-session-store.ts` and the state helpers in
//! `cli/src/hooks/use-freebuff-session.ts`.

use std::path::Path;

use serde_json::{json, Value};

use crate::freebuff_model_store::freebuff_default_model_for_session;
use crate::freebuff_session_identity::freebuff_cli_attempt_id;
use crate::freebuff_session_relaunch::{
    forget_live_freebuff_session, save_freebuff_session_for_relaunch,
    FreebuffSessionHandoff,
};
use crate::freebuff_session_response::{
    get_freebucks_info, get_freebuff_server_access_tier, get_rate_limits_by_model,
    get_referral_info, get_subscription_info, holds_live_freebuff_slot, SessionFreebucks,
};
use crate::freebuff_catalog_store::FreebuffModelDirectory;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffSessionRetry {
    pub attempt: i64,
    pub retry_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreebuffSessionFailureType {
    Http { status_code: u16 },
    Timeout,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffSessionFailure {
    pub kind: FreebuffSessionFailureType,
    pub message: String,
    pub retry: Option<FreebuffSessionRetry>,
    pub outcome_unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAdmission {
    pub instance_id: String,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseTarget {
    Noop,
    MissingAuth,
    Release {
        instance_id: String,
        token: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct FreebuffSessionStore {
    pub session: Option<Value>,
    pub pending_admission: Option<PendingAdmission>,
    pub last_refund: Option<f64>,
    pub pending_refund: Option<PendingAdmission>,
    pub slot_kept_for_relaunch: bool,
    pub failure: Option<FreebuffSessionFailure>,
}

impl Default for FreebuffSessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FreebuffSessionStore {
    pub fn new() -> Self {
        Self {
            session: None,
            pending_admission: None,
            last_refund: None,
            pending_refund: None,
            slot_kept_for_relaunch: false,
            failure: None,
        }
    }

    pub fn set_session(&mut self, session: Option<Value>) {
        let clear_refund = match &session {
            None => true,
            Some(value) => value.get("status").and_then(Value::as_str) == Some("active"),
        };
        if session.is_none() {
            self.pending_admission = None;
        }
        if clear_refund {
            self.last_refund = None;
            self.pending_refund = None;
        }
        self.session = session;
    }

    pub fn set_failure(&mut self, failure: Option<FreebuffSessionFailure>) {
        self.failure = failure;
    }

    pub fn set_pending_admission(&mut self, pending: Option<PendingAdmission>) {
        self.pending_admission = pending;
    }

    /// Keep the held slot through an update restart.
    pub fn keep_slot_for_relaunch(
        &mut self,
        config_dir: &Path,
        launcher_pid: &str,
        token: &str,
        now_ms: i64,
    ) {
        let current = self.session.as_ref();
        let instance = current
            .and_then(|value| value.get("instanceId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| {
                self.pending_admission
                    .as_ref()
                    .map(|pending| pending.instance_id.clone())
            });
        if freebuff_cli_attempt_id(instance.as_deref()).is_some() {
            let active = current
                .and_then(|value| value.get("status"))
                .and_then(Value::as_str)
                == Some("active");
            let saved = if active && !token.is_empty() {
                let model = current
                    .and_then(|value| value.get("model"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                save_freebuff_session_for_relaunch(
                    config_dir,
                    launcher_pid,
                    &FreebuffSessionHandoff {
                        instance_id: instance.unwrap_or_default(),
                        model: model.to_string(),
                    },
                    token,
                    now_ms,
                )
            } else {
                false
            };
            if !saved {
                return;
            }
        }
        self.slot_kept_for_relaunch = true;
    }

    pub fn keep_slot_for_resume(&mut self) {
        if self
            .session
            .as_ref()
            .and_then(|value| value.get("status"))
            .and_then(Value::as_str)
            != Some("active")
        {
            return;
        }
        self.slot_kept_for_relaunch = true;
    }

    /// Decide what `releaseSlot` must DELETE, or that it is a no-op.
    pub fn release_target(
        &self,
        target: Option<&Value>,
        current_token: Option<&str>,
    ) -> ReleaseTarget {
        if self.slot_kept_for_relaunch {
            return ReleaseTarget::Noop;
        }
        let target_session = target.or(self.session.as_ref());
        let instance_id = if holds_live_freebuff_slot(target_session) {
            target_session
                .and_then(|value| value.get("instanceId"))
                .and_then(Value::as_str)
                .map(str::to_string)
        } else {
            self.pending_admission
                .as_ref()
                .map(|pending| pending.instance_id.clone())
        };
        let Some(instance_id) = instance_id else {
            return ReleaseTarget::Noop;
        };
        let token = match &self.pending_admission {
            Some(pending) if pending.instance_id == instance_id => pending.token.clone(),
            _ => current_token.unwrap_or_default().to_string(),
        };
        if token.is_empty() || instance_id.is_empty() {
            return ReleaseTarget::MissingAuth;
        }
        ReleaseTarget::Release {
            instance_id,
            token,
        }
    }

    /// Apply the server receipt of a confirmed DELETE.
    pub fn complete_release(
        &mut self,
        config_dir: &Path,
        owner_pid: i64,
        instance_id: &str,
        token: &str,
        receipt: &Value,
        still_owned: bool,
    ) -> bool {
        if receipt.get("status").and_then(Value::as_str) != Some("ended") {
            return false;
        }
        forget_live_freebuff_session(config_dir, owner_pid, Some(instance_id));
        if self
            .pending_admission
            .as_ref()
            .is_some_and(|pending| pending.instance_id == instance_id)
        {
            self.pending_admission = None;
        }
        if still_owned {
            self.last_refund = receipt.get("freebucksRefund").and_then(Value::as_f64);
            let refund_pending = receipt
                .get("freebucksRefundPending")
                .and_then(Value::as_bool)
                == Some(true);
            self.pending_refund = refund_pending.then(|| PendingAdmission {
                instance_id: instance_id.to_string(),
                token: token.to_string(),
            });
            self.failure = None;
        }
        true
    }

    /// Apply a failed DELETE, with `status_code` when the error carried one.
    pub fn fail_release(
        &mut self,
        message: String,
        status_code: Option<u16>,
        still_owned: bool,
    ) {
        if still_owned {
            self.failure = Some(FreebuffSessionFailure {
                kind: FreebuffSessionFailureType::Other,
                message,
                retry: None,
                outcome_unknown: status_code.is_none_or(|code| code >= 500),
            });
        }
    }

    /// Apply a confirmed refund receipt to a pending refund.
    pub fn apply_refund_receipt(&mut self, receipt: &Value) {
        if receipt.get("status").and_then(Value::as_str) == Some("ended")
            && receipt
                .get("freebucksRefundPending")
                .and_then(Value::as_bool)
                != Some(true)
        {
            self.last_refund = receipt.get("freebucksRefund").and_then(Value::as_f64);
            self.pending_refund = None;
        }
    }
}

/// The live instance id, if the session holds a server-side slot.
pub fn get_freebuff_instance_id(session: Option<&Value>) -> Option<String> {
    if !holds_live_freebuff_slot(session) {
        return None;
    }
    session?
        .get("instanceId")
        .and_then(Value::as_str)
        .map(str::to_string)
}

pub fn mark_superseded() -> Value {
    json!({ "status": "superseded" })
}

pub fn mark_country_blocked(
    country_code: &str,
    country_block_reason: Option<&str>,
    ip_privacy_signals: Option<Vec<String>>,
) -> Value {
    let mut object = serde_json::Map::new();
    object.insert("status".into(), Value::String("country_blocked".into()));
    object.insert("countryCode".into(), Value::String(country_code.to_string()));
    if let Some(reason) = country_block_reason {
        object.insert(
            "countryBlockReason".into(),
            Value::String(reason.to_string()),
        );
    }
    if let Some(signals) = ip_privacy_signals {
        object.insert(
            "ipPrivacySignals".into(),
            serde_json::to_value(signals).unwrap_or(Value::Null),
        );
    }
    Value::Object(object)
}

/// Local `ended` state without an instance id, preserving quota and plan data.
pub fn mark_session_ended(current: Option<&Value>) -> Value {
    let rate_limits = get_rate_limits_by_model(current);
    let subscription = get_subscription_info(current);
    let freebucks = get_freebucks_info(current, 0);
    let access_tier = get_freebuff_server_access_tier(current);
    let mut object = serde_json::Map::new();
    object.insert("status".into(), Value::String("ended".into()));
    if let Some(tier) = access_tier {
        object.insert("accessTier".into(), Value::String(tier));
    }
    if let Some(limits) = rate_limits
        && let Ok(value) = serde_json::to_value(limits)
    {
        object.insert("rateLimitsByModel".into(), value);
    }
    if let Some(subscription) = subscription
        && let Ok(value) = serde_json::to_value(subscription)
    {
        object.insert("subscription".into(), value);
    }
    match freebucks {
        SessionFreebucks::Info(info) => {
            if let Ok(value) = serde_json::to_value(*info) {
                object.insert("freebucks".into(), value);
            }
        }
        SessionFreebucks::Null => {
            object.insert("freebucks".into(), Value::Null);
        }
        SessionFreebucks::Missing => {}
    }
    Value::Object(object)
}

/// Reconcile the picker selection when fresh session state arrives.
pub fn resolve_freebuff_model_selection_for_session(
    selected_model: &str,
    session: &Value,
    has_explicit_pick: bool,
    directory: &FreebuffModelDirectory,
    now_ms: i64,
) -> String {
    let status = session.get("status").and_then(Value::as_str);
    if status == Some("active") {
        return session
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(selected_model)
            .to_string();
    }
    let access_tier = session.get("accessTier").and_then(Value::as_str);
    if status == Some("none") && !has_explicit_pick {
        let is_subscriber = get_subscription_info(Some(session))
            .and_then(|subscription| subscription.tier_id)
            .is_some_and(|tier| !tier.is_empty());
        let freebucks = get_freebucks_info(Some(session), now_ms);
        let freebucks_ref = match &freebucks {
            SessionFreebucks::Missing => None,
            SessionFreebucks::Null => Some(None),
            SessionFreebucks::Info(info) => Some(Some(info.as_ref())),
        };
        return freebuff_default_model_for_session(
            directory,
            access_tier,
            is_subscriber,
            freebucks_ref,
            now_ms,
        );
    }
    if status == Some("none") && access_tier == Some("limited") {
        let is_subscriber = get_subscription_info(Some(session))
            .and_then(|subscription| subscription.tier_id)
            .is_some_and(|tier| !tier.is_empty());
        let tier = access_tier.unwrap_or("full");
        return directory.resolve_for_access_tier(Some(selected_model), Some(tier), is_subscriber);
    }
    selected_model.to_string()
}

/// Carry the current Freebucks block onto a refusal that has none.
pub fn carry_freebucks_onto_refusal(current: Option<&Value>, next: &mut Value, now_ms: i64) {
    let status = next.get("status").and_then(Value::as_str);
    if !matches!(status, Some("rate_limited" | "spend_limited")) {
        return;
    }
    if next.get("freebucks").is_some() {
        return;
    }
    match get_freebucks_info(current, now_ms) {
        SessionFreebucks::Info(info) => {
            if let Ok(value) = serde_json::to_value(*info) {
                next["freebucks"] = value;
            }
        }
        SessionFreebucks::Null => next["freebucks"] = Value::Null,
        SessionFreebucks::Missing => {}
    }
}

/// Carry referral data from the current session when a response lacks it.
pub fn carry_referral(current: Option<&Value>, next: &Value, cached: Option<Value>) -> Option<Value> {
    if get_referral_info(Some(next)).is_some() {
        return get_referral_info(Some(next));
    }
    if get_freebuff_server_access_tier(Some(next)).is_some() {
        return get_referral_info(current).or(cached);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_target_prefers_pending_admission_token() {
        let mut store = FreebuffSessionStore::new();
        store.set_pending_admission(Some(PendingAdmission {
            instance_id: "cli:1".into(),
            token: "pending-tok".into(),
        }));
        let session = json!({ "status": "active", "instanceId": "cli:1" });
        store.set_session(Some(session));
        assert_eq!(
            store.release_target(None, Some("other-tok")),
            ReleaseTarget::Release {
                instance_id: "cli:1".into(),
                token: "pending-tok".into(),
            }
        );
        store.keep_slot_for_resume();
        assert_eq!(store.release_target(None, Some("other-tok")), ReleaseTarget::Noop);
    }

    #[test]
    fn set_session_clears_pending_and_refunds() {
        let mut store = FreebuffSessionStore::new();
        store.set_pending_admission(Some(PendingAdmission {
            instance_id: "cli:1".into(),
            token: "tok".into(),
        }));
        store.set_session(Some(json!({ "status": "active", "instanceId": "cli:1" })));
        assert!(store.pending_admission.is_none());
        store.last_refund = Some(2.0);
        store.set_session(Some(json!({ "status": "none" })));
        assert!(store.last_refund.is_none());
    }

    #[test]
    fn mark_ended_keeps_meter_fields() {
        let current = json!({
            "status": "active",
            "accessTier": "limited",
            "rateLimitsByModel": { "m": { "model": "m", "limit": 2, "recentCount": 1 } },
            "subscription": { "tierId": "pro" },
            "freebucks": { "balance": 5.0, "prices": {} }
        });
        let ended = mark_session_ended(Some(&current));
        assert_eq!(ended["status"], "ended");
        assert_eq!(ended["accessTier"], "limited");
        assert!(ended.get("rateLimitsByModel").is_some());
        assert_eq!(ended["freebucks"]["balance"], 5.0);
        assert_eq!(get_freebuff_instance_id(Some(&ended)), None);
    }
}
