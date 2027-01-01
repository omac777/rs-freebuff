//! Country verification prompts and limited-access copy.
//! Ported from `common/src/util/freebuff-country-prompt.ts`.

use serde_json::Value;

use crate::freebuff_session_response::{get_freebuff_server_access_tier, get_subscription_info};

pub const FREE_MODE_ALLOWED_COUNTRIES: [&str; 24] = [
    "US", "CA", "GB", "AU", "NZ", "IE", "NO", "SE", "DK", "FI", "NL", "AT", "LU", "IS", "DE",
    "CH", "FR", "ES", "IT", "PT", "BE", "LI", "MT", "KR",
];

fn is_allowed_country(code: &str) -> bool {
    FREE_MODE_ALLOWED_COUNTRIES.contains(&code)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffCountryVerificationPrompt {
    pub kind: &'static str,
    pub label: &'static str,
    pub tooltip: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FreebuffLimitedAccessReason {
    Vpn(FreebuffCountryVerificationPrompt),
    Proxy(FreebuffCountryVerificationPrompt),
    Anonymous { country_code: Option<String> },
    Country,
    Floor,
    Unresolved,
    Other,
}

pub fn freebuff_country_verification_prompt(
    session: Option<&Value>,
) -> Option<FreebuffCountryVerificationPrompt> {
    let session = session?;
    if get_freebuff_server_access_tier(Some(session)).as_deref() != Some("limited") {
        return None;
    }
    if get_subscription_info(Some(session))
        .and_then(|info| info.tier_id)
        .is_some()
    {
        return None;
    }
    if session.get("countryVerified") == Some(&Value::Bool(true)) {
        return None;
    }
    if session.get("verificationCanChangeAccess") == Some(&Value::Bool(false)) {
        return None;
    }
    if session.get("countryBlockReason").and_then(Value::as_str) != Some("anonymous_network") {
        return None;
    }
    let country_code = session.get("countryCode").and_then(Value::as_str);
    if !country_code.is_some_and(is_allowed_country) {
        return None;
    }
    let signals: Vec<&str> = session
        .get("ipPrivacySignals")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let proxy = !signals.contains(&"vpn") && signals.iter().any(|signal| matches!(*signal, "proxy" | "res_proxy"));
    if proxy {
        return Some(FreebuffCountryVerificationPrompt {
            kind: "proxy",
            label: "Proxy detected, verify country to unlock",
            tooltip: if signals.contains(&"res_proxy") {
                "This network is listed as a proxy, often because of a bandwidth-sharing app on a device here. Verify your country to unlock full access."
            } else {
                "This connection goes through a proxy. Turn it off, or verify your country from home internet or mobile data, to unlock full access."
            },
        });
    }
    Some(FreebuffCountryVerificationPrompt {
        kind: "vpn",
        label: "VPN detected, verify country to unlock",
        tooltip: "This connection looks like a VPN. Turn it off, or verify your country from home internet or mobile data, to unlock full access.",
    })
}

pub fn freebuff_limited_access_reason(session: Option<&Value>) -> Option<FreebuffLimitedAccessReason> {
    let session = session?;
    if get_freebuff_server_access_tier(Some(session)).as_deref() != Some("limited") {
        return None;
    }
    if get_subscription_info(Some(session))
        .and_then(|info| info.tier_id)
        .is_some()
    {
        return None;
    }
    if let Some(prompt) = freebuff_country_verification_prompt(Some(session)) {
        return Some(if prompt.kind == "proxy" {
            FreebuffLimitedAccessReason::Proxy(prompt)
        } else {
            FreebuffLimitedAccessReason::Vpn(prompt)
        });
    }
    let country_code = session
        .get("countryCode")
        .and_then(Value::as_str)
        .map(str::to_string);
    match session.get("countryBlockReason").and_then(Value::as_str) {
        Some("country_not_allowed") => Some(FreebuffLimitedAccessReason::Country),
        Some("recent_limited_country") => Some(FreebuffLimitedAccessReason::Floor),
        Some("anonymous_network") => Some(FreebuffLimitedAccessReason::Anonymous { country_code }),
        Some(
            "anonymized_or_unknown_country"
            | "missing_client_ip"
            | "unresolved_client_ip"
            | "ip_privacy_lookup_failed",
        ) => Some(FreebuffLimitedAccessReason::Unresolved),
        _ => Some(FreebuffLimitedAccessReason::Other),
    }
}

pub fn freebuff_limited_access_copy(
    reason: Option<&FreebuffLimitedAccessReason>,
) -> Option<(String, bool)> {
    match reason? {
        FreebuffLimitedAccessReason::Vpn(prompt) | FreebuffLimitedAccessReason::Proxy(prompt) => {
            Some((format!("{}. {}", prompt.label, prompt.tooltip), true))
        }
        FreebuffLimitedAccessReason::Anonymous { country_code } => {
            if country_code.as_deref().is_some_and(is_allowed_country) {
                Some((
                    "This connection looks like a VPN or proxy, so a smaller allowance applies while you use it.".to_string(),
                    false,
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}
