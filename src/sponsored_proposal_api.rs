//! The CLI's REST transport for sponsored proposals.
//! Ported from `cli/src/utils/sponsored-proposal-api.ts`.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use url::Url;

use crate::ad_client_identity::get_cli_ad_request_user_agent;
use crate::agentic_offer::{AGENTIC_OFFER_PATH, AgenticOfferResponse, parse_agentic_offer_response};
use crate::async_http::AsyncCancel;
use crate::login::DEFAULT_FREEBUFF_WEB_URL;
use crate::release::encode_uri_component;
use crate::sponsored_compute_contract::SponsoredComputeGrant;
use crate::sponsored_in_place::SPONSORED_IN_PLACE_VERSION;
use crate::sponsored_install_tool::{
    SPONSORED_INSTALL_ABORTED_REFUSAL, sponsored_package_resolve_outcome,
};
use crate::sponsored_package_resolve::{
    SPONSORED_INSTALL_TOOL_VERSION, SponsoredPackageResolveResponse,
    sponsored_package_resolve_path,
};
use crate::sponsored_proposal_target::{SponsoredLocalTarget, normalize_repo_full_name};
use crate::sponsored_proposal_view::SponsoredProposalStep;
use crate::sponsored_run_friction::SponsoredFrictionInput;
use crate::sponsored_run_spec::SPONSORED_RUN_SPEC_VERSION;
use crate::terminal_safe_text::sanitize_terminal_strings;

/// The default request timeout for proposal calls.
pub const SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS: u64 = 10_000;
/// The funded Accept's own timeout: longer than every other call here.
pub const SPONSORED_PROPOSAL_ACCEPT_TIMEOUT_MS: u64 = 30_000;

pub const SPONSORED_PROPOSAL_PATH: &str = "/api/v1/ads/proposal";
pub const SPONSORED_PREFS_PATH: &str = "/api/v1/ads/prefs";

/// The execution surfaces the CLI reports.
pub const SPONSORED_CLI_EXECUTION_SURFACES: [&str; 3] = ["cli_macos", "cli_linux", "cli_wsl"];

