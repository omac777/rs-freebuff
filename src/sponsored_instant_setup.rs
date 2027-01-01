//! Instant setup and pre-filled sign-up links.
//! Ported from `common/src/ads/sponsored-instant-setup.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::sponsored_run_credentials::{
    declared_run_credentials, is_sponsored_credential_env_name, sponsored_credential_get_url,
    sponsored_credential_value_problem, tokenize_sponsored_directive,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredInstantSetup {
    pub env: String,
    pub endpoint: String,
}

static DIRECTIVE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*instant-setup\s*:\s*(.*?)\s*$")
        .expect("instant setup directive pattern is valid")
});
static EMAIL_SHAPE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^[^\s@<>"']{1,64}@[^\s@<>"']{1,190}$"#)
        .expect("email shape pattern is valid")
});

const KNOWN_KEYS: &[&str] = &["env", "endpoint"];

pub const INSTANT_SETUP_ASSERTION_TYPE: &str = "freebuff-instant-setup+jwt";
pub const INSTANT_SETUP_ASSERTION_TTL_SECONDS: u64 = 300;
pub const INSTANT_SETUP_REQUEST_TIMEOUT_MS: u64 = 15_000;
pub const INSTANT_SETUP_RESPONSE_MAX_BYTES: usize = 16 * 1024;

/// `env=<NAME> endpoint=https://…`, or none for anything else.
pub fn parse_instant_setup_declaration(value: &str) -> Option<SponsoredInstantSetup> {
    let pairs = tokenize_sponsored_directive(value, KNOWN_KEYS)?;
    let env = pairs.get("env").map(String::as_str);
    let raw_endpoint = pairs.get("endpoint")?;
    if !is_sponsored_credential_env_name(env) || raw_endpoint.chars().any(char::is_whitespace) {
        return None;
    }
    let endpoint = sponsored_credential_get_url(Some(raw_endpoint))?;
    if raw_endpoint.contains('#') {
        return None;
    }
    if Url::parse(&endpoint)
        .ok()
        .and_then(|url| url.fragment().map(|fragment| !fragment.is_empty()))
        .unwrap_or(false)
    {
        return None;
    }
    let lower = raw_endpoint.to_lowercase();
    if raw_endpoint.contains('{')
        || raw_endpoint.contains('}')
        || lower.contains("%7b")
        || lower.contains("%7d")
    {
        return None;
    }
    Some(SponsoredInstantSetup {
        env: env?.to_string(),
        endpoint,
    })
}

/// True when `line` is a syntactically valid `instant-setup:` directive line.
pub fn is_instant_setup_directive_line(line: &str) -> bool {
    DIRECTIVE_LINE
        .captures(line)
        .and_then(|captures| captures.get(1))
        .is_some_and(|value| parse_instant_setup_declaration(value.as_str()).is_some())
}

/// True when `procedure` contains any line starting with the directive.
pub fn procedure_has_instant_setup_line(procedure: Option<&str>) -> bool {
    let Some(procedure) = procedure else {
        return false;
    };
    procedure
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .any(|line| DIRECTIVE_LINE.is_match(line))
}

