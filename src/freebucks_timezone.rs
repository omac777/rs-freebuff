//! Freebucks timezone scheduling preference helpers.
//!
//! Port of `common/src/util/freebucks-timezone.ts`.

use std::collections::BTreeMap;

pub const FREEBUCKS_TIMEZONE_HEADER: &str = "x-fb-timezone";

const UTC_ZONES: &[&str] = &[
    "UTC",
    "UCT",
    "GMT",
    "GMT0",
    "Greenwich",
    "Universal",
    "Zulu",
    "Etc/UTC",
    "Etc/UCT",
    "Etc/GMT",
    "Etc/GMT0",
    "Etc/GMT+0",
    "Etc/GMT-0",
    "Etc/Greenwich",
    "Etc/Universal",
    "Etc/Zulu",
];

fn is_utc_zone(zone: &str) -> bool {
    UTC_ZONES.contains(&zone)
}

fn is_etc_offset_zone(zone: &str) -> bool {
    let Some(rest) = zone.strip_prefix("Etc/GMT") else {
        return false;
    };
    let rest = rest
        .strip_prefix('+')
        .or_else(|| rest.strip_prefix('-'))
        .unwrap_or(rest);
    !rest.is_empty() && rest.len() <= 2 && rest.chars().all(|ch| ch.is_ascii_digit())
        && zone.contains(['+', '-'])
}

pub fn is_non_geographic_freebucks_time_zone(zone: &str) -> bool {
    is_utc_zone(zone) || zone.starts_with("Etc/")
}

/// Shape validation for a zone name. The TS uses Intl to resolve aliases; a
/// valid IANA name is kept as trimmed input.
pub fn normalize_freebucks_time_zone(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.len() > 100 {
        return None;
    }
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let valid = trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '_' | '-' | '+'));
    if !valid {
        return None;
    }
    Some(trimmed.to_string())
}

#[derive(Debug, Clone, Default)]
pub struct FreebucksTimeZoneRuntime {
    pub zone: Option<String>,
    pub platform: Option<String>,
    pub env: BTreeMap<String, String>,
}

fn is_remote_host(env: &BTreeMap<String, String>) -> bool {
    [
        "SSH_CONNECTION",
        "SSH_CLIENT",
        "SSH_TTY",
        "CODESPACES",
        "REMOTE_CONTAINERS",
        "GITPOD_WORKSPACE_ID",
    ]
    .iter()
    .any(|key| env.contains_key(*key))
        || env.get("container").is_some_and(|value| !value.is_empty())
}

pub fn freebucks_device_time_zone(runtime: &FreebucksTimeZoneRuntime) -> Option<String> {
    let zone = runtime.zone.as_deref().map(str::trim)?;
    if zone.is_empty() || zone == "Etc/Unknown" {
        return None;
    }
    let env = &runtime.env;
    if is_utc_zone(zone) {
        let tz_set = env.contains_key("TZ");
        let tz = env
            .get("TZ")
            .map(|value| value.trim().trim_start_matches(':'))
            .unwrap_or("");
        if tz_set && !is_utc_zone(tz) {
            return None;
        }
        if is_remote_host(env) {
            return None;
        }
    }
    if runtime.platform.as_deref() == Some("win32") && is_etc_offset_zone(zone) {
        return None;
    }
    Some(zone.to_string())
}

pub fn freebucks_time_zone_headers(
    runtime: &FreebucksTimeZoneRuntime,
) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    if let Some(zone) = freebucks_device_time_zone(runtime) {
        headers.insert(FREEBUCKS_TIMEZONE_HEADER.to_string(), zone);
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_zone_filters_unknown_remote_and_bad_tz() {
        let mut runtime = FreebucksTimeZoneRuntime {
            zone: Some("Europe/Berlin".into()),
            ..Default::default()
        };
        assert_eq!(
            freebucks_device_time_zone(&runtime).as_deref(),
            Some("Europe/Berlin")
        );
        runtime.zone = Some("Etc/Unknown".into());
        assert_eq!(freebucks_device_time_zone(&runtime), None);
        runtime.zone = Some("UTC".into());
        runtime.env.insert("TZ".into(), "GMT-1".into());
        assert_eq!(freebucks_device_time_zone(&runtime), None);
        runtime.env.clear();
        runtime.platform = Some("win32".into());
        runtime.zone = Some("Etc/GMT-1".into());
        assert_eq!(freebucks_device_time_zone(&runtime), None);
    }

    #[test]
    fn headers_and_normalize() {
        let runtime = FreebucksTimeZoneRuntime {
            zone: Some("Asia/Tokyo".into()),
            ..Default::default()
        };
        assert_eq!(
            freebucks_time_zone_headers(&runtime)
                .get(FREEBUCKS_TIMEZONE_HEADER)
                .map(String::as_str),
            Some("Asia/Tokyo")
        );
        assert_eq!(
            normalize_freebucks_time_zone(Some(" Asia/Tokyo ")),
            Some("Asia/Tokyo".to_string())
        );
        assert_eq!(normalize_freebucks_time_zone(Some("bad zone")), None);
        assert_eq!(normalize_freebucks_time_zone(Some("")), None);
        assert!(is_non_geographic_freebucks_time_zone("Etc/UTC"));
    }
}
