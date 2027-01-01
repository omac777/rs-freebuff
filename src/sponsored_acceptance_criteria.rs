//! Versioned acceptance-criteria contract for sponsored (agentic) ads (COD-597).
//! Ported from `common/src/ads/sponsored-acceptance-criteria.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const ACCEPTANCE_CRITERIA_CONTRACT_VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AcceptanceCriteriaPhase {
    CodeReady,
    LiveSetup,
}

impl AcceptanceCriteriaPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodeReady => "code-ready",
            Self::LiveSetup => "live-setup",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "code-ready" => Some(Self::CodeReady),
            "live-setup" => Some(Self::LiveSetup),
            _ => None,
        }
    }
}

pub const ACCEPTANCE_CRITERIA_PHASES: [&str; 2] = ["code-ready", "live-setup"];

pub const ACCEPTANCE_EVIDENCE_METHODS: [&str; 7] = [
    "committed_diff",
    "committed_artifact",
    "legacy_outcome",
    "configuration",
    "controlled_test",
    "live_probe",
    "partner_evidence",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AcceptanceEvidenceMethod {
    CommittedDiff,
    CommittedArtifact,
    LegacyOutcome,
    Configuration,
    ControlledTest,
    LiveProbe,
    PartnerEvidence,
}

impl AcceptanceEvidenceMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CommittedDiff => "committed_diff",
            Self::CommittedArtifact => "committed_artifact",
            Self::LegacyOutcome => "legacy_outcome",
            Self::Configuration => "configuration",
            Self::ControlledTest => "controlled_test",
            Self::LiveProbe => "live_probe",
            Self::PartnerEvidence => "partner_evidence",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "committed_diff" => Some(Self::CommittedDiff),
            "committed_artifact" => Some(Self::CommittedArtifact),
            "legacy_outcome" => Some(Self::LegacyOutcome),
            "configuration" => Some(Self::Configuration),
            "controlled_test" => Some(Self::ControlledTest),
            "live_probe" => Some(Self::LiveProbe),
            "partner_evidence" => Some(Self::PartnerEvidence),
            _ => None,
        }
    }
}

pub const ACCEPTANCE_CHECK_KINDS: [&str; 7] = [
    "path_added",
    "content_added",
    "legacy_outcome",
    "config_key_declared",
    "live_auth",
    "partner_event",
    "unsupported",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcceptanceCriterionCheck {
    PathAdded {
        path_pattern: String,
    },
    ContentAdded {
        path_pattern: String,
        pattern: String,
    },
    LegacyOutcome {
        outcome: String,
    },
    ConfigKeyDeclared {
        path_pattern: String,
        key_pattern: String,
    },
    LiveAuth {
        probe_id: String,
    },
    PartnerEvent {
        event_type: String,
    },
    Unsupported {
        reason: Option<String>,
    },
}

impl AcceptanceCriterionCheck {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::PathAdded { .. } => "path_added",
            Self::ContentAdded { .. } => "content_added",
            Self::LegacyOutcome { .. } => "legacy_outcome",
            Self::ConfigKeyDeclared { .. } => "config_key_declared",
            Self::LiveAuth { .. } => "live_auth",
            Self::PartnerEvent { .. } => "partner_event",
            Self::Unsupported { .. } => "unsupported",
        }
    }
}

impl Serialize for AcceptanceCriterionCheck {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("kind", self.kind())?;
        match self {
            Self::PathAdded { path_pattern } => {
                map.serialize_entry("pathPattern", path_pattern)?;
            }
            Self::ContentAdded {
                path_pattern,
                pattern,
            } => {
                map.serialize_entry("pathPattern", path_pattern)?;
                map.serialize_entry("pattern", pattern)?;
            }
            Self::LegacyOutcome { outcome } => {
                map.serialize_entry("outcome", outcome)?;
            }
            Self::ConfigKeyDeclared {
                path_pattern,
                key_pattern,
            } => {
                map.serialize_entry("pathPattern", path_pattern)?;
                map.serialize_entry("keyPattern", key_pattern)?;
            }
            Self::LiveAuth { probe_id } => {
                map.serialize_entry("probeId", probe_id)?;
            }
            Self::PartnerEvent { event_type } => {
                map.serialize_entry("eventType", event_type)?;
            }
            Self::Unsupported { reason } => {
                if let Some(reason) = reason {
                    map.serialize_entry("reason", reason)?;
                }
            }
        }
        map.end()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptanceCriterion {
    pub id: String,
    pub title: String,
    pub expected: String,
    pub required: bool,
    pub phase: AcceptanceCriteriaPhase,
    pub evidence_method: AcceptanceEvidenceMethod,
    pub check: AcceptanceCriterionCheck,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptanceCriteriaContract {
    pub version: u8,
    pub criteria: Vec<AcceptanceCriterion>,
}

pub const MAX_ACCEPTANCE_CRITERIA: usize = 16;
pub const MAX_CRITERION_ID_CHARS: usize = 64;
pub const MAX_CRITERION_TITLE_CHARS: usize = 120;
pub const MAX_CRITERION_EXPECTED_CHARS: usize = 400;
pub const MAX_CRITERION_PATTERN_CHARS: usize = 200;

static CRITERION_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z][a-z0-9_-]{0,63}$").expect("criterion id pattern valid")
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptanceCriteriaParseError {
    pub path: String,
    pub message: String,
}

pub type AcceptanceCriteriaParseResult =
    Result<AcceptanceCriteriaContract, Vec<AcceptanceCriteriaParseError>>;

fn error(path: impl Into<String>, message: impl Into<String>) -> AcceptanceCriteriaParseError {
    AcceptanceCriteriaParseError {
        path: path.into(),
        message: message.into(),
    }
}

fn js_is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{000b}'
            | '\u{000c}'
            | '\r'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(js_is_whitespace)
}

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn slice_utf16(value: &str, max: usize) -> String {
    let units: Vec<u16> = value.encode_utf16().take(max).collect();
    String::from_utf16_lossy(&units)
}

