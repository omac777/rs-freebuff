//! Per-session charge, wallet source, and return text.
//! Ported from `common/src/util/freebuff-session-charge.ts`.

use crate::freebuff_hours::{format_hours, format_hours_short};

pub fn freebuff_charge_source_text(charged: f64, charged_from_wallet: f64) -> Option<String> {
    if charged_from_wallet <= 0.0 {
        return None;
    }
    Some(if charged_from_wallet >= charged {
        "From your wallet".to_string()
    } else {
        "Part from your wallet".to_string()
    })
}

pub fn freebuff_charge_return_text(
    returned: f64,
    settles_at_ms: Option<i64>,
    now_ms: i64,
) -> Option<String> {
    if let Some(settles_at_ms) = settles_at_ms
        && settles_at_ms > now_ms
    {
        return None;
    }
    if returned <= 0.0 {
        return Some("None back".to_string());
    }
    if format_hours(returned) == "0" {
        return Some("Under 1 hr back".to_string());
    }
    Some(format!("{} back", format_hours_short(returned)))
}

pub fn freebuff_charge_charged_text(charged: f64) -> String {
    format_hours_short(charged)
}
