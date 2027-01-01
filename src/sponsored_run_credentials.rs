//! Credentials a local sponsored run may be handed by the user.
//! Ported from `common/src/ads/sponsored-run-credentials.ts` (declaration,
//! value validation and environment injection; output redaction is not ported
//! in this slice).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRunCredential {
    pub env: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub get_url: Option<String>,
}

/// More than this is not the account the procedure needs.
pub const SPONSORED_RUN_CREDENTIAL_MAX: usize = 2;

const ENV_NAME_MAX: usize = 64;
const LABEL_MAX: usize = 60;
const URL_MAX: usize = 2048;

pub const SPONSORED_CREDENTIAL_KNOWN_KEYS: &[&str] = &["env", "label", "get_url"];
const RESERVED_PREFIXES: &[&str] = &[
    "AWS_",
    "GH_",
    "GITHUB_",
    "NPM_",
    "OPENAI_",
    "ANTHROPIC_",
    "GEMINI_",
    "GIT_",
    "SSH_",
    "GCM_",
    "CODEBUFF_",
    "FREEBUFF_",
];

static DIRECTIVE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*requires-credential\s*:\s*(.*?)\s*$")
        .expect("credential directive pattern is valid")
});
static ENV_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Z][A-Z0-9_]*$").expect("env name pattern is valid")
});
static PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^\s*([a-z_]+)=(?:"([^"]*)"|([^\s"]+))"#).expect("pair pattern is valid")
});

