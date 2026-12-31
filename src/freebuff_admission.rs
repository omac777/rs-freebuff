//! Freebuff chat admission notices and predicates.
//!
//! Port of `common/src/util/freebuff-privacy.ts`,
//! `cli/src/hooks/use-freebuff-chat-admission.ts`, and the pure store logic
//! from `cli/src/state/freebuff-chat-store.ts`.

use serde_json::Value;

use crate::compiled_models::get_freebuff_model;
use crate::freebuff_hours::{format_hours_with_unit, freebucks_shortfall_line, FreebucksShortfallParams};
use crate::freebuff_model_selection::{freebucks_row_intent, FreebucksRowIntent};
use crate::freebuff_session_pools::FreebuffFreebucksInfo;
use crate::freebuff_session_response::{
    billing_settings_hidden, get_freebucks_info, get_freebuff_server_access_tier,
    get_limited_model_offers, get_rate_limits_by_model, get_referral_info, get_subscription_info,
    merge_compact_active_session, SessionFreebucks,
};

pub const FREEBUFF_TOR_BLOCKED_MESSAGE: &str =
    "Freebuff is not available over Tor. Connect without Tor and try again.";

pub fn format_freebuff_hard_blocked_privacy_signals(signals: Option<&[String]>) -> String {
    let mut labels: Vec<&str> = Vec::new();
    for signal in signals.unwrap_or(&[]) {
        let label = match signal.as_str() {
            "vpn" => "VPN",
            "proxy" | "res_proxy" => "proxy",
            "tor" => "Tor",
            _ => continue,
        };
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    match labels.len() {
        0 => "VPN, proxy, or Tor".to_string(),
        1 => labels[0].to_string(),
        _ => format!(
            "{} or {}",
            labels[..labels.len() - 1].join(", "),
            labels[labels.len() - 1]
        ),
    }
}

fn model_display_name(model_id: &str) -> String {
    get_freebuff_model(model_id).display_name
}

/// The notice the server's refusal gives, or `None` for other statuses.
pub fn freebuff_admission_notice(session: Option<&Value>) -> Option<String> {
    let session = session?;
    match session.get("status").and_then(Value::as_str)? {
        "banned" => Some(
            "This account is suspended. To appeal, visit https://freebuff.com/account?tab=standing. If this is a mistake, contact support@freebuff.com."
                .to_string(),
        ),
        "country_blocked" => {
            let reason = session
                .get("countryBlockReason")
                .and_then(Value::as_str);
            let country_code = session
                .get("countryCode")
                .and_then(Value::as_str)
                .unwrap_or("UNKNOWN");
            if reason == Some("anonymous_network") {
                let signals: Vec<String> = session
                    .get("ipPrivacySignals")
                    .and_then(|value| serde_json::from_value(value.clone()).ok())
                    .unwrap_or_default();
                Some(format!(
                    "Freebuff detected {} traffic. Disable VPN, proxy or Tor traffic and try again.",
                    format_freebuff_hard_blocked_privacy_signals(Some(&signals))
                ))
            } else if country_code == "UNKNOWN" {
                Some(
                    "Freebuff could not verify your location. Check your VPN or proxy settings and try again."
                        .to_string(),
                )
            } else {
                Some(format!(
                    "Freebuff is unavailable in {country_code}. Use /byok to use your own API key."
                ))
            }
        }
        "rate_limited" => {
            if let Some(shortfall) = session.get("freebucksShortfall") {
                let price = shortfall
                    .get("price")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let balance = shortfall
                    .get("balance")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                let shared_device = shortfall
                    .get("sharedDevice")
                    .and_then(Value::as_bool)
                    == Some(true);
                let model = session
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let line = freebucks_shortfall_line(FreebucksShortfallParams {
                    price,
                    balance,
                    model_name: Some(model_display_name(model)),
                    shared_device,
                    model_picker_hidden: false,
                    usage: false,
                });
                Some(format!(
                    "{} Choose another model or visit https://freebuff.com/plans.",
                    line.line
                ))
            } else {
                Some(
                    "Session limit reached. Choose another model or visit https://freebuff.com/plans."
                        .to_string(),
                )
            }
        }
        "spend_limited" => session
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string),
        "ip_capped" => Some(
            "Too many Freebuff sessions on this network. Try again after another session finishes."
                .to_string(),
        ),
        "superseded" => Some(
            "This session was taken over elsewhere. Send again to start a new session."
                .to_string(),
        ),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionFailureKind {
    Timeout,
    Http(u16),
    Other,
}

/// A session request's failure as `admission_status` (`^[a-z_]+$`).
pub fn session_failure_status(kind: &SessionFailureKind) -> &'static str {
    match kind {
        SessionFailureKind::Timeout => "request_timeout",
        SessionFailureKind::Http(code) if *code >= 500 => "server_error",
        SessionFailureKind::Http(_) => "request_refused",
        SessionFailureKind::Other => "request_failed",
    }
}

pub fn freebuff_turn_running(chain_in_progress: bool, stream_status: &str) -> bool {
    chain_in_progress || stream_status != "idle"
}

pub fn freebuff_chat_admission_may_start(
    turn_running: bool,
    queued_count: usize,
    queue_paused: bool,
) -> bool {
    !turn_running && queued_count > 0 && !queue_paused
}

pub const FREEBUFF_ADMISSION_QUEUE_PAUSED_MESSAGE: &str = "Your queue is paused, so no session was started. Press Esc to put your message back in the draft and send it when you are ready.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatAdmissionPhase {
    Requested,
    Confirm,
    Starting,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatAdmission {
    pub phase: ChatAdmissionPhase,
    pub model: String,
    pub message: Option<String>,
    pub choose_model: bool,
    pub status: Option<String>,
    pub metadata_checked: bool,
}

impl ChatAdmission {
    pub fn requested(model: String) -> Self {
        Self {
            phase: ChatAdmissionPhase::Requested,
            model,
            message: None,
            choose_model: false,
            status: None,
            metadata_checked: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FreebuffChatState {
    pub picker_open: bool,
    pub picker_initial_view: String,
    pub next_model: Option<String>,
    pub admission: Option<ChatAdmission>,
}

impl FreebuffChatState {
    pub fn new() -> Self {
        Self {
            picker_initial_view: "model".to_string(),
            ..Self::default()
        }
    }

    pub fn admission_in_flight(&self) -> bool {
        self.admission
            .as_ref()
            .is_some_and(|admission| admission.phase == ChatAdmissionPhase::Starting)
    }

    pub fn open_picker(&mut self, view: &str) {
        if self.admission_in_flight() {
            return;
        }
        self.picker_open = true;
        self.picker_initial_view = view.to_string();
    }

    pub fn open_model_picker(&mut self) {
        self.open_picker("model");
    }

    pub fn open_reasoning_picker(&mut self) {
        self.open_picker("reasoning");
    }

    /// Select a model. Persist the pick through `persist` unless a POST holds it.
    pub fn select_model(&mut self, model: &str, persist: impl FnOnce(&str)) {
        if self.admission_in_flight() {
            return;
        }
        persist(model);
        let waiting = self.admission.is_some();
        self.next_model = Some(model.to_string());
        self.picker_open = false;
        if waiting {
            self.admission = Some(ChatAdmission::requested(model.to_string()));
        }
    }

    pub fn chat_model(&self, selected: &str) -> String {
        self.next_model
            .clone()
            .unwrap_or_else(|| selected.to_string())
    }

    pub fn needs_admission(&self, session: Option<&Value>, selected: &str) -> bool {
        let Some(session) = session else {
            return true;
        };
        let status = session.get("status").and_then(Value::as_str);
        if status != Some("active") {
            return true;
        }
        session.get("model").and_then(Value::as_str) != Some(self.chat_model(selected).as_str())
    }

    pub fn request_admission(&mut self, selected: &str) {
        if self
            .admission
            .as_ref()
            .is_some_and(|admission| admission.phase != ChatAdmissionPhase::Failed)
        {
            return;
        }
        self.admission = Some(ChatAdmission::requested(self.chat_model(selected)));
    }
}

pub fn freebuff_background_wakes(session: Option<&Value>) -> bool {
    let Some(session) = session else {
        return false;
    };
    session.get("status").and_then(Value::as_str) == Some("active")
        && session.get("backgroundWakes").and_then(Value::as_bool) == Some(true)
}

/// The live session an event turn would run in.
pub fn freebuff_wake_session(
    session: Option<&Value>,
    selected: &str,
) -> (Option<String>, bool) {
    if session.and_then(|s| s.get("status")).and_then(Value::as_str) != Some("active")
        || !freebuff_background_wakes(session)
    {
        return (None, false);
    }
    let key = session.map(|session| {
        format!(
            "{}|{}",
            session
                .get("instanceId")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            session
                .get("admittedAt")
                .and_then(Value::as_str)
                .unwrap_or_default()
        )
    });
    let needs = FreebuffChatState::new().needs_admission(session, selected);
    (key, !needs)
}

/// Build the synthesised landing (`status: none`) session from a current one,
/// carrying quota, plan, referral, and meter fields.
pub fn to_landing_session(
    current: Option<&Value>,
    cached_referral: Option<Value>,
) -> Value {
    let access_tier = get_freebuff_server_access_tier(current);
    let rate_limits = get_rate_limits_by_model(current);
    let referral = if access_tier.is_some() {
        get_referral_info(current).or(cached_referral)
    } else {
        None
    };
    let limited = get_limited_model_offers(current);
    let subscription = get_subscription_info(current);
    let freebucks = get_freebucks_info(current, 0);
    let mut object = serde_json::Map::new();
    object.insert("status".into(), Value::String("none".into()));
    let mut insert = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            object.insert(key.to_string(), value);
        }
    };
    insert("accessTier", access_tier.map(Value::String));
    insert(
        "rateLimitsByModel",
        rate_limits.and_then(|limits| serde_json::to_value(limits).ok()),
    );
    insert("referral", referral);
    insert(
        "subscription",
        subscription.and_then(|subscription| serde_json::to_value(subscription).ok()),
    );
    let freebucks_value = match freebucks {
        SessionFreebucks::Info(info) => serde_json::to_value(*info).ok(),
        SessionFreebucks::Null => Some(Value::Null),
        SessionFreebucks::Missing => None,
    };
    insert("freebucks", freebucks_value);
    if !limited.is_empty() {
        insert("limitedModelOffers", serde_json::to_value(limited).ok());
    }
    for key in ["countryCode", "countryBlockReason", "ipPrivacySignals"] {
        if let Some(value) = current.and_then(|session| session.get(key)) {
            object.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(object)
}

/// Admission pricing step: pick the model, then decide allow, confirm, paywall,
/// or a refusal from the session status.
#[derive(Debug, Clone, PartialEq)]
pub enum AdmissionStep {
    RefreshMetadata,
    Failed {
        message: String,
        status: String,
        choose_model: bool,
    },
    Confirm {
        model: String,
        message: String,
    },
    Start {
        model: String,
    },
}

pub fn evaluate_admission(
    admission: &ChatAdmission,
    session: Option<&Value>,
    has_explicit_pick: bool,
    selected_model: &str,
    picker_open: bool,
    now_ms: i64,
) -> AdmissionStep {
    if admission.phase == ChatAdmissionPhase::Requested && !picker_open && session.is_none() {
        return AdmissionStep::RefreshMetadata;
    }
    let Some(session) = session else {
        return AdmissionStep::RefreshMetadata;
    };
    if !admission.metadata_checked {
        return AdmissionStep::RefreshMetadata;
    }
    let status = session
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if status == "banned" || status == "country_blocked" {
        return AdmissionStep::Failed {
            message: freebuff_admission_notice(Some(session)).unwrap_or_default(),
            status: status.to_string(),
            choose_model: false,
        };
    }
    let model = if has_explicit_pick {
        admission.model.clone()
    } else {
        selected_model.to_string()
    };
    let freebucks = get_freebucks_info(Some(session), now_ms);
    let freebucks_ref = match &freebucks {
        SessionFreebucks::Missing => None,
        SessionFreebucks::Null => Some(None),
        SessionFreebucks::Info(info) => Some(Some(info.as_ref())),
    };
    let active_model = (status == "active")
        .then(|| session.get("model").and_then(Value::as_str))
        .flatten();
    let intent = freebucks_row_intent(freebucks_ref, &model, active_model, now_ms);
    let display = model_display_name(&model);
    let active_replaced = status == "active"
        && session.get("model").and_then(Value::as_str) != Some(model.as_str());
    let spend_without_asking = freebucks_ref
        .flatten()
        .and_then(|info| info.spend_without_asking)
        == Some(true);
    match intent {
        FreebucksRowIntent::Paywall { price, .. } => AdmissionStep::Failed {
            message: format!(
                "Not enough hours for {display}: an hour on it takes {}. Choose another model or visit https://freebuff.com/plans.",
                format_hours_with_unit(price)
            ),
            status: "paywall".into(),
            choose_model: true,
        },
        confirm @ FreebucksRowIntent::Confirm { .. }
        | confirm @ FreebucksRowIntent::Allow { .. }
            if matches!(confirm, FreebucksRowIntent::Confirm { .. })
                || (active_replaced && !spend_without_asking) =>
        {
            AdmissionStep::Confirm {
                model,
                message: build_confirm_message(
                    session,
                    &display,
                    &freebucks,
                    active_replaced,
                    &confirm,
                ),
            }
        }
        _ => AdmissionStep::Start { model },
    }
}

fn build_confirm_message(
    session: &Value,
    display: &str,
    freebucks: &SessionFreebucks,
    active_replaced: bool,
    intent: &FreebucksRowIntent,
) -> String {
    let status = session
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let cost = match intent {
        FreebucksRowIntent::Confirm { price, .. } | FreebucksRowIntent::Allow { price, .. } => {
            match price {
                None => {
                    if matches!(freebucks, SessionFreebucks::Null) {
                        "may spend wallet hours".to_string()
                    } else {
                        "starts a new session".to_string()
                    }
                }
                Some(price) => format!(
                    "takes {} from your balance",
                    format_hours_with_unit(*price)
                ),
            }
        }
        FreebucksRowIntent::Paywall { price, .. } => format!(
            "takes {} from your balance",
            format_hours_with_unit(*price)
        ),
    };
    let wallet = match intent {
        FreebucksRowIntent::Confirm {
            wallet_spend: Some(wallet),
            ..
        } if *wallet > 0.0 => format!(
            " Uses {} from your wallet.",
            format_hours_with_unit(*wallet)
        ),
        _ => String::new(),
    };
    let ends = if status == "active" && active_replaced {
        " This ends your current model session; your conversation is kept."
    } else {
        ""
    };
    let earned = if matches!(
        intent,
        FreebucksRowIntent::Confirm {
            claim_earned: true,
            ..
        }
    ) {
        " Earned hours will be claimed on admission."
    } else {
        ""
    };
    format!("{display} {cost}.{wallet}{ends}{earned}")
}

/// Compact-poll merge helper exposed for callers.
pub fn merge_active_session(current: Option<&Value>, next: &Value) -> Option<Value> {
    merge_compact_active_session(current, next)
}

/// Whether the billing page is hidden for the given session's fields.
pub fn session_billing_hidden(session: Option<&Value>, now_ms: i64) -> bool {
    let freebucks = get_freebucks_info(session, now_ms);
    billing_settings_hidden(
        freebucks.as_ref(),
        get_subscription_info(session).as_ref(),
    )
}

/// The Freebucks block, flattened for callers that treat missing and null alike.
pub fn freebucks_of(session: Option<&Value>, now_ms: i64) -> Option<Option<FreebuffFreebucksInfo>> {
    match get_freebucks_info(session, now_ms) {
        SessionFreebucks::Missing => None,
        SessionFreebucks::Null => Some(None),
        SessionFreebucks::Info(info) => Some(Some(*info)),
    }
}