fn is_record(value: &Value) -> Option<&serde_json::Map<String, Value>> {
    value.as_object()
}

fn method_for_check(kind: &str) -> &'static str {
    match kind {
        "path_added" | "content_added" => "committed_diff",
        "legacy_outcome" => "legacy_outcome",
        "config_key_declared" => "configuration",
        "live_auth" => "live_probe",
        "partner_event" => "partner_evidence",
        _ => "controlled_test",
    }
}

fn parse_check(
    value: Option<&Value>,
    path: &str,
    errors: &mut Vec<AcceptanceCriteriaParseError>,
) -> Option<AcceptanceCriterionCheck> {
    let Some(record) = value.and_then(is_record) else {
        errors.push(error(path, "Each criterion needs a check kind."));
        return None;
    };
    let Some(kind) = record.get("kind").and_then(Value::as_str) else {
        errors.push(error(path, "Each criterion needs a check kind."));
        return None;
    };
    let text = |key: &str| -> String {
        record
            .get(key)
            .and_then(Value::as_str)
            .map(|value| trim_js(value).to_string())
            .unwrap_or_default()
    };
    match kind {
        "path_added" => {
            let path_pattern = text("pathPattern");
            if path_pattern.is_empty() || js_len(&path_pattern) > MAX_CRITERION_PATTERN_CHARS {
                errors.push(error(
                    format!("{path}.pathPattern"),
                    "path_added needs a path pattern.",
                ));
                return None;
            }
            Some(AcceptanceCriterionCheck::PathAdded { path_pattern })
        }
        "content_added" => {
            let path_pattern = text("pathPattern");
            let pattern = text("pattern");
            if path_pattern.is_empty()
                || pattern.is_empty()
                || js_len(&path_pattern) > MAX_CRITERION_PATTERN_CHARS
                || js_len(&pattern) > MAX_CRITERION_PATTERN_CHARS
            {
                errors.push(error(
                    path,
                    "content_added needs a path pattern and a content pattern.",
                ));
                return None;
            }
            Some(AcceptanceCriterionCheck::ContentAdded {
                path_pattern,
                pattern,
            })
        }
        "legacy_outcome" => {
            let outcome = text("outcome");
            if outcome != "api_key_issued" && outcome != "mcp_installed" {
                errors.push(error(
                    format!("{path}.outcome"),
                    "legacy_outcome must be api_key_issued or mcp_installed.",
                ));
                return None;
            }
            Some(AcceptanceCriterionCheck::LegacyOutcome { outcome })
        }
        "config_key_declared" => {
            let path_pattern = text("pathPattern");
            let key_pattern = text("keyPattern");
            if path_pattern.is_empty()
                || key_pattern.is_empty()
                || js_len(&path_pattern) > MAX_CRITERION_PATTERN_CHARS
                || js_len(&key_pattern) > MAX_CRITERION_PATTERN_CHARS
            {
                errors.push(error(
                    path,
                    "config_key_declared needs a path pattern and a key pattern.",
                ));
                return None;
            }
            Some(AcceptanceCriterionCheck::ConfigKeyDeclared {
                path_pattern,
                key_pattern,
            })
        }
        "live_auth" => {
            let probe_id = text("probeId");
            if probe_id.is_empty() || !CRITERION_ID.is_match(&probe_id) {
                errors.push(error(
                    format!("{path}.probeId"),
                    "live_auth needs an approved probe id.",
                ));
                return None;
            }
            Some(AcceptanceCriterionCheck::LiveAuth { probe_id })
        }
        "partner_event" => {
            let event_type = text("eventType");
            if event_type.is_empty() || js_len(&event_type) > MAX_CRITERION_ID_CHARS {
                errors.push(error(
                    format!("{path}.eventType"),
                    "partner_event needs an event type.",
                ));
                return None;
            }
            Some(AcceptanceCriterionCheck::PartnerEvent { event_type })
        }
        "unsupported" => {
            let reason = text("reason");
            Some(AcceptanceCriterionCheck::Unsupported {
                reason: if reason.is_empty() { None } else { Some(reason) },
            })
        }
        other => {
            errors.push(error(
                format!("{path}.kind"),
                format!("Unknown check kind \"{other}\"."),
            ));
            None
        }
    }
}

