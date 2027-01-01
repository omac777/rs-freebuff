//! Shape checks for acquisition identity match keys.
//! Ported from `common/src/util/acquisition-matching.ts`.

use serde_json::Value;

pub fn valid_hashed_email_hex(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        Some(text.to_string())
    } else {
        None
    }
}

fn is_ipv4(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        if part.is_empty() || part.len() > 3 {
            return false;
        }
        if part.len() > 1 && part.starts_with('0') {
            return false;
        }
        part.parse::<u16>().is_ok_and(|number| number <= 255)
    })
}

fn is_ipv6_bounded(value: &str) -> bool {
    value.contains(':')
        && (2..=45).contains(&value.len())
        && value
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() || matches!(ch, ':' | '.'))
}

pub fn valid_matching_ip_address(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    if is_ipv4(text) || is_ipv6_bounded(text) {
        Some(text.to_string())
    } else {
        None
    }
}
