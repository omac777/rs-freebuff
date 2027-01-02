//! The agentic offer route's wire contract.
//! Ported from `common/src/ads/agentic-offer.ts`.

use std::collections::BTreeMap;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::generic_setup_invitation::{
    GenericSetupInvitation, parse_generic_setup_invitation,
};
use crate::sponsored_capability::{
    CloudWorktreeCapability, SPONSORED_CAPABILITY_PACKAGE_MANAGERS, SponsoredCapability,
    parse_capability_inspection, parse_cloud_worktree_capability, parse_sponsored_capability,
};
use crate::sponsored_cli_capability::CapabilityInspection;
use crate::sponsored_environment_warning::{
    SponsoredEnvironmentWarning, parse_sponsored_environment_warning,
};
use crate::sponsored_in_place::SPONSORED_IN_PLACE_VERSION;
use crate::sponsored_run_spec::SPONSORED_RUN_SPEC_VERSION;
use crate::sponsored_skill_fit::{
    MAX_REPO_FACT_DEPENDENCY_NAMES, MAX_REPO_FACT_MANIFESTS, MAX_REPO_FACT_PATHS, SponsoredRepoFacts,
    SponsoredRepoManifest, SponsoredRepoManifestEcosystem,
};
use crate::sponsored_skill_fit_format::MAX_REPO_FACT_MAJOR;

pub const AGENTIC_OFFER_PREVIEW_VERSION: u64 = 1;
pub const AGENTIC_OFFER_ROUTE_VERSION: u64 = 1;
pub const AGENTIC_OFFER_PATH: &str = "/api/v1/ads/agentic/offer";
pub const MESSAGE_CLASSIFICATION_PATH: &str = "/api/v1/ads/message-classification";
pub const AGENTIC_OFFER_TRAINING_LOG_PROVIDER: &str = "agentic_offer";
pub const AGENTIC_OFFER_DEVICE_CHAT_VERSION: u64 = 1;
pub const AGENTIC_OFFER_DEVICE_RUN_VERSION: u64 = 1;
pub const AGENTIC_OFFER_DEVICE_OS: &[&str] = &["macos", "windows", "linux"];
pub const AGENTIC_OFFER_LOCAL_FRAMEWORKS: &[&str] = &["nextjs", "unsupported", "unknown"];

pub const AGENTIC_OFFER_NONE_REASONS: &[&str] = &[
    "disabled",
    "ineligible_client",
    "not_tier1",
    "no_match",
    "suppressed",
    "deadline",
    "error",
];

pub fn agentic_offer_none_reason(value: &str) -> Option<&'static str> {
    AGENTIC_OFFER_NONE_REASONS
        .iter()
        .copied()
        .find(|reason| *reason == value)
}

fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_uuid(value: &str) -> bool {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$")
        .map(|pattern| pattern.is_match(value))
        .unwrap_or(false)
}

fn issue(path: &str, message: &str) -> Vec<String> {
    vec![format!("{path}: {message}")]
}

fn repo_fact_path(value: &Value) -> bool {
    match value.as_str() {
        Some(path) => {
            let len = js_len(path);
            (1..=400).contains(&len)
                && !path.starts_with('/')
                && !path.split('/').any(|part| part == "..")
        }
        None => false,
    }
}

fn repo_fact_paths(
    value: &Value,
    max: usize,
    path: &str,
) -> Result<Vec<String>, Vec<String>> {
    let Some(items) = value.as_array() else {
        return Err(issue(path, "Expected array"));
    };
    if items.len() > max {
        return Err(issue(path, "Array too large"));
    }
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if !repo_fact_path(item) {
            return Err(issue(path, "Invalid path"));
        }
        out.push(item.as_str().unwrap_or("").to_string());
    }
    Ok(out)
}

