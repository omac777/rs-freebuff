//! Native client platform and version metadata.
//! Ported from `common/src/util/client-platform.ts`.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

pub const FREEBUFF_APP_VERSION_HEADER: &str = "x-freebuff-app-version";

pub fn mobile_client_platform(value: Option<&Value>) -> Option<&'static str> {
    match value.and_then(Value::as_str) {
        Some("ios") => Some("ios"),
        Some("android") => Some("android"),
        _ => None,
    }
}

pub fn workspace_client_platform(value: Option<&Value>) -> Option<&'static str> {
    match value.and_then(Value::as_str) {
        Some("desktop") => Some("desktop"),
        _ => mobile_client_platform(value),
    }
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("valid client platform regex"))
}

pub fn phone_user_agent(user_agent: Option<&str>) -> bool {
    static CF: OnceLock<Regex> = OnceLock::new();
    static OKHTTP: OnceLock<Regex> = OnceLock::new();
    static APPLE: OnceLock<Regex> = OnceLock::new();
    static ANDROID: OnceLock<Regex> = OnceLock::new();
    let Some(user_agent) = user_agent else {
        return false;
    };
    regex(&CF, r"\bCFNetwork\/").is_match(user_agent)
        || regex(&OKHTTP, r"(?i)^okhttp\/").is_match(user_agent)
        || regex(&APPLE, r"\b(iPhone|iPod)\b").is_match(user_agent)
        || regex(&ANDROID, r"\bAndroid\b.*\bMobile\b").is_match(user_agent)
}

pub fn native_app_platform(fingerprint_id: Option<&str>) -> Option<&'static str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let fingerprint_id = fingerprint_id?;
    let captures = regex(&RE, r"^freebuff-(ios|android)-").captures(fingerprint_id)?;
    match captures.get(1)?.as_str() {
        "ios" => Some("ios"),
        "android" => Some("android"),
        _ => None,
    }
}

fn url_session_agent() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    regex(&RE, r"^Freebuff\/([0-9][0-9.]{0,19}) CFNetwork\/")
}

pub fn native_app_user_agent_platform(user_agent: Option<&str>) -> Option<&'static str> {
    static OK: OnceLock<Regex> = OnceLock::new();
    let agent = user_agent.map(str::trim).unwrap_or("");
    if regex(&OK, r"^okhttp\/").is_match(agent) {
        return Some("android");
    }
    if url_session_agent().is_match(agent) {
        return Some("ios");
    }
    None
}

pub fn message_sent_surface<'a>(surface: &'a str, platform: Option<&Value>) -> &'a str {
    mobile_client_platform(platform).unwrap_or(surface)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MobileAppVersion {
    pub app_version: Option<String>,
    pub app_build: Option<String>,
}

pub fn mobile_app_version(
    app_version_header: Option<&str>,
    user_agent: Option<&str>,
) -> MobileAppVersion {
    static HEADER: OnceLock<Regex> = OnceLock::new();
    static APP_AGENT: OnceLock<Regex> = OnceLock::new();
    if let Some(header) = app_version_header.map(str::trim)
        && let Some(captures) = regex(
            &HEADER,
            r"^([0-9A-Za-z.+_-]{1,40})(?: \(([0-9A-Za-z.]{1,20})\))?$",
        )
        .captures(header)
    {
        return MobileAppVersion {
            app_version: captures.get(1).map(|m| m.as_str().to_string()),
            app_build: captures.get(2).map(|m| m.as_str().to_string()),
        };
    }
    let agent = user_agent.map(str::trim).unwrap_or("");
    if let Some(captures) = regex(
        &APP_AGENT,
        r"^Freebuff (?:iOS|Android) ([0-9A-Za-z.+_-]{1,40}) \(([0-9A-Za-z.]{1,20})\)",
    )
    .captures(agent)
    {
        return MobileAppVersion {
            app_version: captures.get(1).map(|m| m.as_str().to_string()),
            app_build: captures.get(2).map(|m| m.as_str().to_string()),
        };
    }
    if let Some(captures) = url_session_agent().captures(agent) {
        return MobileAppVersion {
            app_version: None,
            app_build: captures.get(1).map(|m| m.as_str().to_string()),
        };
    }
    MobileAppVersion::default()
}
