//! Agentic Ads Lab schemas and repository helpers.
//! Ported from `common/src/ads/agentic-ad-lab.ts`.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

use crate::placement_registry::{
    PLACEMENT_DAILY_CAP_MAX_CENTS, PLACEMENT_DAILY_CAP_MIN_CENTS,
};

pub use crate::sponsored_proposal_api::LabInstantSetupGrant;

/// Repositories one tester's lab holds.
pub const LAB_MAX_REPOSITORIES: usize = 100;

static UUID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}|00000000-0000-0000-0000-000000000000)$",
    )
    .expect("uuid pattern")
});
static LOGO_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[0-9a-f-]{36}$").expect("logo token pattern"));
static FLIGHT_DAY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}$").expect("flight day pattern"));
static REPO_NAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_-]{0,38}/[A-Za-z0-9_.-]{1,100}$")
        .expect("repo name pattern")
});
static COMMIT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-f0-9]{40}$").expect("commit pattern"));
static SKILL_BATCH_ID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*@[0-9A-Za-z.+-]{1,64}$")
        .expect("skill batch id pattern")
});

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn is_uuid(value: &str) -> bool {
    UUID_RE.is_match(value)
}

fn only_keys(object: &Map<String, Value>, allowed: &[&str]) -> bool {
    object.keys().all(|key| allowed.contains(&key.as_str()))
}

fn trimmed_range(value: &str, min: usize, max: usize) -> Option<String> {
    let trimmed = value.trim();
    let length = utf16_len(trimmed);
    (length >= min && length <= max).then(|| trimmed.to_string())
}

fn plain_range(value: &str, min: usize, max: usize) -> Option<String> {
    let length = utf16_len(value);
    (length >= min && length <= max).then(|| value.to_string())
}