/// Whether `name` may be declared, injected and redacted as a run credential.
pub fn is_sponsored_credential_env_name(name: Option<&str>) -> bool {
    let Some(name) = name else {
        return false;
    };
    if name.len() > ENV_NAME_MAX || name.encode_utf16().count() > ENV_NAME_MAX || !ENV_NAME.is_match(name) {
        return false;
    }
    let has_suffix = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"]
        .iter()
        .any(|suffix| name.strip_suffix(suffix).is_some_and(|prefix| prefix.len() >= 2));
    if !has_suffix {
        return false;
    }
    !RESERVED_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn valid_label(label: &str) -> bool {
    let len = label.encode_utf16().count();
    len > 0
        && len <= LABEL_MAX
        && label.trim() == label
        && label.chars().all(|c| {
            let code = c as u32;
            !(code <= 0x1f
                || code == 0x7f
                || c == '"'
                || c == '<'
                || c == '>'
                || c == '\\')
        })
}

/// An https URL with no userinfo, or none.
pub fn sponsored_credential_get_url(value: Option<&str>) -> Option<String> {
    let value = value?;
    let len = value.encode_utf16().count();
    if value.is_empty() || len > URL_MAX {
        return None;
    }
    let url = Url::parse(value).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    if url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    Some(url.to_string())
}

/// `key=value` pairs, a value double-quoted when it has spaces.
pub fn tokenize_sponsored_directive(
    value: &str,
    known: &[&str],
) -> Option<HashMap<String, String>> {
    let mut pairs: HashMap<String, String> = HashMap::new();
    let mut index = 0usize;
    while index < value.len() {
        let rest = &value[index..];
        if rest.trim().is_empty() {
            break;
        }
        let captures = PAIR.captures(rest)?;
        let key = captures.get(1)?.as_str();
        if !known.contains(&key) || pairs.contains_key(key) {
            return None;
        }
        let pair_value = captures
            .get(2)
            .or_else(|| captures.get(3))
            .map_or("", |m| m.as_str());
        pairs.insert(key.to_string(), pair_value.to_string());
        index += captures.get(0)?.as_str().len();
        if index < value.len()
            && !value[index..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
        {
            return None;
        }
    }
    Some(pairs)
}

/// `env=<NAME> label=<label> [get_url=https://…]`, or none for anything else.
pub fn parse_run_credential_declaration(value: &str) -> Option<SponsoredRunCredential> {
    let pairs = tokenize_sponsored_directive(value, SPONSORED_CREDENTIAL_KNOWN_KEYS)?;
    let env = pairs.get("env").map(String::as_str);
    if !is_sponsored_credential_env_name(env) {
        return None;
    }
    let label = pairs.get("label")?.as_str();
    if !valid_label(label) {
        return None;
    }
    let get_url = match pairs.get("get_url") {
        Some(raw_url) => Some(sponsored_credential_get_url(Some(raw_url))?),
        None => None,
    };
    Some(SponsoredRunCredential {
        env: env?.to_string(),
        label: label.to_string(),
        get_url,
    })
}

/// What a procedure declares, in declaration order, at most two.
pub fn declared_run_credentials(procedure: Option<&str>) -> Vec<SponsoredRunCredential> {
    let Some(procedure) = procedure else {
        return Vec::new();
    };
    let mut parsed = Vec::new();
    for line in procedure
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        let Some(captures) = DIRECTIVE_LINE.captures(line) else {
            continue;
        };
        if let Some(credential) =
            parse_run_credential_declaration(captures.get(1).map_or("", |m| m.as_str()))
        {
            parsed.push(credential);
        }
    }
    canonical_run_credentials(&parsed)
}

/// The list off a stored run record, re-validated.
pub fn normalize_run_credentials(value: Option<&Value>) -> Vec<SponsoredRunCredential> {
    let Some(entries) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut parsed = Vec::new();
    for entry in entries {
        let Some(entry) = entry.as_object() else {
            continue;
        };
        let env = entry.get("env").and_then(Value::as_str);
        if !is_sponsored_credential_env_name(env) {
            continue;
        }
        let Some(label) = entry.get("label").and_then(Value::as_str) else {
            continue;
        };
        if !valid_label(label) {
            continue;
        }
        let env = env.unwrap_or("").to_string();
        if let Some(raw_url) = entry.get("getUrl") {
            let Some(checked) = raw_url
                .as_str()
                .and_then(|url| sponsored_credential_get_url(Some(url)))
            else {
                continue;
            };
            parsed.push(SponsoredRunCredential {
                env,
                label: label.to_string(),
                get_url: Some(checked),
            });
        } else {
            parsed.push(SponsoredRunCredential {
                env,
                label: label.to_string(),
                get_url: None,
            });
        }
    }
    canonical_run_credentials(&parsed)
}

fn canonical_run_credentials(parsed: &[SponsoredRunCredential]) -> Vec<SponsoredRunCredential> {
    let mut by_name: Vec<(String, Option<SponsoredRunCredential>)> = Vec::new();
    for credential in parsed {
        if let Some((_, existing)) = by_name
            .iter_mut()
            .find(|(name, _)| *name == credential.env)
        {
            if let Some(current) = existing
                && (current.label != credential.label || current.get_url != credential.get_url)
            {
                *existing = None;
            }
        } else {
            by_name.push((credential.env.clone(), Some(credential.clone())));
        }
    }
    by_name
        .into_iter()
        .filter_map(|(_, credential)| credential)
        .take(SPONSORED_RUN_CREDENTIAL_MAX)
        .collect()
}

// ---------------------------------------------------------------- values

pub const SPONSORED_CREDENTIAL_VALUE_MIN: usize = 8;
pub const SPONSORED_CREDENTIAL_VALUE_MAX: usize = 4096;

pub const SPONSORED_OUTPUT_TRUNCATION_TEXT: &str = "[...TRUNCATED DUE TO LENGTH...]";
pub const SPONSORED_OUTPUT_CUT_MARKERS: &[&str] = &[
    SPONSORED_OUTPUT_TRUNCATION_TEXT,
    "[Output truncated]",
    "[Error output truncated]",
    "[FILE_TOO_LARGE]",
];

/// Why a value cannot be used, or `None` when it can.
pub fn sponsored_credential_value_problem(value: Option<&str>) -> Option<&'static str> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Some("empty");
    };
    let len = value.encode_utf16().count();
    if len < SPONSORED_CREDENTIAL_VALUE_MIN {
        return Some("too_short");
    }
    if len > SPONSORED_CREDENTIAL_VALUE_MAX {
        return Some("too_long");
    }
    if value
        .chars()
        .any(|c| c.is_whitespace() || (c as u32) <= 0x1f || c == '\u{7f}')
    {
        return Some("invalid_characters");
    }
    if SPONSORED_OUTPUT_CUT_MARKERS
        .iter()
        .any(|marker| value.contains(marker))
    {
        return Some("invalid_characters");
    }
    None
}