fn stringify_version(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(number)) => number.to_string(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Parse a campaign- or proposal-stored contract.
pub fn parse_acceptance_criteria_contract(
    value: Option<&Value>,
) -> AcceptanceCriteriaParseResult {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Err(vec![error("", "No acceptance-criteria contract is stored.")]);
    };
    let Some(record) = is_record(value) else {
        return Err(vec![error("", "Acceptance criteria must be an object.")]);
    };
    let mut errors: Vec<AcceptanceCriteriaParseError> = Vec::new();
    let version_ok = record.get("version") == Some(&Value::from(ACCEPTANCE_CRITERIA_CONTRACT_VERSION));
    if !version_ok {
        errors.push(error(
            "version",
            format!(
                "Unsupported contract version {}.",
                stringify_version(record.get("version"))
            ),
        ));
    }
    let Some(criteria_values) = record.get("criteria").and_then(Value::as_array) else {
        errors.push(error("criteria", "Criteria must be an array."));
        return Err(errors);
    };
    if criteria_values.is_empty() {
        errors.push(error(
            "criteria",
            "A new acceptance-criteria contract cannot be empty.",
        ));
    }
    if criteria_values.len() > MAX_ACCEPTANCE_CRITERIA {
        errors.push(error(
            "criteria",
            format!("At most {MAX_ACCEPTANCE_CRITERIA} criteria."),
        ));
    }
    let mut ids: HashSet<String> = HashSet::new();
    let mut criteria: Vec<AcceptanceCriterion> = Vec::new();
    for (index, raw) in criteria_values.iter().enumerate() {
        let path = format!("criteria[{index}]");
        let Some(raw) = is_record(raw) else {
            errors.push(error(&path, "Criterion must be an object."));
            continue;
        };
        let id = raw
            .get("id")
            .and_then(Value::as_str)
            .map(trim_js)
            .unwrap_or("")
            .to_string();
        if !CRITERION_ID.is_match(&id) {
            errors.push(error(
                format!("{path}.id"),
                "Criterion id must be a lowercase slug.",
            ));
        } else if ids.contains(&id) {
            errors.push(error(
                format!("{path}.id"),
                format!("Duplicate criterion id \"{id}\"."),
            ));
        } else {
            ids.insert(id.clone());
        }
        let title = raw
            .get("title")
            .and_then(Value::as_str)
            .map(trim_js)
            .unwrap_or("")
            .to_string();
        if title.is_empty() || js_len(&title) > MAX_CRITERION_TITLE_CHARS {
            errors.push(error(
                format!("{path}.title"),
                "Criterion needs a title.",
            ));
        }
        let expected = raw
            .get("expected")
            .and_then(Value::as_str)
            .map(trim_js)
            .unwrap_or("")
            .to_string();
        if expected.is_empty() || js_len(&expected) > MAX_CRITERION_EXPECTED_CHARS {
            errors.push(error(
                format!("{path}.expected"),
                "Criterion needs a checkable expected result.",
            ));
        }
        let required = raw.get("required").and_then(Value::as_bool);
        if required.is_none() {
            errors.push(error(
                format!("{path}.required"),
                "Criterion required must be true or false.",
            ));
        }
        let phase_value = raw.get("phase").and_then(Value::as_str);
        let phase = phase_value.and_then(AcceptanceCriteriaPhase::parse);
        if phase.is_none() {
            errors.push(error(
                format!("{path}.phase"),
                "Criterion phase must be code-ready or live-setup.",
            ));
        }
        let method_value = raw.get("evidenceMethod").and_then(Value::as_str);
        let method = method_value.and_then(AcceptanceEvidenceMethod::parse);
        if method.is_none() {
            errors.push(error(
                format!("{path}.evidenceMethod"),
                "Criterion evidence method is not supported.",
            ));
        }
        let check = parse_check(raw.get("check"), &format!("{path}.check"), &mut errors);
        if let (Some(check), Some(method)) = (&check, method)
            && method_for_check(check.kind()) != method.as_str()
            && check.kind() != "unsupported"
        {
            errors.push(error(
                format!("{path}.evidenceMethod"),
                format!(
                    "evidenceMethod {} does not match check {}.",
                    method.as_str(),
                    check.kind()
                ),
            ));
        }
        if matches!(check, Some(AcceptanceCriterionCheck::LiveAuth { .. }))
            && phase_value == Some("code-ready")
        {
            errors.push(error(
                format!("{path}.phase"),
                "live_auth criteria belong in the live-setup phase.",
            ));
        }
        if let (Some(check), Some(required), Some(phase), Some(method)) =
            (check, required, phase, method)
            && !id.is_empty()
            && !title.is_empty()
            && !expected.is_empty()
        {
            criteria.push(AcceptanceCriterion {
                id,
                title,
                expected,
                required,
                phase,
                evidence_method: method,
                check,
            });
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(AcceptanceCriteriaContract {
        version: ACCEPTANCE_CRITERIA_CONTRACT_VERSION,
        criteria,
    })
}

const UNSUPPORTED_REVIEW_MESSAGE: &str =
    "We cannot verify this check as written. Name a file, a config key, or say a live connection should succeed.";

pub enum AcceptanceCriteriaReview {
    Legacy,
    Contract(AcceptanceCriteriaContract),
    Invalid(Vec<AcceptanceCriteriaParseError>),
}

fn review_parsed_contract(contract: AcceptanceCriteriaContract) -> AcceptanceCriteriaReview {
    let unsupported: Vec<AcceptanceCriteriaParseError> = contract
        .criteria
        .iter()
        .filter(|criterion| criterion.check.kind() == "unsupported")
        .map(|criterion| {
            let message = match &criterion.check {
                AcceptanceCriterionCheck::Unsupported { reason: Some(reason) } if !reason.is_empty() => {
                    reason.clone()
                }
                _ => format!(
                    "“{}” cannot be verified as written. {UNSUPPORTED_REVIEW_MESSAGE}",
                    criterion.title
                ),
            };
            error(criterion.id.clone(), message)
        })
        .collect();
    if !unsupported.is_empty() {
        return AcceptanceCriteriaReview::Invalid(unsupported);
    }
    AcceptanceCriteriaReview::Contract(contract)
}

/// Review/consent input: absent is the legacy omit; present must parse as a
/// non-empty contract.
pub fn parse_review_acceptance_criteria(value: Option<&Value>) -> AcceptanceCriteriaReview {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return AcceptanceCriteriaReview::Legacy;
    };
    match parse_acceptance_criteria_contract(Some(value)) {
        Err(errors) => AcceptanceCriteriaReview::Invalid(errors),
        Ok(contract) => review_parsed_contract(contract),
    }
}

/// Canonical JSON for hashing — key order is fixed so two equal contracts match.
pub fn canonicalize_acceptance_criteria_contract(contract: &AcceptanceCriteriaContract) -> String {
    let mut criteria = contract.criteria.clone();
    criteria.sort_by(|a, b| a.id.cmp(&b.id));
    let canonical = AcceptanceCriteriaContract {
        version: contract.version,
        criteria,
    };
    serde_json::to_string(&canonical).expect("acceptance criteria serialize")
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn acceptance_criteria_sha256(contract: &AcceptanceCriteriaContract) -> String {
    sha256_hex(&canonicalize_acceptance_criteria_contract(contract))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptanceCriteriaSummary {
    pub id: String,
    pub title: String,
    pub required: bool,
    pub phase: AcceptanceCriteriaPhase,
    pub expected: String,
}

pub fn summarize_acceptance_criteria(
    contract: &AcceptanceCriteriaContract,
) -> Vec<AcceptanceCriteriaSummary> {
    contract
        .criteria
        .iter()
        .map(|criterion| AcceptanceCriteriaSummary {
            id: criterion.id.clone(),
            title: criterion.title.clone(),
            required: criterion.required,
            phase: criterion.phase,
            expected: criterion.expected.clone(),
        })
        .collect()
}

/// Advertiser-authored success checks.
#[derive(Debug, Clone, Default)]
pub struct AdvertiserSuccessCheckDraft {
    pub id: Option<String>,
    pub title: String,
    pub expected: String,
    pub required: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedAdvertiserSuccessCheck {
    pub criterion: AcceptanceCriterion,
    pub supported: bool,
    pub confirmation: String,
    pub feedback: Option<String>,
}

pub const SUGGESTED_ADVERTISER_SUCCESS_CHECKS: [(&str, &str); 3] = [
    ("SDK is installed", ""),
    ("Application uses the SDK", ""),
    ("A test connection succeeds", ""),
];

static FILE_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r###"(?:^|[\s`'"\(])((?:\.?[A-Za-z0-9_.-]+/)+[A-Za-z0-9_.-]+|\.?[A-Za-z0-9_-]+\.(?:ts|tsx|js|jsx|mjs|cjs|json|md|toml|ya?ml|env(?:\.[A-Za-z0-9_]+)?))(?:[\s`'"\),]|$)"###)
        .expect("file path pattern valid")
});
static ENV_KEY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([A-Z][A-Z0-9_]{3,})\b").expect("env key pattern valid")
});
static PACKAGE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(@[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)").expect("package pattern valid")
});
static LIVE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(test connection|connection succeeds|authenticat|logged[- ]?in|live (?:account|session|setup)|account (?:is )?connected|connect(?:ed)? an account)\b")
        .expect("live pattern valid")
});
static ACCOUNT_CREATED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(account created|creates? an account|signed up|sign[- ]up)\b")
        .expect("account created pattern valid")
});
static CONFIG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(\.env(?:\.\w+)?|api[_ -]?key|env(?:ironment)? var|config(?:uration)?(?: key)?)\b")
        .expect("config pattern valid")
});
static INSTALL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(install|installed|added|present|sdk|package|dependenc)\b")
        .expect("install pattern valid")
});
static USES_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(uses|import|require|from |calls?)\b").expect("uses pattern valid")
});