fn is_https_without_credentials(value: &str) -> bool {
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSource {
    pub campaign_id: String,
    pub creative_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabAd {
    pub id: String,
    pub name: Option<String>,
    pub advertiser_name: String,
    pub headline: String,
    pub body: String,
    pub procedure: String,
    pub targeting: String,
    pub signup_url: String,
    pub logo_token: Option<String>,
    pub source: Option<LabSource>,
}

/// Validate and parse a Lab ad, applying the schema defaults and trims.
pub fn parse_lab_ad(value: &Value) -> Option<LabAd> {
    let object = value.as_object()?;
    if !only_keys(
        object,
        &[
            "id",
            "name",
            "advertiserName",
            "headline",
            "body",
            "procedure",
            "targeting",
            "signupUrl",
            "logoToken",
            "source",
        ],
    ) {
        return None;
    }
    let id = object.get("id")?.as_str()?;
    if !is_uuid(id) {
        return None;
    }
    let name = match object.get("name") {
        None => None,
        Some(value) => Some(trimmed_range(value.as_str()?, 1, 200)?),
    };
    let advertiser_name = trimmed_range(object.get("advertiserName")?.as_str()?, 1, 120)?;
    let headline = trimmed_range(object.get("headline")?.as_str()?, 1, 200)?;
    let body = trimmed_range(object.get("body")?.as_str()?, 0, 2_000)?;
    let procedure = trimmed_range(object.get("procedure")?.as_str()?, 1, 30_000)?;
    let targeting = match object.get("targeting") {
        None => String::new(),
        Some(value) => plain_range(value.as_str()?, 0, 10_000)?,
    };
    let signup_url = match object.get("signupUrl") {
        None => String::new(),
        Some(value) => {
            let raw = plain_range(value.as_str()?, 0, 2_000)?;
            if !raw.is_empty() && !is_https_without_credentials(&raw) {
                return None;
            }
            raw
        }
    };
    let logo_token = match object.get("logoToken") {
        None => None,
        Some(value) => {
            let token = value.as_str()?;
            if !LOGO_TOKEN_RE.is_match(token) {
                return None;
            }
            Some(token.to_string())
        }
    };
    let source = match object.get("source") {
        None => None,
        Some(value) => {
            let source = value.as_object()?;
            if !only_keys(source, &["campaignId", "creativeId"]) {
                return None;
            }
            let campaign_id = plain_range(source.get("campaignId")?.as_str()?, 1, 120)?;
            let creative_id = match source.get("creativeId") {
                None => None,
                Some(value) => Some(plain_range(value.as_str()?, 1, 120)?),
            };
            Some(LabSource {
                campaign_id,
                creative_id,
            })
        }
    };
    Some(LabAd {
        id: id.to_string(),
        name,
        advertiser_name,
        headline,
        body,
        procedure,
        targeting,
        signup_url,
        logo_token,
        source,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabCountryTargeting {
    pub mode: String,
    pub countries: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabPublishInput {
    pub request_id: String,
    pub draft: LabAd,
    pub advertiser_id: String,
    pub source_campaign_id: Option<String>,
    pub name: String,
    pub landing_url: String,
    pub daily_cap_cents: i64,
    pub flight_start: String,
    pub flight_end: Option<String>,
    pub country_targeting: Option<LabCountryTargeting>,
    pub copy_acceptance_criteria: bool,
}

/// Validate a draft campaign publish input.
pub fn parse_lab_publish_input(value: &Value) -> Option<LabPublishInput> {
    let object = value.as_object()?;
    if !only_keys(
        object,
        &[
            "requestId",
            "draft",
            "advertiserId",
            "sourceCampaignId",
            "name",
            "landingUrl",
            "dailyCapCents",
            "flightStart",
            "flightEnd",
            "countryTargeting",
            "copyAcceptanceCriteria",
        ],
    ) {
        return None;
    }
    let request_id = object.get("requestId")?.as_str()?;
    if !is_uuid(request_id) {
        return None;
    }
    let draft = parse_lab_ad(object.get("draft")?)?;
    let advertiser_id = plain_range(object.get("advertiserId")?.as_str()?, 1, 120)?;
    let source_campaign_id = match object.get("sourceCampaignId")? {
        Value::Null => None,
        Value::String(text) => Some(plain_range(text, 1, 120)?),
        _ => return None,
    };
    let name = trimmed_range(object.get("name")?.as_str()?, 1, 120)?;
    let landing_url = trimmed_range(object.get("landingUrl")?.as_str()?, 1, 2_048)?;
    let daily_cap_cents = object.get("dailyCapCents")?.as_i64()?;
    if !(PLACEMENT_DAILY_CAP_MIN_CENTS..=PLACEMENT_DAILY_CAP_MAX_CENTS)
        .contains(&daily_cap_cents)
    {
        return None;
    }
    let flight_start = object.get("flightStart")?.as_str()?;
    if !FLIGHT_DAY_RE.is_match(flight_start) {
        return None;
    }
    let flight_end = match object.get("flightEnd")? {
        Value::Null => None,
        Value::String(text) => {
            if !FLIGHT_DAY_RE.is_match(text) {
                return None;
            }
            Some(text.clone())
        }
        _ => return None,
    };
    let country_targeting = match object.get("countryTargeting")? {
        Value::Null => None,
        Value::Object(targeting) => {
            if !only_keys(targeting, &["mode", "countries"]) {
                return None;
            }
            let mode = targeting.get("mode")?.as_str()?;
            if !matches!(mode, "include" | "exclude") {
                return None;
            }
            let countries_value = targeting.get("countries")?.as_array()?;
            if countries_value.is_empty() || countries_value.len() > 250 {
                return None;
            }
            let mut countries = Vec::with_capacity(countries_value.len());
            for country in countries_value {
                countries.push(plain_range(country.as_str()?, 2, 2)?);
            }
            Some(LabCountryTargeting {
                mode: mode.to_string(),
                countries,
            })
        }
        _ => return None,
    };
    let copy_acceptance_criteria = object.get("copyAcceptanceCriteria")?.as_bool()?;
    Some(LabPublishInput {
        request_id: request_id.to_string(),
        draft,
        advertiser_id,
        source_campaign_id,
        name,
        landing_url,
        daily_cap_cents,
        flight_start: flight_start.to_string(),
        flight_end,
        country_targeting,
        copy_acceptance_criteria,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LabSelection {
    Creative { id: String },
    Campaign { id: String },
    Draft { id: String },
}

pub fn parse_lab_selection(value: &Value) -> Option<LabSelection> {
    let object = value.as_object()?;
    if !only_keys(object, &["kind", "id"]) {
        return None;
    }
    let kind = object.get("kind")?.as_str()?;
    let id = object.get("id")?.as_str()?;
    match kind {
        "creative" => Some(LabSelection::Creative {
            id: plain_range(id, 1, 120)?,
        }),
        "campaign" if is_uuid(id) => Some(LabSelection::Campaign { id: id.to_string() }),
        "draft" if is_uuid(id) => Some(LabSelection::Draft { id: id.to_string() }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum LabBatchSelection {
    Creative { id: String },
    Campaign { id: String },
    Draft { id: String },
    Skill { id: String },
}

impl From<LabSelection> for LabBatchSelection {
    fn from(selection: LabSelection) -> Self {
        match selection {
            LabSelection::Creative { id } => Self::Creative { id },
            LabSelection::Campaign { id } => Self::Campaign { id },
            LabSelection::Draft { id } => Self::Draft { id },
        }
    }
}

pub fn parse_lab_batch_selection(value: &Value) -> Option<LabBatchSelection> {
    if value.get("kind").and_then(Value::as_str) == Some("skill") {
        let object = value.as_object()?;
        if !only_keys(object, &["kind", "id"]) {
            return None;
        }
        let id = object.get("id")?.as_str()?;
        if !SKILL_BATCH_ID_RE.is_match(id) {
            return None;
        }
        return Some(LabBatchSelection::Skill { id: id.to_string() });
    }
    parse_lab_selection(value).map(LabBatchSelection::from)
}

/// An account-step answer that carries a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabSignupSecret {
    Credentials { values: BTreeMap<String, String> },
    Instant { grant: LabInstantSetupGrant },
}

pub fn parse_lab_signup_secret(value: &Value) -> Option<LabSignupSecret> {
    let object = value.as_object()?;
    match object.get("kind")?.as_str()? {
        "credentials" => {
            if !only_keys(object, &["kind", "values"]) {
                return None;
            }
            let values = object.get("values")?.as_object()?;
            let mut parsed = BTreeMap::new();
            for (name, value) in values {
                plain_range(name, 1, 64)?;
                parsed.insert(name.clone(), plain_range(value.as_str()?, 0, 4_096)?);
            }
            Some(LabSignupSecret::Credentials { values: parsed })
        }
        "instant" => {
            if !only_keys(object, &["kind", "grant"]) {
                return None;
            }
            Some(LabSignupSecret::Instant {
                grant: crate::sponsored_proposal_api::sponsored_instant_setup_grant_of(
                    object.get("grant")?,
                )?,
            })
        }
        _ => None,
    }
}

/// Accept only a GitHub repository, never a user-supplied fetch host or revision.
pub fn public_repository_name(input: &str) -> Option<String> {
    let mut name = input.trim().to_string();
    if name.ends_with('/') {
        name.pop();
    }
    if let Some(stripped) = name.strip_suffix(".git") {
        name = stripped.to_string();
    }
    if let Some(stripped) = name.strip_prefix("https://github.com/") {
        name = stripped.to_string();
    }
    if !REPO_NAME_RE.is_match(&name) {
        return None;
    }
    if name.split('/').any(|part| part == "." || part == "..") {
        return None;
    }
    Some(name)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicRepositorySpec {
    pub full_name: String,
    pub commit: Option<String>,
}

/// `owner/name@<full 40-hex commit>` pins a lab repository.
pub fn public_repository_spec(input: &str) -> Option<PublicRepositorySpec> {
    let trimmed = input.trim();
    let Some(at) = trimmed.rfind('@') else {
        let full_name = public_repository_name(trimmed)?;
        return Some(PublicRepositorySpec {
            full_name,
            commit: None,
        });
    };
    let commit = trimmed[at + 1..].to_lowercase();
    let full_name = public_repository_name(&trimmed[..at])?;
    if !COMMIT_RE.is_match(&commit) {
        return None;
    }
    Some(PublicRepositorySpec {
        full_name,
        commit: Some(commit),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_ad() -> Value {
        json!({
            "id": "00000000-0000-4000-8000-000000000001",
            "advertiserName": "Acme Deploys",
            "headline": "Add deploy previews",
            "body": "Wire previews.",
            "procedure": "Do the task."
        })
    }

    #[test]
    fn lab_ad_parses_defaults_and_trims() {
        let ad = parse_lab_ad(&valid_ad()).expect("ad");
        assert_eq!(ad.advertiser_name, "Acme Deploys");
        assert_eq!(ad.targeting, "");
        assert_eq!(ad.signup_url, "");
        assert_eq!(ad.name, None);
        let mut bad = valid_ad();
        bad["signupUrl"] = json!("http://example.com/signup");
        assert!(parse_lab_ad(&bad).is_none());
        let mut good = valid_ad();
        good["signupUrl"] = json!("https://example.com/signup");
        assert!(parse_lab_ad(&good).is_some());
        let mut extra = valid_ad();
        extra["unexpected"] = json!(true);
        assert!(parse_lab_ad(&extra).is_none());
    }

    #[test]
    fn publish_input_checks_caps_and_countries() {
        let input = json!({
            "requestId": "00000000-0000-4000-8000-000000000002",
            "draft": valid_ad(),
            "advertiserId": "adv-acme",
            "sourceCampaignId": null,
            "name": "Campaign",
            "landingUrl": "https://example.com",
            "dailyCapCents": 20_000,
            "flightStart": "2027-01-01",
            "flightEnd": null,
            "countryTargeting": { "mode": "include", "countries": ["US"] },
            "copyAcceptanceCriteria": true
        });
        let parsed = parse_lab_publish_input(&input).expect("publish");
        assert_eq!(parsed.daily_cap_cents, 20_000);
        let mut too_small = input.clone();
        too_small["dailyCapCents"] = json!(1_000);
        assert!(parse_lab_publish_input(&too_small).is_none());
        let mut bad_day = input;
        bad_day["flightStart"] = json!("2027/01/01");
        assert!(parse_lab_publish_input(&bad_day).is_none());
    }

    #[test]
    fn selections_accept_skill_selection_only_in_batch() {
        let creative = json!({"kind": "creative", "id": "creative-1"});
        assert!(matches!(
            parse_lab_selection(&creative),
            Some(LabSelection::Creative { .. })
        ));
        let skill = json!({"kind": "skill", "id": "my-skill@1.0.0"});
        assert!(parse_lab_selection(&skill).is_none());
        assert!(matches!(
            parse_lab_batch_selection(&skill),
            Some(LabBatchSelection::Skill { .. })
        ));
        let bad_skill = json!({"kind": "skill", "id": "Bad@1.0.0"});
        assert!(parse_lab_batch_selection(&bad_skill).is_none());
    }

    #[test]
    fn signup_secret_parses_credentials_and_instant() {
        let credentials = json!({"kind": "credentials", "values": {"ACME_KEY": "abc"}});
        assert!(matches!(
            parse_lab_signup_secret(&credentials),
            Some(LabSignupSecret::Credentials { .. })
        ));
        let grant = json!({
            "kind": "instant",
            "grant": {
                "assertion": "a.b.c",
                "endpoint": "https://api.acme.example/instant",
                "env": "ACME_KEY",
                "email": "ada@example.com",
                "expiresAt": 1_800_000_000_000i64
            }
        });
        assert!(matches!(
            parse_lab_signup_secret(&grant),
            Some(LabSignupSecret::Instant { .. })
        ));
    }

    #[test]
    fn repository_names_normalize_and_pin_commits() {
        assert_eq!(public_repository_name(" acme/app ").as_deref(), Some("acme/app"));
        assert_eq!(
            public_repository_name("https://github.com/acme/app.git/").as_deref(),
            Some("acme/app")
        );
        assert_eq!(public_repository_name("../bad").as_deref(), None);
        let spec = public_repository_spec("acme/app@42").expect("spec");
        assert_eq!(spec.full_name, "acme/app");
        assert_eq!(spec.commit, None);
        let pinned = public_repository_spec(&format!("acme/app@{}", "A".repeat(40)))
            .expect("pinned");
        assert_eq!(pinned.commit.as_deref(), Some("a".repeat(40).as_str()));
        assert!(public_repository_spec("acme/app@deadbeef").is_none());
    }
}
