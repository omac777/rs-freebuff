//! Skills in the Agentic Ads Lab: maker input, versions and shipping helpers.
//! Ported from `common/src/ads/agentic-ad-lab-skill.ts`.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::agentic_ad_lab::LabAd;
use crate::sponsored_proposal_api::sponsored_procedure_sha256;
use crate::sponsored_skill::{
    SPONSORED_SKILL_FRAMEWORKS, render_sponsored_skill_procedure,
    sponsored_skill_sha256,
};

static UUID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}|00000000-0000-0000-0000-000000000000)$",
    )
    .expect("uuid pattern")
});

static CAMEL_DASH_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"-([a-z0-9])").expect("camel dash pattern"));

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn only_keys(object: &serde_json::Map<String, Value>, allowed: &[&str]) -> bool {
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    let mut allowed_sorted = allowed.to_vec();
    allowed_sorted.sort_unstable();
    keys == allowed_sorted
}

fn is_uuid(value: &str) -> bool {
    UUID_RE.is_match(value)
}

fn trimmed_range(value: &str, min: usize, max: usize) -> Option<String> {
    let trimmed = value.trim();
    let length = utf16_len(trimmed);
    if length < min || length > max {
        return None;
    }
    Some(trimmed.to_string())
}

/// A trimmed HTTPS URL of at most 2048 UTF-16 units, without credentials.
fn parse_https_url(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if utf16_len(trimmed) > 2048 {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    Some(trimmed.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillMakeInput {
    pub advertiser_name: String,
    pub website_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<String>,
    pub goal: String,
    pub frameworks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub campaign_id: Option<String>,
}

pub fn parse_lab_skill_make_input(value: &Value) -> Option<LabSkillMakeInput> {
    let object = value.as_object()?;
    if !only_keys(
        object,
        &[
            "advertiserName",
            "websiteUrl",
            "docsUrl",
            "goal",
            "frameworks",
            "campaignId",
        ],
    ) {
        return None;
    }
    let advertiser_name = trimmed_range(object.get("advertiserName")?.as_str()?, 1, 120)?;
    let website_url = parse_https_url(object.get("websiteUrl")?.as_str()?)?;
    let docs_url = match object.get("docsUrl") {
        None => None,
        Some(Value::String(text)) => Some(parse_https_url(text)?),
        Some(_) => return None,
    };
    let goal = trimmed_range(object.get("goal")?.as_str()?, 10, 600)?;
    let frameworks_values = object.get("frameworks")?.as_array()?;
    if frameworks_values.len() > SPONSORED_SKILL_FRAMEWORKS.len() {
        return None;
    }
    let mut frameworks: Vec<String> = Vec::with_capacity(frameworks_values.len());
    for value in frameworks_values {
        let framework = value.as_str()?;
        if !SPONSORED_SKILL_FRAMEWORKS.contains(&framework) {
            return None;
        }
        frameworks.push(framework.to_string());
    }
    let campaign_id = match object.get("campaignId") {
        None => None,
        Some(Value::String(text)) if is_uuid(text) => Some(text.clone()),
        Some(_) => return None,
    };
    Some(LabSkillMakeInput {
        advertiser_name,
        website_url,
        docs_url,
        goal,
        frameworks,
        campaign_id,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillSource {
    pub url: String,
    pub chars: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillCampaignBrief {
    #[serde(default)]
    pub goal: Option<String>,
    #[serde(default)]
    pub targeting: Option<String>,
    pub procedure: String,
    pub success_criteria: Vec<String>,
}

/// What the maker read, so a reviewer can check a skill's facts against it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillResearch {
    pub input: LabSkillMakeInput,
    pub sources: Vec<LabSkillSource>,
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub campaign: Option<LabSkillCampaignBrief>,
    pub model: String,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillVersion {
    pub skill_id: String,
    pub version: String,
    pub skill: Value,
    /// `sponsoredSkillSha256`: the hash the rendered directive line carries.
    pub sha256: String,
    /// Hex sha256 of the trimmed rendered procedure.
    pub procedure_sha256: String,
    /// `shipped`, `maker`, `edit`, `draft` or `layer2_edit`.
    pub origin: String,
    pub campaign_id: Option<String>,
    pub research: Option<LabSkillResearch>,
    pub created_by: Option<String>,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillSaveInput {
    pub skill: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub campaign_id: Option<String>,
}

pub fn parse_lab_skill_save_input(value: &Value) -> Option<LabSkillSaveInput> {
    let object = value.as_object()?;
    if !only_keys(object, &["skill", "campaignId"]) {
        return None;
    }
    let skill = object.get("skill")?;
    if !skill.is_object() {
        return None;
    }
    let campaign_id = match object.get("campaignId") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if is_uuid(text) => Some(text.clone()),
        Some(_) => return None,
    };
    Some(LabSkillSaveInput {
        skill: skill.clone(),
        campaign_id,
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillCampaign {
    pub id: String,
    pub name: String,
    pub status: String,
    pub advertiser_name: String,
    pub website_url: Option<String>,
    pub procedure_sha256: String,
    pub live_skill: Option<String>,
    pub brief: LabSkillCampaignBrief,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillCatalog {
    pub campaigns: Vec<LabSkillCampaign>,
    pub versions: Vec<LabSkillVersion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LabSkillMakeResult {
    #[serde(rename = "ok")]
    Ok { version: LabSkillVersion },
    #[serde(rename = "failed")]
    Failed {
        text: Option<String>,
        errors: Vec<String>,
        research: LabSkillResearch,
    },
}

/// Hex sha256 of the trimmed rendered procedure, as batches and runs record it.
pub fn sponsored_skill_procedure_sha256(skill: &Value) -> String {
    let rendered = render_sponsored_skill_procedure(skill);
    sponsored_procedure_sha256(rendered.trim())
}

/// The fields `labSkillVersion` needs besides the skill itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillVersionMeta {
    pub origin: String,
    pub campaign_id: Option<String>,
    pub research: Option<LabSkillResearch>,
    pub created_by: Option<String>,
    pub created_at: Option<String>,
}

pub fn lab_skill_version(skill: &Value, meta: LabSkillVersionMeta) -> LabSkillVersion {
    let skill_id = skill
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let version = skill
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    LabSkillVersion {
        skill_id,
        version,
        skill: skill.clone(),
        sha256: sponsored_skill_sha256(skill),
        procedure_sha256: sponsored_skill_procedure_sha256(skill),
        origin: meta.origin,
        campaign_id: meta.campaign_id,
        research: meta.research,
        created_by: meta.created_by,
        created_at: meta.created_at,
    }
}

fn utf16_prefix(value: &str, max: usize) -> String {
    let units: Vec<u16> = value.encode_utf16().take(max).collect();
    String::from_utf16(&units).unwrap_or_else(|_| value.chars().take(max).collect())
}

/// The custom ad that runs a skill as a campaign would: its exact rendering.
pub fn lab_ad_from_skill(skill: &Value, id: &str) -> LabAd {
    let skill_id = skill.get("id").and_then(Value::as_str).unwrap_or("");
    let version = skill.get("version").and_then(Value::as_str).unwrap_or("");
    let advertiser = skill
        .get("advertiser")
        .and_then(Value::as_str)
        .unwrap_or("");
    let consent = skill.get("consent");
    let title = consent
        .and_then(|value| value.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let summary = consent
        .and_then(|value| value.get("summary"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let fits = skill.get("fits").and_then(Value::as_str).unwrap_or("");
    LabAd {
        id: id.to_string(),
        name: Some(format!("{skill_id}@{version}")),
        advertiser_name: utf16_prefix(advertiser, 120),
        headline: title.to_string(),
        body: summary.to_string(),
        procedure: render_sponsored_skill_procedure(skill),
        targeting: fits.to_string(),
        signup_url: String::new(),
        logo_token: None,
        source: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillModuleSource {
    pub path: String,
    pub source: String,
    pub lock_line: String,
}

/// The repository file that ships a Lab version, plus its lock line.
pub fn lab_skill_module_source(skill: &Value) -> LabSkillModuleSource {
    let skill_id = skill.get("id").and_then(Value::as_str).unwrap_or("");
    let version = skill.get("version").and_then(Value::as_str).unwrap_or("");
    let key = format!("{skill_id}@{version}");
    let pretty = serde_json::to_string_pretty(skill).unwrap_or_else(|_| "null".to_string());
    let source = format!(
        "import type {{ SponsoredSkill }} from '../../sponsored-skill'\n\n/**\n * {key}, made in the Agentic Ads Lab and merged by a reviewer.\n * Shipped versions are immutable; change it with a new version.\n */\nexport const skill: SponsoredSkill = {pretty}\n"
    );
    LabSkillModuleSource {
        path: format!("common/src/ads/sponsored-skills/{skill_id}/{version}.ts"),
        source,
        lock_line: format!("'{key}': '{}',", sponsored_skill_sha256(skill)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabSkillRegistryEntry {
    pub name: String,
    pub import_line: String,
}

/// A version's entry in `sponsored-skills/all.ts`.
pub fn lab_skill_registry_entry(skill: &Value) -> LabSkillRegistryEntry {
    let skill_id = skill.get("id").and_then(Value::as_str).unwrap_or("");
    let version = skill.get("version").and_then(Value::as_str).unwrap_or("");
    let camel = CAMEL_DASH_RE.replace_all(skill_id, |caps: &Captures| {
        caps[1].to_uppercase()
    });
    let version_part: String = version
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '_'
            }
        })
        .collect();
    let name = format!("{camel}_{version_part}");
    LabSkillRegistryEntry {
        import_line: format!("import {{ skill as {name} }} from './{skill_id}/{version}'"),
        name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn make_input_trims_and_checks_urls_and_frameworks() {
        let valid = json!({
            "advertiserName": "  Archil  ",
            "websiteUrl": " https://archil.com ",
            "docsUrl": "https://docs.archil.com",
            "goal": "Create a local database foundation.",
            "frameworks": ["nextjs", "nodejs"],
            "campaignId": "00000000-0000-4000-8000-000000000000"
        });
        let parsed = parse_lab_skill_make_input(&valid).unwrap();
        assert_eq!(parsed.advertiser_name, "Archil");
        assert_eq!(parsed.website_url, "https://archil.com");
        assert_eq!(parsed.docs_url.as_deref(), Some("https://docs.archil.com"));
        assert_eq!(parsed.frameworks, vec!["nextjs", "nodejs"]);
        let mut bad_url = valid.clone();
        bad_url["websiteUrl"] = json!("http://archil.com");
        assert!(parse_lab_skill_make_input(&bad_url).is_none());
        let mut bad_framework = valid.clone();
        bad_framework["frameworks"] = json!(["rails"]);
        assert!(parse_lab_skill_make_input(&bad_framework).is_none());
        let mut short_goal = valid.clone();
        short_goal["goal"] = json!("Too short");
        assert!(parse_lab_skill_make_input(&short_goal).is_none());
        let mut extra = valid.clone();
        extra["other"] = json!(1);
        assert!(parse_lab_skill_make_input(&extra).is_none());
    }

    #[test]
    fn save_input_accepts_nullable_campaign() {
        let parsed = parse_lab_skill_save_input(&json!({
            "skill": {"id": "demo", "version": "1.0.0"},
            "campaignId": null
        }))
        .unwrap();
        assert_eq!(parsed.campaign_id, None);
        assert!(parse_lab_skill_save_input(&json!({"skill": []})).is_none());
        assert!(parse_lab_skill_save_input(&json!({"skill": {}, "campaignId": "x"})).is_none());
    }

    #[test]
    fn registry_entry_camel_cases_id_and_sanitizes_version() {
        let entry = lab_skill_registry_entry(&json!({"id": "my-skill-2", "version": "1.2.0-beta"}));
        assert_eq!(entry.name, "mySkill2_1_2_0_beta");
        assert_eq!(
            entry.import_line,
            "import { skill as mySkill2_1_2_0_beta } from './my-skill-2/1.2.0-beta'"
        );
    }

    #[test]
    fn module_source_has_path_import_and_lock_line() {
        let skill = json!({"id": "demo", "version": "1.0.0"});
        let source = lab_skill_module_source(&skill);
        assert_eq!(source.path, "common/src/ads/sponsored-skills/demo/1.0.0.ts");
        assert!(source.source.contains("export const skill: SponsoredSkill = {"));
        assert!(source.lock_line.starts_with("'demo@1.0.0': '"));
        assert!(source.lock_line.ends_with("',"));
    }

    #[test]
    fn lab_ad_from_skill_copies_consent_and_renders_procedure() {
        let skill = json!({
            "id": "demo",
            "version": "1.0.0",
            "advertiser": "Archil",
            "consent": {"title": "Use Archil", "summary": "A database."},
            "fits": "When a project needs a database."
        });
        let ad = lab_ad_from_skill(&skill, "ad-1");
        assert_eq!(ad.id, "ad-1");
        assert_eq!(ad.name.as_deref(), Some("demo@1.0.0"));
        assert_eq!(ad.advertiser_name, "Archil");
        assert_eq!(ad.headline, "Use Archil");
        assert_eq!(ad.body, "A database.");
        assert_eq!(ad.signup_url, "");
        assert_eq!(ad.procedure, render_sponsored_skill_procedure(&skill));
        assert_eq!(ad.targeting, "When a project needs a database.");
    }

    #[test]
    fn version_meta_builds_hashes() {
        let skill = json!({
            "id": "demo",
            "version": "1.0.0",
            "advertiser": "Archil",
            "consent": {"title": "Use Archil", "summary": "A database."},
            "fits": "When a project needs a database."
        });
        let version = lab_skill_version(
            &skill,
            LabSkillVersionMeta {
                origin: "maker".to_string(),
                campaign_id: None,
                research: None,
                created_by: Some("u".to_string()),
                created_at: Some("2026-01-01T00:00:00Z".to_string()),
            },
        );
        assert_eq!(version.skill_id, "demo");
        assert_eq!(version.version, "1.0.0");
        assert_eq!(version.sha256, sponsored_skill_sha256(&skill));
        assert_eq!(
            version.procedure_sha256,
            sponsored_skill_procedure_sha256(&skill)
        );
        assert_eq!(version.origin, "maker");
    }
}
