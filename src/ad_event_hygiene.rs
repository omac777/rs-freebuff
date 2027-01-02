//! Ad-event hygiene shared by every ack/click client and the routes.
//! Ported from `common/src/ads/ad-event-hygiene.ts`.

use std::collections::HashSet;

use regex::Regex;
use serde_json::Value;

pub const FREEBUFF_EVENT_ID_HEADER: &str = "X-Freebuff-Event-Id";
pub const FREEBUFF_RENDER_DELAY_HEADER: &str = "X-Freebuff-Render-Delay-Ms";
pub const AD_EVENT_SAMPLE_RATE: f64 = 1.0;
pub const RENDER_DELAY_MAX_MS: i64 = 86_400_000;

const CLIENT_EVENT_ID_MAX_LENGTH: usize = 128;

pub const DOCK_EXPAND_METHODS: &[&str] = &["click", "key"];
pub const DOCK_COLLAPSE_METHODS: &[&str] = &[
    "esc", "close", "key", "outside", "rotate", "send", "gone",
];
pub const DOCK_CLICK_ORIGINS: &[&str] = &["dock", "panel"];
pub const DOCK_ACCIDENTAL_CLICK_MS: i64 = 300;

pub const AD_EVENT_CLIENT_FAMILIES: &[&str] = &["cli", "desktop", "web", "unknown"];

/// The first candidate that is a bounded, printable event id.
pub fn read_client_event_id(candidates: &[Option<&str>]) -> Option<String> {
    let pattern =
        Regex::new(r"^[A-Za-z0-9._:-]+$").expect("client event id pattern valid");
    for candidate in candidates {
        let Some(candidate) = candidate else {
            continue;
        };
        let value = candidate.trim();
        if !value.is_empty()
            && value.encode_utf16().count() <= CLIENT_EVENT_ID_MAX_LENGTH
            && pattern.is_match(value)
        {
            return Some(value.to_string());
        }
    }
    None
}

fn parse_numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<f64>().ok()
            }
        }
        _ => None,
    }
}

/// Clamp a client-measured render delay to `[0, RENDER_DELAY_MAX_MS]`.
pub fn clamp_render_delay_ms(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    let numeric = parse_numeric(value)?;
    if !numeric.is_finite() {
        return None;
    }
    let rounded = numeric.round().clamp(0.0, RENDER_DELAY_MAX_MS as f64);
    Some(rounded as i64)
}

/// The first candidate that clamps to a number.
pub fn read_render_delay_ms(candidates: &[Option<&Value>]) -> Option<i64> {
    for candidate in candidates {
        if let Some(clamped) = clamp_render_delay_ms(*candidate) {
            return Some(clamped);
        }
    }
    None
}

/// Per-session dedupe for `ads.dock_expanded`, keyed by `impUrl`.
pub fn claim_dock_expansion(expansions_fired: &mut HashSet<String>, imp_url: &str) -> bool {
    if imp_url.is_empty() {
        return false;
    }
    if expansions_fired.contains(imp_url) {
        return false;
    }
    expansions_fired.insert(imp_url.to_string());
    true
}

/// Non-negative whole milliseconds; a clock that moved backwards is a zero.
pub fn dock_dwell_ms(opened_at_ms: f64, now: f64) -> i64 {
    if !opened_at_ms.is_finite() || !now.is_finite() {
        return 0;
    }
    (now - opened_at_ms).round().max(0.0) as i64
}

/// Which client family sent a request, from the leading product token of its
/// `User-Agent`.
pub fn client_family_from_user_agent(raw: Option<&str>) -> &'static str {
    let Some(raw) = raw else {
        return "unknown";
    };
    let trimmed = raw.trim();
    let first_token = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("");
    let product = first_token
        .split('/')
        .next()
        .unwrap_or("")
        .to_lowercase();
    match product.as_str() {
        "freebuff-cli" | "codebuff-cli" => "cli",
        "freebuff-desktop" | "codebuff-desktop" => "desktop",
        "mozilla" => "web",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn event_ids_and_render_delay_clamp() {
        assert_eq!(
            read_client_event_id(&[None, Some("  abc-1  "), Some("bad id")]),
            Some("abc-1".to_string())
        );
        assert_eq!(read_client_event_id(&[Some("has space")]), None);
        assert_eq!(read_client_event_id(&[Some("a".repeat(129).as_str())]), None);
        assert_eq!(clamp_render_delay_ms(Some(&json!(-5))), Some(0));
        assert_eq!(clamp_render_delay_ms(Some(&json!(9e12_f64))), Some(RENDER_DELAY_MAX_MS));
        assert_eq!(clamp_render_delay_ms(Some(&json!("120"))), Some(120));
        assert_eq!(clamp_render_delay_ms(Some(&json!("  "))), None);
        assert_eq!(clamp_render_delay_ms(Some(&json!("nope"))), None);
        assert_eq!(
            read_render_delay_ms(&[Some(&json!("nope")), Some(&json!(12.6))]),
            Some(13)
        );
    }

    #[test]
    fn dock_helpers_and_client_family() {
        let mut fired = HashSet::new();
        assert!(claim_dock_expansion(&mut fired, "https://imp/1"));
        assert!(!claim_dock_expansion(&mut fired, "https://imp/1"));
        assert!(!claim_dock_expansion(&mut fired, ""));
        assert_eq!(dock_dwell_ms(1000.0, 900.0), 0);
        assert_eq!(dock_dwell_ms(1000.0, 1250.6), 251);
        assert_eq!(
            client_family_from_user_agent(Some("Freebuff-Desktop/1.2")),
            "desktop"
        );
        assert_eq!(client_family_from_user_agent(Some("codebuff-cli/0.1")), "cli");
        assert_eq!(client_family_from_user_agent(Some("Mozilla/5.0")), "web");
        assert_eq!(client_family_from_user_agent(Some("curl/8")), "unknown");
        assert_eq!(client_family_from_user_agent(None), "unknown");
    }
}