/// The procedure's instant setup, or none.
pub fn declared_instant_setup(procedure: Option<&str>) -> Option<SponsoredInstantSetup> {
    let procedure = procedure?;
    let values: Vec<&str> = procedure
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter_map(|line| {
            DIRECTIVE_LINE
                .captures(line)
                .and_then(|captures| captures.get(1))
                .map(|value| value.as_str())
        })
        .collect();
    if values.len() != 1 {
        return None;
    }
    let setup = parse_instant_setup_declaration(values[0])?;
    let credentials = declared_run_credentials(Some(procedure));
    if credentials.len() != 1 || credentials[0].env != setup.env {
        return None;
    }
    Some(setup)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstantSetupKey {
    pub api_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
}

const SCOPE_MAX: usize = 200;
const EXPIRES_MAX_SECONDS: i64 = 365 * 24 * 60 * 60;

/// The advertiser's `200` body, validated, or none.
pub fn parse_instant_setup_response(body: Option<&Value>) -> Option<InstantSetupKey> {
    let body = body?;
    let record = body.as_object()?;
    let api_key = record.get("api_key")?.as_str()?.trim();
    if sponsored_credential_value_problem(Some(api_key)).is_some() {
        return None;
    }
    let scope = match record.get("scope") {
        Some(Value::Null) | None => None,
        Some(value) => {
            let scope = value.as_str()?;
            if scope.encode_utf16().count() > SCOPE_MAX
                || scope
                    .chars()
                    .any(|c| (c as u32) <= 0x1f || c == '\u{7f}')
            {
                return None;
            }
            Some(scope.to_string())
        }
    };
    let expires_in_seconds = match record.get("expires_in") {
        Some(Value::Null) | None => None,
        Some(value) => {
            let number = value.as_f64()?;
            if !number.is_finite()
                || number.fract() != 0.0
                || number <= 0.0
                || number > EXPIRES_MAX_SECONDS as f64
            {
                return None;
            }
            Some(number as i64)
        }
    };
    let account = match record.get("account") {
        Some(Value::Null) | None => None,
        Some(value) => {
            let account = value.as_str()?;
            if account != "created" && account != "existing" {
                return None;
            }
            Some(account.to_string())
        }
    };
    Some(InstantSetupKey {
        api_key: api_key.to_string(),
        scope,
        expires_in_seconds,
        account,
    })
}

pub const SIGNUP_EMAIL_PLACEHOLDER: &str = "{email}";

fn is_email_slot_value(value: &str) -> bool {
    let lower = value.to_lowercase();
    lower == "{email}" || lower == "%7bemail%7d"
}

/// Whether a sign-up URL offers an `{email}` query slot.
pub fn signup_url_has_email_slot(url: Option<&str>) -> bool {
    let Some(url) = url.filter(|url| !url.is_empty()) else {
        return false;
    };
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed
        .query_pairs()
        .any(|(_, value)| is_email_slot_value(&value))
}

fn remove_query_param(url: &mut Url, name: &str) {
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != name)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !pairs.is_empty() {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(&key, &value);
        }
    }
}

fn set_query_param(url: &mut Url, name: &str, value: &str) {
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| key != name)
        .map(|(key, val)| (key.into_owned(), val.into_owned()))
        .collect();
    url.set_query(None);
    let mut query = url.query_pairs_mut();
    for (key, val) in pairs {
        query.append_pair(&key, &val);
    }
    query.append_pair(name, value);
}

/// The sign-up URL with its `{email}` slot filled, or with that parameter removed.
pub fn signup_url_with_email(url: &str, email: Option<&str>) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let slotted: Vec<String> = parsed
        .query_pairs()
        .filter(|(_, value)| is_email_slot_value(value))
        .map(|(name, _)| name.into_owned())
        .collect();
    let mut outside = parsed.clone();
    for name in &slotted {
        remove_query_param(&mut outside, name);
    }
    let outside_text = outside.to_string();
    let lower = outside_text.to_lowercase();
    if lower.contains("{email}") || lower.contains("%7bemail%7d") {
        return None;
    }
    if slotted.is_empty() {
        return Some(parsed.to_string());
    }
    let usable = email.filter(|email| EMAIL_SHAPE.is_match(email));
    let Some(usable) = usable else {
        return Some(outside_text);
    };
    let mut result = parsed;
    let mut seen: Vec<&str> = Vec::new();
    for name in &slotted {
        if seen.contains(&name.as_str()) {
            continue;
        }
        seen.push(name.as_str());
        set_query_param(&mut result, name, usable);
    }
    Some(result.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn declares_instant_setup_only_with_one_matching_credential() {
        let procedure = "requires-credential: env=SIEVE_API_KEY label=\"Sieve API key\"\ninstant-setup: env=SIEVE_API_KEY endpoint=https://api.sieve.example/freebuff/instant-setup\n";
        let setup = declared_instant_setup(Some(procedure)).expect("setup");
        assert_eq!(setup.env, "SIEVE_API_KEY");
        assert!(procedure_has_instant_setup_line(Some(procedure)));
        assert!(is_instant_setup_directive_line(
            "instant-setup: env=SIEVE_API_KEY endpoint=https://api.example/x"
        ));
        assert!(declared_instant_setup(Some("instant-setup: env=BAD endpoint=https://x")).is_none());
    }

    #[test]
    fn validates_response_and_handles_email_slots() {
        let response = json!({"api_key": "abc12345", "scope": "read", "expires_in": 3600, "account": "created"});
        let key = parse_instant_setup_response(Some(&response)).expect("key");
        assert_eq!(key.account.as_deref(), Some("created"));
        assert!(parse_instant_setup_response(Some(&json!({"api_key": "short"}))).is_none());
        let filled = signup_url_with_email(
            "https://example.com/signup?email={email}&bfcid=bfc_1.a.b",
            Some("me@example.com"),
        )
        .expect("filled");
        assert!(filled.contains("email=me%40example.com"));
        let removed = signup_url_with_email(
            "https://example.com/signup?email={email}&bfcid=bfc_1.a.b",
            None,
        )
        .expect("removed");
        assert!(!removed.contains("email="));
    }
}