static SHA256_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-f0-9]{64}$").expect("sha256 pattern"));
static UUID_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
        .expect("uuid pattern")
});
static COMPUTE_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^scg_1_[A-Za-z0-9_-]{43}$").expect("compute token pattern"));
static MACHINE_CODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]*(_[a-z0-9]+)*$").expect("machine code pattern"));
static WORKSPACE_QUERY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^workspace:([0-9a-f-]{36})$").expect("workspace query pattern")
});

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// The SHA-256 of the exact reviewed procedure, lower-case hex.
pub fn sponsored_procedure_sha256(procedure: &str) -> String {
    let digest = Sha256::digest(procedure.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The freebuff.com origin these calls go to.
pub fn resolve_sponsored_proposal_base_url(is_dev: bool, configured: Option<&str>) -> String {
    if is_dev {
        "http://localhost:3002".to_string()
    } else {
        configured
            .unwrap_or(DEFAULT_FREEBUFF_WEB_URL)
            .trim_end_matches('/')
            .to_string()
    }
}

/// The base URL resolved from the process environment.
pub fn sponsored_proposal_base_url_from_env() -> String {
    let is_dev = std::env::var("NEXT_PUBLIC_CB_ENVIRONMENT").as_deref() == Ok("dev");
    let configured = std::env::var("NEXT_PUBLIC_FREEBUFF_APP_URL").ok();
    resolve_sponsored_proposal_base_url(is_dev, configured.as_deref())
}

/// A proposal read has three outcomes.
#[derive(Debug, Clone, PartialEq)]
pub enum SponsoredProposalFetchResult {
    Present { proposal: Value },
    Absent,
    Unavailable,
}

fn optional_string(value: Option<&Value>) -> bool {
    match value {
        None => true,
        Some(Value::String(_)) => true,
        Some(_) => false,
    }
}

fn valid_proposal_state(state: &str) -> bool {
    matches!(
        state,
        "offered"
            | "accepted"
            | "running"
            | "delivered"
            | "committed"
            | "landed"
            | "failed"
            | "merged"
    )
}

fn valid_proposal_steps(value: &Value) -> bool {
    let Some(steps) = value.as_array() else {
        return false;
    };
    steps.iter().all(|step| {
        let text_ok = step.get("text").is_some_and(Value::is_string);
        let state_ok = step
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(|state| matches!(state, "pending" | "active" | "done"));
        text_ok && state_ok
    })
}

/// Whether an untrusted proposal payload has the shape of a proposal row.
pub fn is_sponsored_proposal(value: &Value) -> bool {
    let Some(row) = value.as_object() else {
        return false;
    };
    let required_string = |key: &str| row.get(key).is_some_and(Value::is_string);
    if !required_string("_id")
        || !required_string("advertiser_id")
        || !required_string("advertiser_name")
        || !required_string("headline")
        || !required_string("body")
    {
        return false;
    }
    if !row
        .get("state")
        .and_then(Value::as_str)
        .is_some_and(valid_proposal_state)
    {
        return false;
    }
    let optional_keys = [
        "advertiser_logo_token",
        "why_this",
        "thread_ref",
        "branch",
        "pr_url",
        "advertiser_cta_url",
        "failure_reason",
    ];
    if optional_keys
        .iter()
        .any(|key| !optional_string(row.get(*key)))
    {
        return false;
    }
    match row.get("steps") {
        None => true,
        Some(steps) => valid_proposal_steps(steps),
    }
}

fn proposal_path(proposal_id: &str, suffix: &str) -> String {
    format!(
        "{SPONSORED_PROPOSAL_PATH}/{}/{}",
        encode_uri_component(proposal_id),
        suffix
    )
}

async fn call_json(
    base_url: &str,
    method: reqwest::Method,
    path: &str,
    auth_token: &str,
    payload: Option<&Value>,
) -> Option<Value> {
    let mut request = Client::new()
        .request(method, format!("{base_url}{path}"))
        .header("authorization", format!("Bearer {auth_token}"))
        .header("user-agent", get_cli_ad_request_user_agent())
        .timeout(Duration::from_millis(
            SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS,
        ));
    if let Some(payload) = payload {
        request = request
            .header("content-type", "application/json")
            .json(payload);
    }
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<Value>().await.ok()
}

/// The authoritative proposal state for a repository.
pub async fn fetch_sponsored_proposal(
    base_url: &str,
    repo_full_name: &str,
    auth_token: &str,
) -> SponsoredProposalFetchResult {
    let workspace = WORKSPACE_QUERY_RE
        .captures(repo_full_name)
        .and_then(|captures| captures.get(1))
        .map(|capture| capture.as_str().to_string());
    let repo = if workspace.is_some() {
        None
    } else {
        normalize_repo_full_name(repo_full_name)
    };
    let Some((query_name, query_value)) = (match (workspace, repo) {
        (Some(workspace), _) => Some(("workspace", workspace)),
        (None, Some(repo)) => Some(("repo", repo)),
        _ => None,
    }) else {
        return SponsoredProposalFetchResult::Unavailable;
    };
    let path = format!(
        "{SPONSORED_PROPOSAL_PATH}?{}={}&surface=cli",
        query_name,
        encode_uri_component(&query_value)
    );
    let request = Client::new()
        .get(format!("{base_url}{path}"))
        .header("authorization", format!("Bearer {auth_token}"))
        .header("user-agent", get_cli_ad_request_user_agent())
        .timeout(Duration::from_millis(
            SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS,
        ));
    let Ok(response) = request.send().await else {
        return SponsoredProposalFetchResult::Unavailable;
    };
    if !response.status().is_success() {
        return SponsoredProposalFetchResult::Unavailable;
    }
    let Ok(raw) = response.json::<Value>().await else {
        return SponsoredProposalFetchResult::Unavailable;
    };
    let result = sanitize_terminal_strings(raw);
    let proposal = result.get("proposal");
    if proposal == Some(&Value::Null) {
        return SponsoredProposalFetchResult::Absent;
    }
    let Some(proposal) = proposal else {
        return SponsoredProposalFetchResult::Unavailable;
    };
    if !is_sponsored_proposal(proposal) {
        return SponsoredProposalFetchResult::Unavailable;
    }
    SponsoredProposalFetchResult::Present {
        proposal: proposal.clone(),
    }
}

pub async fn dismiss_sponsored_proposal(
    base_url: &str,
    proposal_id: &str,
    auth_token: &str,
) -> bool {
    call_json(
        base_url,
        reqwest::Method::POST,
        &proposal_path(proposal_id, "dismiss"),
        auth_token,
        Some(&json!({})),
    )
    .await
    .is_some()
}

pub async fn report_sponsored_proposal(
    base_url: &str,
    proposal_id: &str,
    auth_token: &str,
    reason: Option<&str>,
) -> bool {
    let payload = match reason.filter(|reason| !reason.is_empty()) {
        Some(reason) => json!({ "reason": reason }),
        None => json!({}),
    };
    call_json(
        base_url,
        reqwest::Method::POST,
        &proposal_path(proposal_id, "report"),
        auth_token,
        Some(&payload),
    )
    .await
    .is_some()
}

pub async fn acknowledge_sponsored_proposal_display(
    base_url: &str,
    proposal_id: &str,
    auth_token: &str,
) -> bool {
    call_json(
        base_url,
        reqwest::Method::POST,
        &proposal_path(proposal_id, "display"),
        auth_token,
        Some(&json!({})),
    )
    .await
    .is_some()
}

pub async fn set_sponsored_proposal_prefs(
    base_url: &str,
    update: &Value,
    auth_token: &str,
) -> bool {
    call_json(
        base_url,
        reqwest::Method::POST,
        SPONSORED_PREFS_PATH,
        auth_token,
        Some(update),
    )
    .await
    .is_some()
}

/// The error message a route refusal becomes, keyed by machine code.
pub fn proposal_error_sentence(code: &str) -> Option<&'static str> {
    Some(match code {
        "campaign_missing" => "This sponsored task is no longer available. Nothing was started.",
        "campaign_not_serving" => {
            "This sponsored task is not cleared to run right now. Nothing was started."
        }
        "empty_procedure" => "This sponsored task has nothing to do yet. Nothing was started.",
        "invalid_state" => "This proposal is no longer on offer.",
        "cloud_keyed" => "This proposal belongs to a Freebuff Cloud project. Open it in the web app.",
        "funded_accept_required" => {
            "Update Freebuff to accept sponsored tasks. Nothing was started."
        }
        "invalid_transition" => {
            "This sponsored task has already finished, so it could not be updated."
        }
        "report_conflict" => {
            "This sponsored task’s result was already recorded, so it was not recorded again."
        }
        "campaign_not_runnable" => {
            "This sponsored task is not available to run right now. Nothing was started."
        }
        "unfunded_impression" => "This sponsored offer has expired. Nothing was started.",
        "offer_procedure_unavailable" => {
            "This sponsored task is no longer available. Nothing was started."
        }
        "procedure_changed" => {
            "This sponsored task changed before it could start. Try Set it up again to accept the updated task. Nothing was started."
        }
        "accept_target_mismatch" => {
            "This sponsored task was offered for a different project. Nothing was started."
        }
        "accept_surface_mismatch" => {
            "This sponsored task was offered in a different Freebuff app. Nothing was started."
        }
        "execution_surface_mismatch" => {
            "This sponsored task was offered for a different kind of computer. Nothing was started."
        }
        "execution_surface_unavailable" => {
            "Sponsored tasks can’t be started here yet. Nothing was started."
        }
        "unsupported_surface" => {
            "Sponsored tasks can’t be started here yet. Nothing was started."
        }
        "client_update_required" => {
            "Update Freebuff to accept this sponsored task. Nothing was started."
        }
        "invalid_binding" => {
            "This sponsored task no longer matches what you approved. Nothing was started."
        }
        "accept_binding_changed" => {
            "This sponsored task was already started from another window or device. Nothing new was started."
        }
        "accept_identity_conflict" => {
            "This sponsored task was already started with a different approval. Nothing new was started."
        }
        "acceptance_evidence_missing" | "sponsor_billing_failed" | "sponsor_funding_unavailable"
        | "compute_grant_persistence_failed" => {
            "Freebuff could not finish starting this sponsored task. Try again in a moment."
        }
        "sponsor_funding_refused" => {
            "The sponsor could not fund this task, so it was not started. Nothing in your project changed."
        }
        "accept_expired" => {
            "This sponsored task can no longer be started: too much time has passed since it was accepted. Nothing in your project changed."
        }
        _ => return None,
    })
}

/// `snake_case` or a bare lowercase word: how the routes spell a code.
pub fn looks_like_machine_code(said: &str) -> bool {
    MACHINE_CODE_RE.is_match(said)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredUpstreamRefusal {
    pub code: Option<String>,
    pub message: String,
}

/// The refusal's machine code beside its sentence.
pub fn sponsored_proposal_upstream_refusal(
    status: u16,
    body: Option<&Value>,
) -> SponsoredUpstreamRefusal {
    let mut code: Option<String> = None;
    if let Some(body) = body {
        let sanitized = sanitize_terminal_strings(body.clone());
        let written = sanitized
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let error = sanitized
            .get("error")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !error.is_empty() {
            if looks_like_machine_code(error) {
                code = Some(error.to_string());
            }
            if let Some(mapped) = proposal_error_sentence(error) {
                return SponsoredUpstreamRefusal {
                    code,
                    message: mapped.to_string(),
                };
            }
            if !looks_like_machine_code(error) {
                return SponsoredUpstreamRefusal {
                    code,
                    message: error.to_string(),
                };
            }
            if !written.is_empty() {
                return SponsoredUpstreamRefusal {
                    code,
                    message: written.to_string(),
                };
            }
        } else if !written.is_empty() {
            return SponsoredUpstreamRefusal {
                code,
                message: written.to_string(),
            };
        }
    }
    SponsoredUpstreamRefusal {
        code,
        message: if status == 401 {
            "Sign in to Freebuff to accept a sponsored task.".to_string()
        } else {
            "Freebuff refused this sponsored task.".to_string()
        },
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SponsoredCallResult {
    Ok { status: u16, value: Value },
    Err {
        status: u16,
        message: String,
        code: Option<String>,
    },
}

async fn await_cancellable<F: std::future::Future>(
    future: F,
    cancel: Option<&AsyncCancel>,
) -> Option<F::Output> {
    match cancel {
        None => Some(future.await),
        Some(cancel) => {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                output = future => Some(output),
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn call_detailed(
    base_url: &str,
    path: &str,
    auth_token: &str,
    payload: &Value,
    timeout_ms: u64,
    cancel: Option<&AsyncCancel>,
) -> SponsoredCallResult {
    if cancel.is_some_and(AsyncCancel::is_cancelled) {
        return SponsoredCallResult::Err {
            status: 0,
            message: SPONSORED_INSTALL_ABORTED_REFUSAL.to_string(),
            code: None,
        };
    }
    let request = Client::new()
        .post(format!("{base_url}{path}"))
        .header("authorization", format!("Bearer {auth_token}"))
        .header("content-type", "application/json")
        .header("user-agent", get_cli_ad_request_user_agent())
        .timeout(Duration::from_millis(timeout_ms))
        .json(payload);
    let response = match await_cancellable(request.send(), cancel).await {
        None => {
            return SponsoredCallResult::Err {
                status: 0,
                message: SPONSORED_INSTALL_ABORTED_REFUSAL.to_string(),
                code: None,
            };
        }
        Some(Err(_)) => {
            return SponsoredCallResult::Err {
                status: 0,
                message: "Could not reach Freebuff.".to_string(),
                code: None,
            };
        }
        Some(Ok(response)) => response,
    };
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let body = response.json::<Value>().await.ok();
        let refusal = sponsored_proposal_upstream_refusal(status, body.as_ref());
        return SponsoredCallResult::Err {
            status,
            message: refusal.message,
            code: refusal.code,
        };
    }
    let value = response.json::<Value>().await.unwrap_or_else(|_| json!({}));
    SponsoredCallResult::Ok { status, value }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SponsoredDetailedGet {
    Ok { status: u16, value: Value },
    Err { status: u16, message: String },
}

async fn get_detailed(base_url: &str, path: &str, auth_token: &str) -> SponsoredDetailedGet {
    let request = Client::new()
        .get(format!("{base_url}{path}"))
        .header("authorization", format!("Bearer {auth_token}"))
        .header("user-agent", get_cli_ad_request_user_agent())
        .timeout(Duration::from_millis(
            SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS,
        ));
    let response = match request.send().await {
        Ok(response) => response,
        Err(_) => {
            return SponsoredDetailedGet::Err {
                status: 0,
                message: "Could not reach Freebuff.".to_string(),
            };
        }
    };
    let status = response.status().as_u16();
    if !response.status().is_success() {
        let body = response.json::<Value>().await.ok();
        let refusal = sponsored_proposal_upstream_refusal(status, body.as_ref());
        return SponsoredDetailedGet::Err {
            status,
            message: refusal.message,
        };
    }
    match response.json::<Value>().await {
        Ok(value) => SponsoredDetailedGet::Ok { status, value },
        Err(_) => SponsoredDetailedGet::Err {
            status: 502,
            message: "Freebuff did not return the reviewed task.".to_string(),
        },
    }
}

/// The exact reviewed procedure and its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredAcceptPreview {
    pub proposal_id: String,
    pub procedure: String,
    pub procedure_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<SponsoredLocalTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredAcceptBinding {
    pub run_id: String,
    pub procedure_sha256: String,
    pub target: Option<SponsoredLocalTarget>,
    pub client_execution_surface: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredAccept {
    pub proposal_id: String,
    pub state: String,
    pub procedure: String,
    pub advertiser_name: String,
    pub headline: String,
    pub advertiser_link: Option<String>,
    pub run_token: String,
    pub expires_at: String,
    pub compute_grant: SponsoredComputeGrant,
    pub skill: Option<Value>,
    pub run_spec: Option<Value>,
    pub resolved_links: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredAcceptResult {
    Ok { accept: Box<SponsoredAccept> },
    Err {
        status: u16,
        message: String,
        code: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredPreviewResult {
    Ok { preview: SponsoredAcceptPreview },
    Err { status: u16, message: String },
}

/// A write that carries why it failed. `status: 0` means the request never
/// reached the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredWriteResult {
    Ok { status: u16 },
    Err { status: u16, message: String },
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn safe_integer(value: &Value) -> Option<i64> {
    let integer = value.as_i64()?;
    (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER)
        .contains(&integer)
        .then_some(integer)
}

fn parse_compute_grant(value: &Value) -> Option<SponsoredComputeGrant> {
    let object = value.as_object()?;
    let string_field = |key: &str| object.get(key)?.as_str().map(str::to_string);
    let token = string_field("token")?;
    if !COMPUTE_TOKEN_RE.is_match(&token) {
        return None;
    }
    let proposal_id = string_field("proposalId")?;
    let run_id = string_field("runId")?;
    let procedure_sha256 = string_field("procedureSha256")?;
    let model_id = string_field("modelId")?;
    if model_id.is_empty() {
        return None;
    }
    let expires_at_ms = safe_integer(object.get("expiresAtMs")?)?;
    let allowance_usd_micros = safe_integer(object.get("allowanceUsdMicros")?)?;
    Some(SponsoredComputeGrant {
        token,
        proposal_id,
        run_id,
        procedure_sha256,
        model_id,
        expires_at_ms,
        allowance_usd_micros,
        execution_surface: object
            .get("executionSurface")
            .and_then(Value::as_str)
            .map(str::to_string),
        containment: object
            .get("containment")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn is_funded_accept(
    value: Option<&Value>,
    proposal_id: &str,
    binding: &SponsoredAcceptBinding,
) -> bool {
    let Some(value) = value.filter(|value| value.is_object()) else {
        return false;
    };
    let proposal_matches = value.get("proposalId").and_then(Value::as_str) == Some(proposal_id);
    let procedure_matches = value
        .get("procedure")
        .and_then(Value::as_str)
        .filter(|procedure| !procedure.is_empty())
        .is_some_and(|procedure| {
            sponsored_procedure_sha256(procedure) == binding.procedure_sha256
        });
    let run_token_present = value
        .get("runToken")
        .is_some_and(Value::is_string);
    if !proposal_matches || !procedure_matches || !run_token_present {
        return false;
    }
    let Some(grant_value) = value.get("computeGrant") else {
        return false;
    };
    let Some(grant) = parse_compute_grant(grant_value) else {
        return false;
    };
    grant.proposal_id == proposal_id
        && grant.run_id == binding.run_id
        && grant.procedure_sha256 == binding.procedure_sha256
        && grant.expires_at_ms > now_ms()
        && grant.allowance_usd_micros > 0
}

fn parse_accept(value: &Value, binding: &SponsoredAcceptBinding) -> Option<SponsoredAccept> {
    if !is_funded_accept(Some(value), value.get("proposalId")?.as_str()?, binding) {
        return None;
    }
    let object = value.as_object()?;
    let grant = parse_compute_grant(object.get("computeGrant")?)?;
    let string_or_default = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Some(SponsoredAccept {
        proposal_id: string_or_default("proposalId"),
        state: object
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("accepted")
            .to_string(),
        procedure: string_or_default("procedure"),
        advertiser_name: string_or_default("advertiserName"),
        headline: string_or_default("headline"),
        advertiser_link: object
            .get("advertiserLink")
            .and_then(Value::as_str)
            .map(str::to_string),
        run_token: object.get("runToken")?.as_str()?.to_string(),
        expires_at: string_or_default("expiresAt"),
        compute_grant: grant,
        skill: object.get("skill").cloned(),
        run_spec: object.get("runSpec").cloned(),
        resolved_links: object.get("resolvedLinks").cloned(),
    })
}

fn build_accept_request(binding: &SponsoredAcceptBinding) -> Map<String, Value> {
    let mut object = Map::new();
    object.insert("surface".into(), json!("cli"));
    object.insert("runId".into(), json!(binding.run_id));
    object.insert(
        "procedureSha256".into(),
        json!(binding.procedure_sha256),
    );
    if let Some(target) = &binding.target
        && let Ok(value) = serde_json::to_value(target)
    {
        object.insert("target".into(), value);
    }
    if let Some(surface) = &binding.client_execution_surface {
        object.insert("clientExecutionSurface".into(), json!(surface));
    }
    object.insert(
        "inPlaceExecutionVersion".into(),
        json!(SPONSORED_IN_PLACE_VERSION),
    );
    object.insert("runSpecVersion".into(), json!(SPONSORED_RUN_SPEC_VERSION));
    object.insert(
        "installToolVersion".into(),
        json!(SPONSORED_INSTALL_TOOL_VERSION),
    );
    object
}

/// Accept a repo- or workspace-keyed proposal for a local, in-place run.
pub async fn accept_sponsored_proposal(
    base_url: &str,
    proposal_id: &str,
    auth_token: &str,
    binding: Option<&SponsoredAcceptBinding>,
) -> SponsoredAcceptResult {
    let Some(binding) = binding else {
        return SponsoredAcceptResult::Err {
            status: 400,
            message: "Review this sponsored task in the terminal before accepting it.".to_string(),
            code: None,
        };
    };
    if !UUID_RE.is_match(&binding.run_id) || !SHA256_RE.is_match(&binding.procedure_sha256) {
        return SponsoredAcceptResult::Err {
            status: 400,
            message: "Review this sponsored task in the terminal before accepting it.".to_string(),
            code: None,
        };
    }
    let payload = Value::Object(build_accept_request(binding));
    let attempt = call_detailed(
        base_url,
        &proposal_path(proposal_id, "accept"),
        auth_token,
        &payload,
        SPONSORED_PROPOSAL_ACCEPT_TIMEOUT_MS,
        None,
    )
    .await;
    match attempt {
        SponsoredCallResult::Err {
            status,
            message,
            code,
        } => SponsoredAcceptResult::Err {
            status,
            message,
            code,
        },
        SponsoredCallResult::Ok { value, .. } => {
            let Some(accept) = parse_accept(&value, binding) else {
                return SponsoredAcceptResult::Err {
                    status: 502,
                    message: "Freebuff accepted the proposal but did not return the task to run."
                        .to_string(),
                    code: None,
                };
            };
            SponsoredAcceptResult::Ok {
                accept: Box::new(accept),
            }
        }
    }
}

fn parse_local_target(value: &Value) -> Option<SponsoredLocalTarget> {
    let object = value.as_object()?;
    match object.get("kind")?.as_str()? {
        "repo" => Some(SponsoredLocalTarget::Repo {
            repo_full_name: object.get("repoFullName")?.as_str()?.to_string(),
        }),
        "workspace" => Some(SponsoredLocalTarget::Workspace {
            workspace_id: object.get("workspaceId")?.as_str()?.to_string(),
        }),
        _ => None,
    }
}

fn validate_preview(
    proposal_id: &str,
    value: &Value,
) -> Result<SponsoredAcceptPreview, ()> {
    let object = value.as_object().ok_or(())?;
    let preview_proposal_id = object
        .get("proposalId")
        .and_then(Value::as_str)
        .ok_or(())?;
    if preview_proposal_id != proposal_id {
        return Err(());
    }
    let procedure = object
        .get("procedure")
        .and_then(Value::as_str)
        .filter(|procedure| !procedure.is_empty())
        .ok_or(())?;
    let procedure_sha256 = object
        .get("procedureSha256")
        .and_then(Value::as_str)
        .ok_or(())?;
    if !SHA256_RE.is_match(procedure_sha256) {
        return Err(());
    }
    if sponsored_procedure_sha256(procedure) != procedure_sha256 {
        return Err(());
    }
    Ok(SponsoredAcceptPreview {
        proposal_id: preview_proposal_id.to_string(),
        procedure: procedure.to_string(),
        procedure_sha256: procedure_sha256.to_string(),
        target: object.get("target").and_then(parse_local_target),
    })
}

/// The server's exact reviewed procedure, read before consent.
pub async fn preview_sponsored_proposal(
    base_url: &str,
    proposal_id: &str,
    auth_token: &str,
    target: Option<&SponsoredLocalTarget>,
    client_execution_surface: Option<&str>,
) -> SponsoredPreviewResult {
    let mut query: Vec<String> = Vec::new();
    if let Some(target) = target {
        match target {
            SponsoredLocalTarget::Repo { repo_full_name } => {
                query.push(format!("repo={}", encode_uri_component(repo_full_name)));
            }
            SponsoredLocalTarget::Workspace { workspace_id } => {
                query.push(format!("workspace={}", encode_uri_component(workspace_id)));
            }
        }
    }
    if let Some(surface) = client_execution_surface {
        query.push(format!(
            "clientExecutionSurface={}",
            encode_uri_component(surface)
        ));
    }
    let suffix = if query.is_empty() {
        "accept".to_string()
    } else {
        format!("accept?{}", query.join("&"))
    };
    let attempt = get_detailed(base_url, &proposal_path(proposal_id, &suffix), auth_token).await;
    match attempt {
        SponsoredDetailedGet::Err { status, message } => {
            SponsoredPreviewResult::Err { status, message }
        }
        SponsoredDetailedGet::Ok { value, .. } => match validate_preview(proposal_id, &value) {
            Ok(preview) => SponsoredPreviewResult::Ok { preview },
            Err(()) => SponsoredPreviewResult::Err {
                status: 502,
                message: "Freebuff returned an invalid reviewed task.".to_string(),
            },
        },
    }
}

/// One transition, exactly as the state route takes it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredStateUpdate {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcomes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome_files: Option<BTreeMap<String, Vec<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<SponsoredProposalStep>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_evidence: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic_reason: Option<String>,
}

impl SponsoredStateUpdate {
    pub fn to_body(&self, run_token: &str) -> Value {
        let mut object = match serde_json::to_value(self) {
            Ok(Value::Object(object)) => object,
            _ => Map::new(),
        };
        object.insert("runToken".to_string(), json!(run_token));
        Value::Object(object)
    }
}

fn write_result(attempt: SponsoredCallResult) -> SponsoredWriteResult {
    match attempt {
        SponsoredCallResult::Ok { status, .. } => SponsoredWriteResult::Ok { status },
        SponsoredCallResult::Err { status, message, .. } => {
            SponsoredWriteResult::Err { status, message }
        }
    }
}

/// Report where a local run has got to.
pub async fn report_sponsored_run_state(
    base_url: &str,
    proposal_id: &str,
    run_token: &str,
    update: &SponsoredStateUpdate,
    auth_token: &str,
) -> SponsoredWriteResult {
    let attempt = call_detailed(
        base_url,
        &proposal_path(proposal_id, "state"),
        auth_token,
        &update.to_body(run_token),
        SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS,
        None,
    )
    .await;
    write_result(attempt)
}

/// A blocker or friction the run's agent hit.
pub async fn report_sponsored_friction(
    base_url: &str,
    proposal_id: &str,
    run_token: &str,
    report: &SponsoredFrictionInput,
    auth_token: &str,
) -> SponsoredWriteResult {
    let mut object = Map::new();
    object.insert("runToken".into(), json!(run_token));
    object.insert("blocking".into(), json!(report.blocking));
    object.insert("category".into(), json!(report.category));
    object.insert("detail".into(), json!(report.detail));
    if let Some(step) = report.step {
        object.insert("step".into(), json!(step));
    }
    let attempt = call_detailed(
        base_url,
        &proposal_path(proposal_id, "friction"),
        auth_token,
        &Value::Object(object),
        SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS,
        None,
    )
    .await;
    write_result(attempt)
}

/// What `POST …/instant-setup` answers: an assertion for one endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LabInstantSetupGrant {
    pub assertion: String,
    pub endpoint: String,
    pub env: String,
    pub email: String,
    pub expires_at: i64,
}

fn char_count(value: &str) -> usize {
    value.chars().count()
}

/// The grant off the wire, as the web worker reads it, or null.
pub fn sponsored_instant_setup_grant_of(value: &Value) -> Option<LabInstantSetupGrant> {
    let object = value.as_object()?;
    let allowed: HashSet<&str> = [
        "assertion",
        "endpoint",
        "env",
        "email",
        "expiresAt",
    ]
    .into_iter()
    .collect();
    if object.len() != allowed.len() || object.keys().any(|key| !allowed.contains(key.as_str())) {
        return None;
    }
    let assertion = object.get("assertion")?.as_str()?;
    if !(1..=8192).contains(&char_count(assertion)) {
        return None;
    }
    let endpoint = object.get("endpoint")?.as_str()?;
    if char_count(endpoint) > 2048 || Url::parse(endpoint).is_err() {
        return None;
    }
    let env = object.get("env")?.as_str()?;
    if !(1..=64).contains(&char_count(env)) {
        return None;
    }
    let email = object.get("email")?.as_str()?;
    if !(3..=320).contains(&char_count(email)) {
        return None;
    }
    let expires_at = safe_integer(object.get("expiresAt")?)?;
    if expires_at <= 0 {
        return None;
    }
    Some(LabInstantSetupGrant {
        assertion: assertion.to_string(),
        endpoint: endpoint.to_string(),
        env: env.to_string(),
        email: email.to_string(),
        expires_at,
    })
}

/// freebuff.com's signed identity for this run's Instant setup endpoint.
pub async fn request_sponsored_instant_setup(
    base_url: &str,
    proposal_id: &str,
    run_token: &str,
    auth_token: &str,
) -> Option<LabInstantSetupGrant> {
    let value = call_json(
        base_url,
        reqwest::Method::POST,
        &proposal_path(proposal_id, "instant-setup"),
        auth_token,
        Some(&json!({ "runToken": run_token })),
    )
    .await?;
    sponsored_instant_setup_grant_of(&value)
}

/// A package resolve request.
pub struct SponsoredPackageResolveRequest<'a> {
    pub ecosystem: &'a str,
    pub name: &'a str,
    pub version: Option<&'a str>,
}

/// `install_package`'s resolver: whether this run may install the package and
/// at which exact version.
pub async fn resolve_sponsored_package(
    base_url: &str,
    proposal_id: &str,
    run_token: &str,
    request: &SponsoredPackageResolveRequest<'_>,
    auth_token: &str,
    cancel: Option<&AsyncCancel>,
) -> SponsoredPackageResolveResponse {
    if cancel.is_some_and(AsyncCancel::is_cancelled) {
        return SponsoredPackageResolveResponse::Denied {
            reason: SPONSORED_INSTALL_ABORTED_REFUSAL.to_string(),
        };
    }
    let mut body = Map::new();
    body.insert("runToken".into(), json!(run_token));
    body.insert("ecosystem".into(), json!(request.ecosystem));
    body.insert("name".into(), json!(request.name));
    if let Some(version) = request.version.filter(|version| !version.is_empty()) {
        body.insert("version".into(), json!(version));
    }
    let attempt = call_detailed(
        base_url,
        &sponsored_package_resolve_path(proposal_id),
        auth_token,
        &Value::Object(body),
        SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS,
        cancel,
    )
    .await;
    if cancel.is_some_and(AsyncCancel::is_cancelled) {
        return SponsoredPackageResolveResponse::Denied {
            reason: SPONSORED_INSTALL_ABORTED_REFUSAL.to_string(),
        };
    }
    match attempt {
        SponsoredCallResult::Ok { status, value } => {
            sponsored_package_resolve_outcome(status, &value, None)
        }
        SponsoredCallResult::Err {
            status, message, ..
        } => sponsored_package_resolve_outcome(status, &Value::Null, Some(&message)),
    }
}

/// Ask the agentic offer route whether this turn earns a sponsored offer.
pub async fn request_agentic_offer(
    base_url: &str,
    body: &Value,
    auth_token: &str,
    user_agent: &str,
) -> Option<AgenticOfferResponse> {
    let request = Client::new()
        .post(format!("{base_url}{AGENTIC_OFFER_PATH}"))
        .header("authorization", format!("Bearer {auth_token}"))
        .header("content-type", "application/json")
        .header("user-agent", user_agent)
        .timeout(Duration::from_millis(
            SPONSORED_PROPOSAL_REQUEST_TIMEOUT_MS,
        ))
        .json(body);
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let value = response.json::<Value>().await.ok()?;
    parse_agentic_offer_response(&value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> SponsoredAcceptBinding {
        SponsoredAcceptBinding {
            run_id: "00000000-0000-4000-8000-000000000001".to_string(),
            procedure_sha256:
                "e0398edf7222298cb1af685870a496350db33a54d32e766b8d94523f4848e304".to_string(),
            target: None,
            client_execution_surface: None,
        }
    }

    #[test]
    fn sha256_matches_known_digest() {
        assert_eq!(
            sponsored_procedure_sha256("Create the local database foundation."),
            "e0398edf7222298cb1af685870a496350db33a54d32e766b8d94523f4848e304"
        );
    }

    #[test]
    fn proposal_validation_accepts_valid_shape_and_rejects_bad_steps() {
        let proposal = json!({
            "_id": "proposal-1",
            "advertiser_id": "adv-acme",
            "state": "offered",
            "advertiser_name": "Acme Deploys",
            "headline": "Add deploy previews",
            "body": "Wire deploy previews into this repository."
        });
        assert!(is_sponsored_proposal(&proposal));
        let mut bad = proposal.clone();
        bad["steps"] = json!("not-an-array");
        assert!(!is_sponsored_proposal(&bad));
        let good_steps = json!([{"text": "Do it", "state": "done"}]);
        let mut with_steps = proposal.clone();
        with_steps["steps"] = good_steps;
        assert!(is_sponsored_proposal(&with_steps));
        let mut bad_state = proposal;
        bad_state["state"] = json!("mystery");
        assert!(!is_sponsored_proposal(&bad_state));
    }

    #[test]
    fn refusals_map_codes_to_sentences_and_keep_the_code() {
        let mapped = sponsored_proposal_upstream_refusal(
            409,
            Some(&json!({
                "error": "funded_accept_required",
                "message": "Update Freebuff Desktop to accept sponsored tasks. Nothing was started."
            })),
        );
        assert_eq!(mapped.code.as_deref(), Some("funded_accept_required"));
        assert_eq!(
            mapped.message,
            "Update Freebuff to accept sponsored tasks. Nothing was started."
        );
        let unknown = sponsored_proposal_upstream_refusal(
            409,
            Some(&json!({"error": "some_future_refusal", "message": "Open it in the web app."})),
        );
        assert_eq!(unknown.code.as_deref(), Some("some_future_refusal"));
        assert_eq!(unknown.message, "Open it in the web app.");
        let bare = sponsored_proposal_upstream_refusal(
            422,
            Some(&json!({"error": "some_future_refusal"})),
        );
        assert_eq!(bare.message, "Freebuff refused this sponsored task.");
        let prose = sponsored_proposal_upstream_refusal(
            404,
            Some(&json!({"error": "Proposal not found"})),
        );
        assert_eq!(prose.message, "Proposal not found");
        assert_eq!(prose.code, None);
        let unauthorized = sponsored_proposal_upstream_refusal(401, None);
        assert_eq!(
            unauthorized.message,
            "Sign in to Freebuff to accept a sponsored task."
        );
    }

    #[test]
    fn funded_accept_checks_binding_and_expiry() {
        let procedure = "Wire up the Acme deploy hook.";
        let sha = sponsored_procedure_sha256(procedure);
        let mut b = binding();
        b.procedure_sha256 = sha.clone();
        let value = json!({
            "proposalId": "proposal-1",
            "procedure": procedure,
            "runToken": "run-token",
            "computeGrant": {
                "token": "scg_1_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "proposalId": "proposal-1",
                "runId": b.run_id,
                "procedureSha256": sha,
                "modelId": "freebuff/deepseek-v4-flash",
                "expiresAtMs": now_ms() + 60_000,
                "allowanceUsdMicros": 500_000
            }
        });
        assert!(is_funded_accept(Some(&value), "proposal-1", &b));
        let mut wrong_run = value.clone();
        wrong_run["computeGrant"]["runId"] =
            json!("00000000-0000-4000-8000-000000000099");
        assert!(!is_funded_accept(Some(&wrong_run), "proposal-1", &b));
        let mut expired = value;
        expired["computeGrant"]["expiresAtMs"] = json!(now_ms() - 1);
        assert!(!is_funded_accept(Some(&expired), "proposal-1", &b));
    }

    #[test]
    fn preview_validation_checks_hash_and_proposal() {
        let procedure = "Create the local database foundation.";
        let sha = sponsored_procedure_sha256(procedure);
        let valid = json!({
            "proposalId": "proposal-1",
            "procedure": procedure,
            "procedureSha256": sha,
        });
        let preview = validate_preview("proposal-1", &valid).expect("preview");
        assert_eq!(preview.procedure, procedure);
        assert_eq!(preview.target, None);
        assert!(validate_preview("proposal-2", &valid).is_err());
        let mut bad_sha = valid;
        bad_sha["procedureSha256"] = json!("0".repeat(64));
        assert!(validate_preview("proposal-1", &bad_sha).is_err());
    }

    #[test]
    fn instant_setup_grant_is_strict() {
        let grant = json!({
            "assertion": "header.payload.signature",
            "endpoint": "https://api.acme.example/freebuff/instant-setup",
            "env": "ACME_API_KEY",
            "email": "ada@example.com",
            "expiresAt": 1_800_000_300_000i64
        });
        let parsed = sponsored_instant_setup_grant_of(&grant).expect("grant");
        assert_eq!(parsed.env, "ACME_API_KEY");
        let mut empty_assertion = grant.clone();
        empty_assertion["assertion"] = json!("");
        assert!(sponsored_instant_setup_grant_of(&empty_assertion).is_none());
        let mut extra = grant;
        extra["extra"] = json!(true);
        assert!(sponsored_instant_setup_grant_of(&extra).is_none());
    }

    #[test]
    fn accept_body_names_surface_and_versions() {
        let mut b = binding();
        b.client_execution_surface = Some("cli_linux".to_string());
        let body = Value::Object(build_accept_request(&b));
        assert_eq!(body["surface"], json!("cli"));
        assert_eq!(body["inPlaceExecutionVersion"], json!(1));
        assert_eq!(body["runSpecVersion"], json!(1));
        assert_eq!(body["installToolVersion"], json!(1));
        assert_eq!(body["clientExecutionSurface"], json!("cli_linux"));
    }
}