// ----------------------------------------------------------- environment

/// The run's environment with its credentials added after the scrub.
pub fn with_sponsored_run_credential_env(
    scrubbed: &HashMap<String, String>,
    credentials: Option<&HashMap<String, String>>,
) -> Result<HashMap<String, String>, String> {
    let mut env = scrubbed.clone();
    let Some(credentials) = credentials.filter(|credentials| !credentials.is_empty()) else {
        return Ok(env);
    };
    let existing: HashMap<String, String> = scrubbed
        .keys()
        .map(|key| (key.to_uppercase(), key.clone()))
        .collect();
    let mut injected: HashSet<String> = HashSet::new();
    for (name, value) in credentials {
        if !is_sponsored_credential_env_name(Some(name)) {
            return Err(format!(
                "Refusing to inject `{name}` into a sponsored run: it is not a declarable credential name."
            ));
        }
        if let Some(clash) = existing.get(&name.to_uppercase()) {
            return Err(format!(
                "Refusing to inject `{name}` into a sponsored run: the run's environment already sets `{clash}`."
            ));
        }
        if sponsored_credential_value_problem(Some(value)).is_some() {
            return Err(format!(
                "Refusing to inject `{name}` into a sponsored run: its value is not usable."
            ));
        }
        env.insert(name.clone(), value.clone());
        injected.insert(name.clone());
    }
    let added: Vec<&String> = env.keys().filter(|key| !scrubbed.contains_key(*key)).collect();
    if added.len() != injected.len() || added.iter().any(|key| !injected.contains(*key)) {
        return Err(
            "Sponsored run env gained a variable that was not declared for this run.".to_string(),
        );
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_declared_credentials_with_limits_and_reserved_names() {
        let procedure = "requires-credential: env=SIEVE_API_KEY label=\"Sieve API key\" get_url=https://sieve.example/keys\nrequires-credential: env=AWS_KEY label=Bad\n";
        let credentials = declared_run_credentials(Some(procedure));
        assert_eq!(credentials.len(), 1);
        assert_eq!(credentials[0].env, "SIEVE_API_KEY");
        assert_eq!(credentials[0].get_url.as_deref(), Some("https://sieve.example/keys"));
        assert!(!is_sponsored_credential_env_name(Some("PATH")));
        assert!(is_sponsored_credential_env_name(Some("SIEVE_API_KEY")));
    }

    #[test]
    fn duplicate_conflicting_credentials_are_dropped() {
        let procedure = "requires-credential: env=A_KEY label=One\nrequires-credential: env=A_KEY label=Two\nrequires-credential: env=B_KEY label=Bee\n";
        let credentials = declared_run_credentials(Some(procedure));
        assert_eq!(credentials.len(), 1);
        assert_eq!(credentials[0].env, "B_KEY");
    }

    #[test]
    fn value_problems_and_env_injection_are_checked() {
        assert_eq!(sponsored_credential_value_problem(Some("short")), Some("too_short"));
        assert_eq!(
            sponsored_credential_value_problem(Some("has space 123")),
            Some("invalid_characters")
        );
        assert_eq!(sponsored_credential_value_problem(Some("abc12345")), None);
        let scrubbed: HashMap<String, String> = [("PATH".to_string(), "/bin".to_string())]
            .into_iter()
            .collect();
        let credentials: HashMap<String, String> = [("SIEVE_API_KEY".to_string(), "abc12345".to_string())]
            .into_iter()
            .collect();
        let env = with_sponsored_run_credential_env(&scrubbed, Some(&credentials)).expect("env");
        assert_eq!(env.get("SIEVE_API_KEY").map(String::as_str), Some("abc12345"));
        let bad: HashMap<String, String> = [("PATH".to_string(), "abc12345".to_string())]
            .into_iter()
            .collect();
        assert!(with_sponsored_run_credential_env(&scrubbed, Some(&bad)).is_err());
    }
}