/// A stable slug from a check title, unique within `used`.
pub fn criterion_id_from_title(title: &str, used: &HashSet<String>) -> String {
    let lower = title.to_lowercase();
    let mut base = String::new();
    let mut last_dash = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            base.push(c);
            last_dash = false;
        } else if !last_dash {
            base.push('-');
            last_dash = true;
        }
    }
    let trimmed = base.trim_matches('-');
    let base: String = trimmed.chars().take(48).collect();
    let mut slug = if base.starts_with(|c: char| c.is_ascii_lowercase()) {
        base.clone()
    } else {
        format!("check-{}", if base.is_empty() { "item" } else { &base })
    };
    if !CRITERION_ID.is_match(&slug) {
        slug = "check-item".to_string();
    }
    let mut candidate = slug.clone();
    let mut n = 2usize;
    while used.contains(&candidate) {
        let suffix = format!("-{n}");
        n += 1;
        let keep = 64usize.saturating_sub(suffix.len());
        let prefix: String = slug.chars().take(keep).collect();
        candidate = format!("{prefix}{suffix}");
    }
    candidate
}

fn first_match(text: &str, pattern: &Regex) -> String {
    pattern
        .captures(text)
        .and_then(|captures| captures.get(1))
        .map(|matched| trim_js(matched.as_str()).to_string())
        .unwrap_or_default()
}