/// Parse `sponsoredRepoFactsSchema`: a request's `repoFacts`, or None when
/// absent or malformed (never a 400).
pub fn parse_agentic_offer_repo_facts(value: &Value) -> Option<SponsoredRepoFacts> {
    let object = value.as_object()?;
    let allowed = [
        "v",
        "paths",
        "complete",
        "absent",
        "manifests",
        "empty",
    ];
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return None;
    }
    if object.get("v").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let paths = repo_fact_paths(object.get("paths")?, MAX_REPO_FACT_PATHS, "paths").ok()?;
    let complete = object.get("complete").and_then(Value::as_bool)?;
    let absent = match object.get("absent") {
        None => None,
        Some(value) => Some(repo_fact_paths(value, 16, "absent").ok()?),
    };
    let empty = match object.get("empty") {
        None => None,
        Some(value) => Some(repo_fact_paths(value, MAX_REPO_FACT_PATHS, "empty").ok()?),
    };
    let manifests_value = object.get("manifests")?.as_array()?;
    if manifests_value.len() > MAX_REPO_FACT_MANIFESTS {
        return None;
    }
    let mut manifests = Vec::with_capacity(manifests_value.len());
    let mut total_names = 0usize;
    let mut total_majors = 0usize;
    for item in manifests_value {
        let manifest = item.as_object()?;
        let keys = ["path", "ecosystem", "names", "majors", "complete"];
        if manifest.keys().any(|key| !keys.contains(&key.as_str())) {
            return None;
        }
        let path = manifest.get("path")?;
        if !repo_fact_path(path) {
            return None;
        }
        let ecosystem = match manifest.get("ecosystem")?.as_str()? {
            "npm" => SponsoredRepoManifestEcosystem::Npm,
            "pypi" => SponsoredRepoManifestEcosystem::Pypi,
            _ => return None,
        };
        let names_value = manifest.get("names")?.as_array()?;
        if names_value.len() > MAX_REPO_FACT_DEPENDENCY_NAMES {
            return None;
        }
        let mut names = Vec::with_capacity(names_value.len());
        for name in names_value {
            let text = name.as_str()?;
            let len = js_len(text);
            if !(1..=214).contains(&len) {
                return None;
            }
            names.push(text.to_string());
        }
        total_names += names.len();
        let majors = match manifest.get("majors") {
            None => None,
            Some(value) => {
                let record = value.as_object()?;
                if record.len() > MAX_REPO_FACT_DEPENDENCY_NAMES {
                    return None;
                }
                let mut majors = BTreeMap::new();
                for (key, value) in record {
                    let len = js_len(key);
                    if !(1..=214).contains(&len) {
                        return None;
                    }
                    let major = value.as_f64()?;
                    if major.fract() != 0.0 || !(0.0..=MAX_REPO_FACT_MAJOR as f64).contains(&major)
                    {
                        return None;
                    }
                    majors.insert(key.clone(), major as i64);
                }
                total_majors += majors.len();
                Some(majors)
            }
        };
        let complete = manifest.get("complete")?.as_bool()?;
        manifests.push(SponsoredRepoManifest {
            path: path.as_str()?.to_string(),
            ecosystem,
            names,
            majors,
            complete,
        });
    }
    if total_names > MAX_REPO_FACT_DEPENDENCY_NAMES
        || total_majors > MAX_REPO_FACT_DEPENDENCY_NAMES
    {
        return None;
    }
    Some(SponsoredRepoFacts {
        v: 1,
        paths,
        complete,
        absent,
        manifests,
        empty,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgenticOfferLocalCapability {
    pub schema_version: u8,
    pub repo_full_name: String,
    pub framework: String,
    pub package_manager: String,
    pub has_supabase_boundary: bool,
    pub has_committed_database_boundary: bool,
    pub has_git_repository: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
}

pub fn parse_agentic_offer_local_capability(
    value: &Value,
) -> Result<AgenticOfferLocalCapability, Vec<String>> {
    let path = "localCapability";
    let Some(object) = value.as_object() else {
        return Err(issue(path, "Expected object"));
    };
    let allowed = [
        "schemaVersion",
        "repoFullName",
        "framework",
        "packageManager",
        "hasSupabaseBoundary",
        "hasCommittedDatabaseBoundary",
        "hasGitRepository",
        "workspaceId",
    ];
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(issue(path, "Unrecognized key"));
        }
    }
    if object.get("schemaVersion").and_then(Value::as_f64) != Some(1.0) {
        return Err(issue(&format!("{path}.schemaVersion"), "Invalid literal"));
    }
    let repo_full_name = match object.get("repoFullName").and_then(Value::as_str) {
        Some(text) if js_len(text) <= 199 => text.to_string(),
        _ => return Err(issue(&format!("{path}.repoFullName"), "Invalid string")),
    };
    let framework = match object.get("framework").and_then(Value::as_str) {
        Some(text) if AGENTIC_OFFER_LOCAL_FRAMEWORKS.contains(&text) => text.to_string(),
        _ => return Err(issue(&format!("{path}.framework"), "Invalid enum value")),
    };
    let package_manager = match object.get("packageManager").and_then(Value::as_str) {
        Some(text) if SPONSORED_CAPABILITY_PACKAGE_MANAGERS.contains(&text) => {
            text.to_string()
        }
        _ => return Err(issue(&format!("{path}.packageManager"), "Invalid enum value")),
    };
    let require_bool = |key: &str| -> Result<bool, Vec<String>> {
        match object.get(key) {
            Some(Value::Bool(flag)) => Ok(*flag),
            _ => Err(issue(&format!("{path}.{key}"), "Expected boolean")),
        }
    };
    let has_supabase_boundary = require_bool("hasSupabaseBoundary")?;
    let has_committed_database_boundary = require_bool("hasCommittedDatabaseBoundary")?;
    let has_git_repository = require_bool("hasGitRepository")?;
    let workspace_id = match object.get("workspaceId") {
        None => None,
        Some(value) => match value.as_str() {
            Some(text) if is_uuid(text) => Some(text.to_string()),
            _ => return Err(issue(&format!("{path}.workspaceId"), "Invalid uuid")),
        },
    };
    Ok(AgenticOfferLocalCapability {
        schema_version: 1,
        repo_full_name,
        framework,
        package_manager,
        has_supabase_boundary,
        has_committed_database_boundary,
        has_git_repository,
        workspace_id,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgenticOfferDevice {
    pub os: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

pub fn parse_agentic_offer_device(
    value: &Value,
) -> Result<AgenticOfferDevice, Vec<String>> {
    let path = "device";
    let Some(object) = value.as_object() else {
        return Err(issue(path, "Expected object"));
    };
    let allowed = ["os", "timezone", "locale"];
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(issue(path, "Unrecognized key"));
        }
    }
    let os = match object.get("os").and_then(Value::as_str) {
        Some(text) if AGENTIC_OFFER_DEVICE_OS.contains(&text) => text.to_string(),
        _ => return Err(issue(&format!("{path}.os"), "Invalid enum value")),
    };
    let optional_text = |key: &str| -> Result<Option<String>, Vec<String>> {
        match object.get(key) {
            None => Ok(None),
            Some(Value::String(text)) if js_len(text) <= 100 => Ok(Some(text.clone())),
            _ => Err(issue(&format!("{path}.{key}"), "Invalid string")),
        }
    };
    Ok(AgenticOfferDevice {
        os,
        timezone: optional_text("timezone")?,
        locale: optional_text("locale")?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgenticOfferMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgenticOfferRecheck {
    pub invitation_id: String,
    pub campaign_id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgenticOfferRequest {
    pub v: u64,
    pub conversation_id: String,
    pub messages: Vec<AgenticOfferMessage>,
    pub local_capability: Option<AgenticOfferLocalCapability>,
    pub sponsored_capability: Option<SponsoredCapability>,
    pub cloud_capability: Option<CloudWorktreeCapability>,
    pub capability_inspection: Option<CapabilityInspection>,
    pub invitation_ready_discovery_version: Option<u64>,
    pub device: Option<AgenticOfferDevice>,
    pub recheck: Option<AgenticOfferRecheck>,
    pub local_test_campaign_id: Option<String>,
    pub staging_test_campaign_id: Option<String>,
    pub in_place_execution_version: Option<u64>,
    pub run_spec_version: Option<u64>,
    pub offer_preview_version: Option<u64>,
    pub conversion_tools_version: Option<Value>,
    pub trace_context: Option<Value>,
    pub project_key: Option<Value>,
    pub repo_facts: Option<Value>,
    pub device_chat_version: Option<u64>,
    pub device_chat_workspace_id: Option<String>,
    pub device_run_version: Option<u64>,
}

fn parse_messages(value: &Value) -> Result<Vec<AgenticOfferMessage>, Vec<String>> {
    let Some(items) = value.as_array() else {
        return Err(issue("messages", "Expected array"));
    };
    if items.len() > 20 {
        return Err(issue("messages", "Array too large"));
    }
    let mut messages = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(issue("messages", "Expected object"));
        };
        let role = match object.get("role").and_then(Value::as_str) {
            Some(text) if js_len(text) <= 40 => text.to_string(),
            _ => return Err(issue("messages.role", "Invalid string")),
        };
        let content = match object.get("content").and_then(Value::as_str) {
            Some(text) => text.to_string(),
            None => return Err(issue("messages.content", "Expected string")),
        };
        messages.push(AgenticOfferMessage { role, content });
    }
    Ok(messages)
}

fn literal_one(object: &Map<String, Value>, key: &str) -> Result<Option<u64>, Vec<String>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) if value.as_f64() == Some(1.0) => Ok(Some(1)),
        Some(_) => Err(issue(key, "Invalid literal")),
    }
}

fn optional_uuid(object: &Map<String, Value>, key: &str) -> Result<Option<String>, Vec<String>> {
    match object.get(key) {
        None => Ok(None),
        Some(value) => match value.as_str() {
            Some(text) if is_uuid(text) => Ok(Some(text.to_string())),
            _ => Err(issue(key, "Invalid uuid")),
        },
    }
}

fn capability_issues(issues: Vec<crate::sponsored_capability::SponsoredCapabilityIssue>) -> Vec<String> {
    issues
        .into_iter()
        .map(|entry| format!("{}: {}", entry.path, entry.message))
        .collect()
}

/// Parse `agenticOfferRequestSchema`.
pub fn parse_agentic_offer_request(
    value: &Value,
) -> Result<AgenticOfferRequest, Vec<String>> {
    let Some(object) = value.as_object() else {
        return Err(issue("request", "Expected object"));
    };
    if object.get("v").and_then(Value::as_f64) != Some(AGENTIC_OFFER_ROUTE_VERSION as f64) {
        return Err(issue("v", "Invalid literal"));
    }
    let conversation_id = match object.get("conversationId").and_then(Value::as_str) {
        Some(text) if (1..=200).contains(&js_len(text)) => text.to_string(),
        _ => return Err(issue("conversationId", "Invalid string")),
    };
    let messages = parse_messages(object.get("messages").ok_or_else(|| issue("messages", "Required"))?)?;
    let local_capability = match object.get("localCapability") {
        None => None,
        Some(value) => Some(parse_agentic_offer_local_capability(value)?),
    };
    let sponsored_capability = match object.get("sponsoredCapability") {
        None => None,
        Some(value) => Some(parse_sponsored_capability(value).map_err(capability_issues)?),
    };
    let cloud_capability = match object.get("cloudCapability") {
        None => None,
        Some(value) => {
            Some(parse_cloud_worktree_capability(value).map_err(capability_issues)?)
        }
    };
    let capability_inspection = match object.get("capabilityInspection") {
        None => None,
        Some(value) => Some(
            parse_capability_inspection(value)
                .ok_or_else(|| issue("capabilityInspection", "Invalid inspection"))?,
        ),
    };
    let invitation_ready_discovery_version =
        literal_one(object, "invitationReadyDiscoveryVersion")?;
    let device = match object.get("device") {
        None => None,
        Some(value) => Some(parse_agentic_offer_device(value)?),
    };
    let recheck = match object.get("recheck") {
        None => None,
        Some(value) => {
            let Some(entry) = value.as_object() else {
                return Err(issue("recheck", "Expected object"));
            };
            for key in entry.keys() {
                if key != "invitationId" && key != "campaignId" {
                    return Err(issue("recheck", "Unrecognized key"));
                }
            }
            let invitation_id = match entry.get("invitationId").and_then(Value::as_str) {
                Some(text) if is_uuid(text) => text.to_string(),
                _ => return Err(issue("recheck.invitationId", "Invalid uuid")),
            };
            let campaign_id = match entry.get("campaignId").and_then(Value::as_str) {
                Some(text) if (1..=128).contains(&js_len(text)) => text.to_string(),
                _ => return Err(issue("recheck.campaignId", "Invalid string")),
            };
            Some(AgenticOfferRecheck {
                invitation_id,
                campaign_id,
            })
        }
    };
    let local_test_campaign_id = optional_uuid(object, "localTestCampaignId")?;
    let staging_test_campaign_id = optional_uuid(object, "stagingTestCampaignId")?;
    let in_place_execution_version = literal_one(object, "inPlaceExecutionVersion")?;
    if in_place_execution_version.is_some_and(|value| value != SPONSORED_IN_PLACE_VERSION) {
        return Err(issue("inPlaceExecutionVersion", "Invalid literal"));
    }
    let run_spec_version = literal_one(object, "runSpecVersion")?;
    if run_spec_version.is_some_and(|value| value != SPONSORED_RUN_SPEC_VERSION) {
        return Err(issue("runSpecVersion", "Invalid literal"));
    }
    let offer_preview_version = literal_one(object, "offerPreviewVersion")?;
    if offer_preview_version.is_some_and(|value| value != AGENTIC_OFFER_PREVIEW_VERSION) {
        return Err(issue("offerPreviewVersion", "Invalid literal"));
    }
    let device_chat_version = literal_one(object, "deviceChatVersion")?;
    if device_chat_version.is_some_and(|value| value != AGENTIC_OFFER_DEVICE_CHAT_VERSION) {
        return Err(issue("deviceChatVersion", "Invalid literal"));
    }
    let device_run_version = literal_one(object, "deviceRunVersion")?;
    if device_run_version.is_some_and(|value| value != AGENTIC_OFFER_DEVICE_RUN_VERSION) {
        return Err(issue("deviceRunVersion", "Invalid literal"));
    }
    let device_chat_workspace_id = optional_uuid(object, "deviceChatWorkspaceId")?;
    Ok(AgenticOfferRequest {
        v: AGENTIC_OFFER_ROUTE_VERSION,
        conversation_id,
        messages,
        local_capability,
        sponsored_capability,
        cloud_capability,
        capability_inspection,
        invitation_ready_discovery_version,
        device,
        recheck,
        local_test_campaign_id,
        staging_test_campaign_id,
        in_place_execution_version,
        run_spec_version,
        offer_preview_version,
        conversion_tools_version: object.get("conversionToolsVersion").cloned(),
        trace_context: object.get("traceContext").cloned(),
        project_key: object.get("projectKey").cloned(),
        repo_facts: object.get("repoFacts").cloned(),
        device_chat_version,
        device_chat_workspace_id,
        device_run_version,
    })
}

/// `MESSAGE_CLASSIFICATION_PATH`'s body: only `v`, conversation and messages.
pub fn parse_message_classification_request(
    value: &Value,
) -> Result<(u64, String, Vec<AgenticOfferMessage>), Vec<String>> {
    let Some(object) = value.as_object() else {
        return Err(issue("request", "Expected object"));
    };
    if object.get("v").and_then(Value::as_f64) != Some(AGENTIC_OFFER_ROUTE_VERSION as f64) {
        return Err(issue("v", "Invalid literal"));
    }
    let conversation_id = match object.get("conversationId").and_then(Value::as_str) {
        Some(text) if (1..=200).contains(&js_len(text)) => text.to_string(),
        _ => return Err(issue("conversationId", "Invalid string")),
    };
    let messages = parse_messages(object.get("messages").ok_or_else(|| issue("messages", "Required"))?)?;
    Ok((AGENTIC_OFFER_ROUTE_VERSION, conversation_id, messages))
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgenticOfferPreview {
    pub proposal: Value,
    pub accept: Value,
}

pub fn parse_agentic_offer_preview(value: &Value) -> Option<AgenticOfferPreview> {
    let object = value.as_object()?;
    let proposal = object.get("proposal")?.as_object()?;
    let proposal_id = proposal.get("_id")?.as_str()?;
    if proposal_id.is_empty() {
        return None;
    }
    let accept = object.get("accept")?.as_object()?;
    let accept_proposal_id = accept.get("proposalId")?.as_str()?;
    let procedure = accept.get("procedure")?.as_str()?;
    let sha = accept.get("procedureSha256")?.as_str()?;
    let sha_ok = sha.len() == 64
        && sha
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase());
    if accept_proposal_id.is_empty() || procedure.is_empty() || !sha_ok {
        return None;
    }
    Some(AgenticOfferPreview {
        proposal: Value::Object(proposal.clone()),
        accept: Value::Object(accept.clone()),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum AgenticOfferResponse {
    None {
        v: u64,
        reason: String,
    },
    Invitation {
        v: u64,
        invitation: GenericSetupInvitation,
    },
    Proposal {
        v: u64,
        proposal_id: String,
        campaign_id: String,
        environment_warning: Option<SponsoredEnvironmentWarning>,
        preview: Option<AgenticOfferPreview>,
    },
}

pub fn parse_agentic_offer_response(
    value: &Value,
) -> Result<AgenticOfferResponse, Vec<String>> {
    let Some(object) = value.as_object() else {
        return Err(issue("response", "Expected object"));
    };
    if object.get("v").and_then(Value::as_f64) != Some(AGENTIC_OFFER_ROUTE_VERSION as f64) {
        return Err(issue("v", "Invalid literal"));
    }
    let decision = object.get("decision").and_then(Value::as_str);
    match decision {
        Some("none") => {
            let reason = object
                .get("reason")
                .and_then(Value::as_str)
                .and_then(agentic_offer_none_reason);
            let Some(reason) = reason else {
                return Err(issue("reason", "Invalid enum value"));
            };
            Ok(AgenticOfferResponse::None {
                v: AGENTIC_OFFER_ROUTE_VERSION,
                reason: reason.to_string(),
            })
        }
        Some("offer") => match object.get("kind").and_then(Value::as_str) {
            Some("invitation") => {
                let invitation_value = object
                    .get("invitation")
                    .ok_or_else(|| issue("invitation", "Required"))?;
                let invitation = parse_generic_setup_invitation(invitation_value)?;
                Ok(AgenticOfferResponse::Invitation {
                    v: AGENTIC_OFFER_ROUTE_VERSION,
                    invitation,
                })
            }
            Some("proposal") => {
                let proposal_id = match object.get("proposalId").and_then(Value::as_str) {
                    Some(text) if !text.is_empty() => text.to_string(),
                    _ => return Err(issue("proposalId", "Invalid string")),
                };
                let campaign_id = match object.get("campaignId").and_then(Value::as_str) {
                    Some(text) if !text.is_empty() => text.to_string(),
                    _ => return Err(issue("campaignId", "Invalid string")),
                };
                let environment_warning = match object.get("environmentWarning") {
                    None => None,
                    Some(value) => {
                        parse_sponsored_environment_warning(value)
                            .map(Some)
                            .ok_or_else(|| issue("environmentWarning", "Invalid warning"))?
                    }
                };
                let preview = object
                    .get("preview")
                    .and_then(parse_agentic_offer_preview);
                Ok(AgenticOfferResponse::Proposal {
                    v: AGENTIC_OFFER_ROUTE_VERSION,
                    proposal_id,
                    campaign_id,
                    environment_warning,
                    preview,
                })
            }
            _ => Err(issue("kind", "Invalid discriminator value")),
        },
        _ => Err(issue("decision", "Invalid discriminator value")),
    }
}

/// The request's `deviceAgenticOfferFactsSchema` pick, with extra keys stripped.
pub fn device_agentic_offer_facts(request: &Value) -> Option<Value> {
    let object = request.as_object()?;
    let allowed = [
        "localCapability",
        "sponsoredCapability",
        "capabilityInspection",
        "repoFacts",
        "inPlaceExecutionVersion",
        "runSpecVersion",
        "conversionToolsVersion",
        "device",
    ];
    let mut out = Map::new();
    for key in allowed {
        if let Some(value) = object.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }
    if !out.contains_key("device") {
        return None;
    }
    Some(Value::Object(out))
}

#[allow(dead_code)]
fn none_reasons_json() -> Value {
    json!(AGENTIC_OFFER_NONE_REASONS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo_facts_value() -> Value {
        json!({
            "v": 1,
            "paths": ["package.json"],
            "complete": true,
            "manifests": [{
                "path": "package.json",
                "ecosystem": "npm",
                "names": ["next"],
                "majors": {"next": 14},
                "complete": true
            }]
        })
    }

    #[test]
    fn parses_repo_facts_strictly() {
        let facts = parse_agentic_offer_repo_facts(&repo_facts_value()).expect("valid facts");
        assert_eq!(facts.paths, vec!["package.json".to_string()]);
        assert_eq!(facts.manifests.len(), 1);
        assert_eq!(facts.manifests[0].majors.as_ref().unwrap()["next"], 14);

        let mut extra = repo_facts_value();
        extra["unexpected"] = json!(1);
        assert!(parse_agentic_offer_repo_facts(&extra).is_none());

        let mut bad_path = repo_facts_value();
        bad_path["paths"] = json!(["../secret"]);
        assert!(parse_agentic_offer_repo_facts(&bad_path).is_none());

        let mut bad_major = repo_facts_value();
        bad_major["manifests"][0]["majors"]["next"] = json!(MAX_REPO_FACT_MAJOR + 1);
        assert!(parse_agentic_offer_repo_facts(&bad_major).is_none());

        let mut too_many = repo_facts_value();
        too_many["manifests"][0]["names"] = json!(vec!["a".to_string(); MAX_REPO_FACT_DEPENDENCY_NAMES + 1]);
        assert!(parse_agentic_offer_repo_facts(&too_many).is_none());
    }

    #[test]
    fn parses_local_capability_and_device() {
        let local = json!({
            "schemaVersion": 1,
            "repoFullName": "",
            "framework": "nextjs",
            "packageManager": "npm",
            "hasSupabaseBoundary": false,
            "hasCommittedDatabaseBoundary": false,
            "hasGitRepository": true,
            "workspaceId": "00000000-0000-4000-8000-000000000001"
        });
        let parsed = parse_agentic_offer_local_capability(&local).expect("valid");
        assert_eq!(parsed.repo_full_name, "");
        assert!(parsed.workspace_id.is_some());
        assert_eq!(crate::sponsored_capability::SPONSORED_CAPABILITY_FRAMEWORKS.len(), 5);

        let device = parse_agentic_offer_device(&json!({"os": "linux", "locale": "en-US"}))
            .expect("valid device");
        assert_eq!(device.os, "linux");
        assert!(parse_agentic_offer_device(&json!({"os": "plan9"})).is_err());
        assert!(parse_agentic_offer_device(&json!({"os": "linux", "extra": 1})).is_err());
    }

    #[test]
    fn parses_responses_and_drops_bad_preview() {
        let none = parse_agentic_offer_response(&json!({
            "v": 1,
            "decision": "none",
            "reason": "suppressed"
        }))
        .expect("none");
        assert!(matches!(
            none,
            AgenticOfferResponse::None { ref reason, .. } if reason == "suppressed"
        ));
        let proposal = parse_agentic_offer_response(&json!({
            "v": 1,
            "decision": "offer",
            "kind": "proposal",
            "proposalId": "p1",
            "campaignId": "c1",
            "preview": {"proposal": {"_id": "p1"}, "accept": {"proposalId": "p1", "procedure": "do", "procedureSha256": "short"}}
        }))
        .expect("proposal");
        match proposal {
            AgenticOfferResponse::Proposal { preview, .. } => assert!(preview.is_none()),
            _ => panic!("expected proposal"),
        }
        let bad = parse_agentic_offer_response(&json!({
            "v": 1,
            "decision": "none",
            "reason": "unknown_reason"
        }));
        assert!(bad.is_err());
    }
}