/// Map a plain-language advertiser check onto a supported evidence method.
pub fn map_advertiser_success_check(
    draft: &AdvertiserSuccessCheckDraft,
    used_ids: &HashSet<String>,
) -> MappedAdvertiserSuccessCheck {
    let title = trim_js(&draft.title).to_string();
    let expected = trim_js(&draft.expected).to_string();
    let required = draft.required != Some(false);
    let id = match draft.id.as_deref() {
        Some(id) if CRITERION_ID.is_match(id) => id.to_string(),
        _ => criterion_id_from_title(
            if title.is_empty() { "check" } else { &title },
            used_ids,
        ),
    };
    let text = format!("{title}\n{expected}");
    let path = first_match(&text, &FILE_PATH_RE);
    let env_key = first_match(&text, &ENV_KEY_RE);
    let pkg = first_match(&text, &PACKAGE_RE);

    let base_title = if title.is_empty() {
        "Untitled check".to_string()
    } else {
        title.clone()
    };
    let base_expected = if !expected.is_empty() {
        expected.clone()
    } else if !title.is_empty() {
        title.clone()
    } else {
        "Describe the expected result".to_string()
    };

    if title.is_empty() && expected.is_empty() {
        let message = "Describe what should be true after the integration.";
        return MappedAdvertiserSuccessCheck {
            criterion: AcceptanceCriterion {
                id,
                title: base_title,
                expected: base_expected,
                required,
                phase: AcceptanceCriteriaPhase::CodeReady,
                evidence_method: AcceptanceEvidenceMethod::ControlledTest,
                check: AcceptanceCriterionCheck::Unsupported {
                    reason: Some(message.to_string()),
                },
            },
            supported: false,
            confirmation: String::new(),
            feedback: Some(message.to_string()),
        };
    }

    let criterion_expected = if expected.is_empty() {
        title.clone()
    } else {
        expected.clone()
    };

    if LIVE_RE.is_match(&text) {
        return MappedAdvertiserSuccessCheck {
            criterion: AcceptanceCriterion {
                id,
                title: base_title,
                expected: criterion_expected,
                required,
                phase: AcceptanceCriteriaPhase::LiveSetup,
                evidence_method: AcceptanceEvidenceMethod::LiveProbe,
                check: AcceptanceCriterionCheck::LiveAuth {
                    probe_id: "approved-session".to_string(),
                },
            },
            supported: true,
            confirmation: "Checked after account setup: an approved live probe must see an authenticated session. A config example is not enough.".to_string(),
            feedback: None,
        };
    }

    if ACCOUNT_CREATED_RE.is_match(&text) {
        return MappedAdvertiserSuccessCheck {
            criterion: AcceptanceCriterion {
                id,
                title: base_title,
                expected: criterion_expected,
                required,
                phase: AcceptanceCriteriaPhase::LiveSetup,
                evidence_method: AcceptanceEvidenceMethod::PartnerEvidence,
                check: AcceptanceCriterionCheck::PartnerEvent {
                    event_type: "account_created".to_string(),
                },
            },
            supported: true,
            confirmation: "Checked after account setup using authenticated partner evidence attributed to this run.".to_string(),
            feedback: None,
        };
    }

    if !env_key.is_empty() && (CONFIG_RE.is_match(&text) || path.contains(".env")) {
        let path_pattern = if path.is_empty() {
            ".env.example".to_string()
        } else {
            path.clone()
        };
        let criterion_expected = if expected.is_empty() {
            format!("{path_pattern} names {env_key}")
        } else {
            expected.clone()
        };
        return MappedAdvertiserSuccessCheck {
            criterion: AcceptanceCriterion {
                id,
                title: base_title,
                expected: criterion_expected,
                required,
                phase: AcceptanceCriteriaPhase::CodeReady,
                evidence_method: AcceptanceEvidenceMethod::Configuration,
                check: AcceptanceCriterionCheck::ConfigKeyDeclared {
                    path_pattern: path_pattern.clone(),
                    key_pattern: env_key.clone(),
                },
            },
            supported: true,
            confirmation: format!(
                "Checked when the code is ready: {path_pattern} must declare {env_key}. Placeholder values can pass this and cannot prove a live login."
            ),
            feedback: None,
        };
    }

    if !path.is_empty()
        && (!pkg.is_empty() || !expected.is_empty())
        && (USES_RE.is_match(&text) || INSTALL_RE.is_match(&text))
    {
        let pattern = if !pkg.is_empty() {
            pkg.clone()
        } else {
            slice_utf16(&expected, MAX_CRITERION_PATTERN_CHARS)
        };
        let criterion_expected = if expected.is_empty() {
            format!("{path} includes {pattern}")
        } else {
            expected.clone()
        };
        return MappedAdvertiserSuccessCheck {
            criterion: AcceptanceCriterion {
                id,
                title: base_title,
                expected: criterion_expected,
                required,
                phase: AcceptanceCriteriaPhase::CodeReady,
                evidence_method: AcceptanceEvidenceMethod::CommittedDiff,
                check: AcceptanceCriterionCheck::ContentAdded {
                    path_pattern: path.clone(),
                    pattern: pattern.clone(),
                },
            },
            supported: true,
            confirmation: format!(
                "Checked when the code is ready: committed {path} must include {pattern}."
            ),
            feedback: None,
        };
    }

    if !path.is_empty() {
        let criterion_expected = if expected.is_empty() {
            format!("{path} is added")
        } else {
            expected.clone()
        };
        return MappedAdvertiserSuccessCheck {
            criterion: AcceptanceCriterion {
                id,
                title: base_title,
                expected: criterion_expected,
                required,
                phase: AcceptanceCriteriaPhase::CodeReady,
                evidence_method: AcceptanceEvidenceMethod::CommittedDiff,
                check: AcceptanceCriterionCheck::PathAdded {
                    path_pattern: path.clone(),
                },
            },
            supported: true,
            confirmation: format!(
                "Checked when the code is ready: the committed diff must add {path}."
            ),
            feedback: None,
        };
    }

    if !pkg.is_empty() && (INSTALL_RE.is_match(&text) || USES_RE.is_match(&text)) {
        let criterion_expected = if expected.is_empty() {
            format!("package.json includes {pkg}")
        } else {
            expected.clone()
        };
        return MappedAdvertiserSuccessCheck {
            criterion: AcceptanceCriterion {
                id,
                title: base_title,
                expected: criterion_expected,
                required,
                phase: AcceptanceCriteriaPhase::CodeReady,
                evidence_method: AcceptanceEvidenceMethod::CommittedDiff,
                check: AcceptanceCriterionCheck::ContentAdded {
                    path_pattern: "package.json".to_string(),
                    pattern: pkg.clone(),
                },
            },
            supported: true,
            confirmation: format!(
                "Checked when the code is ready: package.json must include {pkg}."
            ),
            feedback: None,
        };
    }

    MappedAdvertiserSuccessCheck {
        criterion: AcceptanceCriterion {
            id,
            title: base_title,
            expected: base_expected,
            required,
            phase: AcceptanceCriteriaPhase::CodeReady,
            evidence_method: AcceptanceEvidenceMethod::ControlledTest,
            check: AcceptanceCriterionCheck::Unsupported {
                reason: Some(UNSUPPORTED_REVIEW_MESSAGE.to_string()),
            },
        },
        supported: false,
        confirmation: String::new(),
        feedback: Some(UNSUPPORTED_REVIEW_MESSAGE.to_string()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptanceCriteriaBuildError {
    pub errors: Vec<AcceptanceCriteriaParseError>,
    pub contract: Option<AcceptanceCriteriaContract>,
}

/// Build a contract from plain-language advertiser checks.
pub fn build_acceptance_criteria_from_advertiser_checks(
    drafts: &[AdvertiserSuccessCheckDraft],
) -> Result<AcceptanceCriteriaContract, AcceptanceCriteriaBuildError> {
    let filled: Vec<&AdvertiserSuccessCheckDraft> = drafts
        .iter()
        .filter(|draft| !trim_js(&draft.title).is_empty() || !trim_js(&draft.expected).is_empty())
        .collect();
    if filled.is_empty() {
        return Err(AcceptanceCriteriaBuildError {
            errors: vec![error(
                "criteria",
                "A new acceptance-criteria contract cannot be empty.",
            )],
            contract: None,
        });
    }
    let mut used: HashSet<String> = HashSet::new();
    let mut mapped: Vec<MappedAdvertiserSuccessCheck> = Vec::new();
    for draft in filled {
        let result = map_advertiser_success_check(draft, &used);
        used.insert(result.criterion.id.clone());
        mapped.push(result);
    }
    let contract = AcceptanceCriteriaContract {
        version: ACCEPTANCE_CRITERIA_CONTRACT_VERSION,
        criteria: mapped
            .iter()
            .map(|entry| entry.criterion.clone())
            .collect(),
    };
    let errors: Vec<AcceptanceCriteriaParseError> = mapped
        .iter()
        .filter(|entry| !entry.supported)
        .map(|entry| {
            error(
                entry.criterion.id.clone(),
                entry
                    .feedback
                    .clone()
                    .unwrap_or_else(|| UNSUPPORTED_REVIEW_MESSAGE.to_string()),
            )
        })
        .collect();
    if !errors.is_empty() {
        return Err(AcceptanceCriteriaBuildError {
            errors,
            contract: Some(contract),
        });
    }
    let contract_value = serde_json::to_value(&contract).expect("contract serializes");
    match parse_review_acceptance_criteria(Some(&contract_value)) {
        AcceptanceCriteriaReview::Invalid(errors) => Err(AcceptanceCriteriaBuildError {
            errors,
            contract: Some(contract),
        }),
        _ => Ok(contract),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> AcceptanceCriteriaContract {
        AcceptanceCriteriaContract {
            version: ACCEPTANCE_CRITERIA_CONTRACT_VERSION,
            criteria: vec![
                AcceptanceCriterion {
                    id: "env-example".to_string(),
                    title: "Document the API key".to_string(),
                    expected: ".env.example names ACME_API_KEY".to_string(),
                    required: true,
                    phase: AcceptanceCriteriaPhase::CodeReady,
                    evidence_method: AcceptanceEvidenceMethod::Configuration,
                    check: AcceptanceCriterionCheck::ConfigKeyDeclared {
                        path_pattern: ".env.example".to_string(),
                        key_pattern: "ACME_API_KEY".to_string(),
                    },
                },
                AcceptanceCriterion {
                    id: "live-account".to_string(),
                    title: "Connect an account".to_string(),
                    expected: "Approved probe sees an authenticated session".to_string(),
                    required: true,
                    phase: AcceptanceCriteriaPhase::LiveSetup,
                    evidence_method: AcceptanceEvidenceMethod::LiveProbe,
                    check: AcceptanceCriterionCheck::LiveAuth {
                        probe_id: "acme-session".to_string(),
                    },
                },
            ],
        }
    }

    fn fixture_value() -> Value {
        serde_json::to_value(fixture()).expect("fixture json")
    }

    #[test]
    fn accepts_valid_contract_and_rejects_empty_duplicates_and_mismatches() {
        let parsed = parse_acceptance_criteria_contract(Some(&fixture_value()));
        assert!(parsed.is_ok());
        assert_eq!(parsed.expect("contract").criteria.len(), 2);
        let empty = parse_acceptance_criteria_contract(Some(&json!({"version": 1, "criteria": []})));
        assert!(empty.is_err());
        assert!(empty
            .expect_err("errors")[0]
            .message
            .contains("cannot be empty"));
        let duplicate = parse_acceptance_criteria_contract(Some(&json!({
            "version": 1,
            "criteria": [
                {
                    "id": "same", "title": "One", "expected": "A", "required": true,
                    "phase": "code-ready", "evidenceMethod": "live_probe",
                    "check": {"kind": "live_auth", "probeId": "acme-session"}
                },
                {
                    "id": "same", "title": "Two", "expected": "B", "required": true,
                    "phase": "live-setup", "evidenceMethod": "live_probe",
                    "check": {"kind": "live_auth", "probeId": "acme-session"}
                }
            ]
        })));
        assert!(duplicate.is_err());
        let mismatch = parse_acceptance_criteria_contract(Some(&json!({
            "version": 1,
            "criteria": [{
                "id": "mismatch", "title": "Mismatch", "expected": "Should fail review",
                "required": true, "phase": "code-ready", "evidenceMethod": "live_probe",
                "check": {"kind": "path_added", "pathPattern": "src/acme.ts"}
            }]
        })));
        assert!(mismatch.is_err());
        let live_code_ready = parse_acceptance_criteria_contract(Some(&json!({
            "version": 1,
            "criteria": [{
                "id": "live-code", "title": "Live", "expected": "Auth ok",
                "required": true, "phase": "code-ready", "evidenceMethod": "live_probe",
                "check": {"kind": "live_auth", "probeId": "acme-session"}
            }]
        })));
        assert!(live_code_ready.is_err());
    }

    #[test]
    fn review_treats_absent_as_legacy_and_empty_or_unsupported_as_invalid() {
        assert!(matches!(
            parse_review_acceptance_criteria(None),
            AcceptanceCriteriaReview::Legacy
        ));
        let null = Value::Null;
        assert!(matches!(
            parse_review_acceptance_criteria(Some(&null)),
            AcceptanceCriteriaReview::Legacy
        ));
        let empty = json!({"version": 1, "criteria": []});
        assert!(matches!(
            parse_review_acceptance_criteria(Some(&empty)),
            AcceptanceCriteriaReview::Invalid(_)
        ));
        let value = fixture_value();
        assert!(matches!(
            parse_review_acceptance_criteria(Some(&value)),
            AcceptanceCriteriaReview::Contract(_)
        ));
        let unsupported = json!({
            "version": 1,
            "criteria": [{
                "id": "it-works", "title": "It works", "expected": "the agent finished",
                "required": true, "phase": "code-ready", "evidenceMethod": "controlled_test",
                "check": {"kind": "unsupported"}
            }]
        });
        match parse_review_acceptance_criteria(Some(&unsupported)) {
            AcceptanceCriteriaReview::Invalid(errors) => {
                assert!(errors[0].message.contains("It works"));
            }
            _ => panic!("expected invalid"),
        }
    }

    #[test]
    fn canonical_hash_matches_node_crypto_shape_and_is_stable() {
        let contract = fixture();
        let canonical = canonicalize_acceptance_criteria_contract(&contract);
        let expected = sha256_hex(&canonical);
        assert_eq!(acceptance_criteria_sha256(&contract), expected);
        assert_eq!(expected.len(), 64);
        assert_eq!(
            canonical,
            "{\"version\":1,\"criteria\":[{\"id\":\"env-example\",\"title\":\"Document the API key\",\"expected\":\".env.example names ACME_API_KEY\",\"required\":true,\"phase\":\"code-ready\",\"evidenceMethod\":\"configuration\",\"check\":{\"kind\":\"config_key_declared\",\"pathPattern\":\".env.example\",\"keyPattern\":\"ACME_API_KEY\"}},{\"id\":\"live-account\",\"title\":\"Connect an account\",\"expected\":\"Approved probe sees an authenticated session\",\"required\":true,\"phase\":\"live-setup\",\"evidenceMethod\":\"live_probe\",\"check\":{\"kind\":\"live_auth\",\"probeId\":\"acme-session\"}}]}"
        );
        let mut reversed = contract.clone();
        reversed.criteria.reverse();
        assert_eq!(
            acceptance_criteria_sha256(&contract),
            acceptance_criteria_sha256(&reversed)
        );
        let mut edited = contract.clone();
        edited.criteria[0].expected = "Different expected result".to_string();
        assert_ne!(
            acceptance_criteria_sha256(&edited),
            acceptance_criteria_sha256(&contract)
        );
    }

    #[test]
    fn maps_plain_language_advertiser_checks() {
        let drafts = vec![
            AdvertiserSuccessCheckDraft {
                title: "SDK is installed".to_string(),
                expected: "package.json includes @acme/sdk".to_string(),
                ..Default::default()
            },
            AdvertiserSuccessCheckDraft {
                title: "Application uses the SDK".to_string(),
                expected: "src/app.ts imports @acme/sdk".to_string(),
                ..Default::default()
            },
            AdvertiserSuccessCheckDraft {
                title: "A test connection succeeds".to_string(),
                expected: "A test connection succeeds".to_string(),
                ..Default::default()
            },
        ];
        let built = build_acceptance_criteria_from_advertiser_checks(&drafts)
            .expect("built contract");
        assert_eq!(built.criteria.len(), 3);
        assert_eq!(
            built
                .criteria
                .iter()
                .map(|criterion| criterion.title.as_str())
                .collect::<Vec<_>>(),
            vec![
                "SDK is installed",
                "Application uses the SDK",
                "A test connection succeeds"
            ]
        );
        assert_eq!(
            built.criteria[0].check,
            AcceptanceCriterionCheck::ContentAdded {
                path_pattern: "package.json".to_string(),
                pattern: "@acme/sdk".to_string()
            }
        );
        assert_eq!(
            built.criteria[1].check,
            AcceptanceCriterionCheck::ContentAdded {
                path_pattern: "src/app.ts".to_string(),
                pattern: "@acme/sdk".to_string()
            }
        );
        assert_eq!(
            built.criteria[2].check,
            AcceptanceCriterionCheck::LiveAuth {
                probe_id: "approved-session".to_string()
            }
        );
        assert_eq!(built.criteria[2].phase, AcceptanceCriteriaPhase::LiveSetup);

        let mapped = map_advertiser_success_check(
            &AdvertiserSuccessCheckDraft {
                title: "Document the API key".to_string(),
                expected: ".env.example names ACME_API_KEY".to_string(),
                ..Default::default()
            },
            &HashSet::new(),
        );
        assert!(mapped.supported);
        assert_eq!(
            mapped.criterion.check,
            AcceptanceCriterionCheck::ConfigKeyDeclared {
                path_pattern: ".env.example".to_string(),
                key_pattern: "ACME_API_KEY".to_string()
            }
        );
        assert_eq!(
            mapped.criterion.evidence_method,
            AcceptanceEvidenceMethod::Configuration
        );

        let ambiguous = map_advertiser_success_check(
            &AdvertiserSuccessCheckDraft {
                title: "It works".to_string(),
                expected: "the agent finished".to_string(),
                ..Default::default()
            },
            &HashSet::new(),
        );
        assert!(!ambiguous.supported);
        assert!(ambiguous
            .feedback
            .as_deref()
            .is_some_and(|feedback| feedback.contains("file")));
        let reviewed = parse_review_acceptance_criteria(Some(&json!({
            "version": 1,
            "criteria": [ambiguous.criterion]
        })));
        assert!(matches!(reviewed, AcceptanceCriteriaReview::Invalid(_)));
        assert!(build_acceptance_criteria_from_advertiser_checks(&[]).is_err());
    }

    #[test]
    fn criteria_ids_are_clean_unique_slugs() {
        let mut used = HashSet::new();
        let empty = HashSet::new();
        let first = criterion_id_from_title("SDK is installed", &empty);
        assert_eq!(first, "sdk-is-installed");
        assert_eq!(criterion_id_from_title("It works", &empty), "it-works");
        assert_eq!(criterion_id_from_title("123 go", &empty), "check-123-go");
        assert_eq!(criterion_id_from_title("!!!", &empty), "check-item");
        used.insert(first.clone());
        let second = criterion_id_from_title("SDK is installed", &used);
        assert_eq!(second, "sdk-is-installed-2");
    }

    #[test]
    fn summary_has_no_check_internals() {
        let summary = summarize_acceptance_criteria(&fixture());
        assert_eq!(
            summary,
            vec![
                AcceptanceCriteriaSummary {
                    id: "env-example".to_string(),
                    title: "Document the API key".to_string(),
                    required: true,
                    phase: AcceptanceCriteriaPhase::CodeReady,
                    expected: ".env.example names ACME_API_KEY".to_string(),
                },
                AcceptanceCriteriaSummary {
                    id: "live-account".to_string(),
                    title: "Connect an account".to_string(),
                    required: true,
                    phase: AcceptanceCriteriaPhase::LiveSetup,
                    expected: "Approved probe sees an authenticated session".to_string(),
                },
            ]
        );
    }
}
