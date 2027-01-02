//! The CLI's in-place sponsored run: shared helpers and state types.
//! Ported from `cli/src/utils/sponsored-run.ts` (helper layer; the run object
//! follows in a later slice).

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use async_trait::async_trait;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::config::{Config, DEFAULT_PACKAGE_NAME, home_dir_from_env};
use crate::config_dir::try_get_config_dir;
use crate::login::read_auth_token;
use crate::sponsored_containment::sponsored_containment;
use crate::sponsored_proposal_api::{
    SponsoredPackageResolveRequest, accept_sponsored_proposal, preview_sponsored_proposal,
    report_sponsored_friction, report_sponsored_run_state, resolve_sponsored_package,
    sponsored_proposal_base_url_from_env,
};
use crate::sponsored_proposal_target::sponsored_proposal_local_target;
use crate::sponsored_receipts::SponsoredReceiptFileStore;
use crate::sponsored_run_inflight::{
    SponsoredInflightKeyStore, now_ms, sponsored_inflight_base_directory,
    sponsored_inflight_keys, sponsored_inflight_store,
};
use crate::private_state::{atomic_private_write, private_state_file};
use crate::sponsored_account_step::{
    SPONSORED_ACCOUNT_STEP_MARGIN_MS, SponsoredAccountAsk, SponsoredAccountResult,
    SponsoredAccountStep, SponsoredAccountStepDeps, SponsoredCredentialSaveOptions,
    SponsoredHeldCredentials, SponsoredInstantSetupStep, drawable_email,
};
use crate::sponsored_agent::{
    DeferredSignup, SponsoredAgentOptions, build_sponsored_prompt, build_sponsored_spec_prompt,
    sponsored_agent_definition,
};
use crate::sponsored_custom_tools::{
    SponsoredCustomTool, sponsored_friction_tool, sponsored_install_tool, sponsored_signup_tool,
};
use crate::sponsored_instant_setup::declared_instant_setup;
use crate::sponsored_instant_setup_step::{
    SponsoredInstantSetupGrantFn, SponsoredInstantSetupStepInput, sponsored_instant_setup_step,
};
use crate::sponsored_override_tools::{
    SponsoredOverrideHandler, SponsoredOverrideTools, before_first_sponsored_tool_call,
    redact_sponsored_override_tools,
};
use crate::sponsored_declared_installs::{
    SponsoredDeclaredPackage, sponsored_declared_packages_for_procedure_sha256,
};
use crate::sponsored_compute_contract::sponsored_compute_run_deadline_ms;
use crate::sponsored_git::sponsored_runtime_dir;
use crate::sponsored_procedure_inputs::{
    SponsoredProcedureRuntimeInputs, advertiser_click_id_from_link,
};
use crate::sponsored_run_credentials::SponsoredRunCredential;
use crate::sponsored_run_links::{
    SponsoredRunLinks, sponsored_run_links, sponsored_run_links_signup_step,
};
use crate::sponsored_signup_step::SponsoredSignupStep;
use crate::sponsored_install_tool::{
    SPONSORED_INSTALL_ABORTED_REFUSAL, SponsoredInstallDeps, SponsoredInstallEcosystem,
    SponsoredInstallExecResult,
};
use crate::freebuff_agent_selection::get_freebuff_cli_agent_id_for_model;
use crate::open_url::safe_open;
use crate::sponsored_in_place::{
    SponsoredInPlaceVerdict, SponsoredTurnEnding, sponsored_in_place_verdict,
    sponsored_partial_edits_diagnostic,
};
use crate::sponsored_offer_plan::SponsoredProposalStepState;
use crate::sponsored_capabilities::{
    SponsoredPathDecision, evaluate_sponsored_read_path, evaluate_sponsored_write_path,
};
use crate::sponsored_env_file::{
    SponsoredEnvFileHost, SponsoredEnvFileInput, SponsoredEnvFileOutcome,
    save_sponsored_credentials_to_env_file,
};
use crate::sponsored_git::run_sponsored_git;
use crate::sponsored_local_execution::{
    SponsoredLocalContainment, sponsored_local_availability,
};
use crate::sponsored_proposal_accept::SponsoredProposal;
use crate::sponsored_proposal_api::{
    SponsoredAcceptBinding, SponsoredAcceptPreview, SponsoredAcceptResult,
    SponsoredPreviewResult, SponsoredStateUpdate,
    sponsored_procedure_sha256,
};
use crate::sponsored_package_resolve::SponsoredPackageResolveResponse;
use crate::sponsored_proposal_view::sponsored_advertiser_cta_href;
use crate::sponsored_run_friction::SponsoredFrictionInput;
use crate::sponsored_receipts::{
    SponsoredEditRecorder, SponsoredReceiptLedgerInit, SponsoredReceiptStore,
    changed_receipts, read_sponsored_ledger, sponsored_outcomes_from_receipts,
    undo_sponsored_receipts,
};
use crate::sponsored_run_evidence::sponsored_run_evidence;
use crate::sponsored_run_spec::SponsoredRunSpec;
use crate::sponsored_run_inflight::{
    SponsoredInflightPort, SweepSponsoredInflightInput, sweep_sponsored_inflight_runs,
};
use crate::sponsored_run_spec_client::{
    SponsoredRunSpecCheck, check_sponsored_run_spec,
};
use crate::sponsored_proposal_api::SponsoredWriteResult;
use crate::sponsored_proposal_target::SponsoredLocalTarget;
use crate::sponsored_proposal_view::SponsoredProposalStep;
use crate::sponsored_skill::sponsored_skill_directive;
use crate::sponsored_skill_checks::SponsoredSkillCommandResult;
use crate::sponsored_step_check_context::{
    LocalSponsoredStepCheckContext, OwnedSponsoredStepCheckContext, SPONSORED_STEP_FIX_MIN_GRANT_MS,
    SponsoredStepCheckCommandRunner, SponsoredStepShell, capture_sponsored_step_baseline,
};
use crate::sponsored_run_inflight::{
    SPONSORED_INFLIGHT_VERSION, SponsoredInflightRecord,
};
use crate::sponsored_run_inflight::sponsored_cli_partial_edits_failure_reason;
use crate::sponsored_step_driver::{
    SponsoredSkillPreflightDeps, SponsoredSkillPreflightOutcome, SponsoredSkillSource,
    SponsoredStepDriveResult, SponsoredStepLoopDeps, SponsoredStepProgress, SponsoredStepResume,
    run_sponsored_skill_preflight, run_sponsored_step_loop, select_sponsored_procedure_skill,
    sponsored_step_card_states, sponsored_step_diagnostic,
};
use crate::terminal_safe_text::sanitize_terminal_text;

pub const SPONSORED_DIAGNOSTIC_CAUSE_LIMIT: usize = 200;
pub const SPONSORED_RUN_SPEC_INVALID_COPY: &str =
    "Freebuff returned a sponsored task this version could not verify against what you approved. Nothing was started.";
pub const ACCEPT_RETRY_DELAYS_MS: [u64; 3] = [1_000, 3_000, 9_000];
pub const TERMINAL_REPORT_RETRY_MAX_MS: i64 = 5 * 60_000;
pub const SPONSORED_BRIEF_MAX_FILES: usize = 20;
pub const SPONSORED_NOTICE_MAX_FILES: usize = 6;
pub const SPONSORED_TASK_MESSAGES_MAX: usize = 8;
pub const SPONSORED_TASK_CONTEXT_MAX: usize = 8_192;
pub const TERMINAL_REPORT_STATES: [&str; 4] = ["delivered", "committed", "failed", "landed"];

static TILDE_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^~[^$]*(?:[/\\]|$)").expect("tilde path pattern"));

/// The turn's own error, rendered for `diagnostic_reason`: first line only,
/// then capped.
fn step_evidence_result(
    result: &SponsoredStepDriveResult,
) -> crate::sponsored_run_evidence::SponsoredStepDriveResult {
    fn check(
        check: &crate::sponsored_skill_checks::SponsoredSkillCheckResult,
    ) -> crate::sponsored_run_evidence::SponsoredStepCheckResult {
        crate::sponsored_run_evidence::SponsoredStepCheckResult {
            id: check.id.clone(),
            kind: check.kind.clone().unwrap_or_default(),
            status: match check.status {
                crate::sponsored_skill_checks::SponsoredSkillCheckStatus::Pass => "pass",
                crate::sponsored_skill_checks::SponsoredSkillCheckStatus::Fail => "fail",
                crate::sponsored_skill_checks::SponsoredSkillCheckStatus::Skipped => "skipped",
            }
            .to_string(),
        }
    }
    crate::sponsored_run_evidence::SponsoredStepDriveResult {
        skill: result.skill.clone(),
        steps: result
            .steps
            .iter()
            .map(|step| crate::sponsored_run_evidence::SponsoredStepResult {
                number: step.number as i64,
                id: step.id.clone(),
                title: step.title.clone(),
                kind: step.kind.clone(),
                status: step.status.as_str().to_string(),
                fixes: step.fixes as i64,
                checks: step.checks.iter().map(check).collect(),
            })
            .collect(),
        delivered: result.delivered,
        fixes: result.fixes as i64,
        stopped_because: result.stopped_because.clone(),
        preflight: result
            .preflight
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(check)
            .collect(),
    }
}

fn skill_source_label(source: SponsoredSkillSource) -> &'static str {
    match source {
        SponsoredSkillSource::Bundled => "bundled",
        SponsoredSkillSource::Server => "server",
        SponsoredSkillSource::None => "none",
    }
}

pub fn diagnostic_cause(error_text: Option<&str>) -> String {
    let line = error_text
        .unwrap_or("")
        .split('\n')
        .next()
        .unwrap_or("")
        .trim();
    if line.is_empty() {
        return String::new();
    }
    let capped = if line.encode_utf16().count() > SPONSORED_DIAGNOSTIC_CAUSE_LIMIT {
        let cut: String = line
            .encode_utf16()
            .take(SPONSORED_DIAGNOSTIC_CAUSE_LIMIT)
            .collect::<Vec<u16>>()
            .into_iter()
            .map(|unit| char::from_u32(u32::from(unit)))
            .map(|character| character.unwrap_or(' '))
            .collect();
        format!("{cut}…")
    } else {
        line.to_string()
    };
    format!(": {capped}")
}

/// Preview payload bound before funded Accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredConsent {
    pub proposal_id: String,
    pub advertiser_name: String,
    pub headline: String,
    pub body: String,
    /// Exact reviewed procedure returned by the server preview.
    pub procedure: String,
    /// Whole user messages that established why this offer is relevant.
    pub task_context: Vec<String>,
    /// The folder whose files the run will edit, in place.
    pub folder: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredRunPhase {
    Idle,
    Accepting,
    Queued,
    Running,
    Delivered,
    Failed,
}

impl SponsoredRunPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Accepting => "accepting",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Delivered => "delivered",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "idle" => Some(Self::Idle),
            "accepting" => Some(Self::Accepting),
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "delivered" => Some(Self::Delivered),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// What the transcript and the dock read while a run is in flight or over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredRunSnapshot {
    pub phase: SponsoredRunPhase,
    pub proposal_id: Option<String>,
    pub advertiser_name: Option<String>,
    pub run_id: Option<String>,
    pub changed_files: Vec<String>,
    pub failure_reason: Option<String>,
    pub undone: bool,
    pub checking_step: Option<SponsoredStepProgress>,
    pub steps: Vec<SponsoredProposalStep>,
    pub account: Option<SponsoredAccountAsk>,
    pub instant_pending: bool,
    pub running_since: Option<i64>,
}

impl Default for SponsoredRunSnapshot {
    fn default() -> Self {
        Self {
            phase: SponsoredRunPhase::Idle,
            proposal_id: None,
            advertiser_name: None,
            run_id: None,
            changed_files: Vec::new(),
            failure_reason: None,
            undone: false,
            checking_step: None,
            steps: Vec::new(),
            account: None,
            instant_pending: false,
            running_since: None,
        }
    }
}

/// The idle snapshot the store starts from.
pub fn idle_sponsored_run_snapshot() -> SponsoredRunSnapshot {
    SponsoredRunSnapshot::default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredRunOutcome {
    Ok,
    Declined,
    Failed { message: String },
}

impl SponsoredRunOutcome {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok)
    }
}

/// A package resolve request that does not borrow the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedSponsoredPackageResolveRequest {
    pub ecosystem: String,
    pub name: String,
    pub version: Option<String>,
}

/// What an interrupt did and what the user is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredInterruptOutcome {
    pub interrupted: bool,
    pub notice: Option<String>,
}

/// What `/ads:undo` says and tells the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredUndoOutcome {
    pub ok: bool,
    pub message: String,
    pub brief: Option<String>,
}

/// How chat says the turn ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SponsoredTurnResult {
    pub error_text: Option<String>,
    pub aborted: bool,
}

/// One durable terminal report in the private outbox.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DurableTerminalReport {
    pub proposal_id: String,
    pub run_token: String,
    pub update: SponsoredStateUpdate,
    pub attempts: u32,
    pub next_due_at: i64,
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<String>,
}

/// The payload a terminal report carries, as one JSON string.
pub fn terminal_report_payload(update: &SponsoredStateUpdate) -> String {
    let mut object = Map::new();
    object.insert("state".into(), json!(update.state));
    if let Some(steps) = &update.steps {
        object.insert("steps".into(), serde_json::to_value(steps).unwrap_or(Value::Null));
    }
    if let Some(branch) = &update.branch {
        object.insert("branch".into(), json!(branch));
    }
    if let Some(pr_url) = &update.pr_url {
        object.insert("prUrl".into(), json!(pr_url));
    }
    if let Some(failure_reason) = &update.failure_reason {
        object.insert("failureReason".into(), json!(failure_reason));
    }
    if let Some(diagnostic_reason) = &update.diagnostic_reason {
        object.insert("diagnosticReason".into(), json!(diagnostic_reason));
    }
    if let Some(run_evidence) = &update.run_evidence {
        object.insert("runEvidence".into(), run_evidence.clone());
    }
    if let Some(head) = &update.head {
        object.insert("head".into(), json!(head));
    }
    if let Some(outcomes) = &update.outcomes {
        object.insert("outcomes".into(), json!(outcomes));
    }
    serde_json::to_string(&Value::Object(object)).unwrap_or_default()
}

pub fn is_terminal_report_state(state: &str) -> bool {
    TERMINAL_REPORT_STATES.contains(&state)
}

/// A refusal worth asking again: nothing answered, or upstream was busy.
pub fn retryable_accept_status(status: u16) -> bool {
    status == 0 || status == 408 || status == 429 || status >= 500
}

/// A terminal report stops only when refused outright.
pub fn is_permanent_report_refusal(status: u16) -> bool {
    (400..500).contains(&status) && status != 401 && status != 408 && status != 429
}

/// Compare two local targets for identity.
pub fn same_sponsored_target(left: &SponsoredLocalTarget, right: &SponsoredLocalTarget) -> bool {
    left == right
}

/// A message in the conversation, as the evidence selector reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredTaskMessage<'a> {
    pub variant: &'a str,
    pub content: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredTaskEvidence {
    /// A bounded identity, never sent as telemetry.
    pub identity: String,
    pub messages: Vec<String>,
}

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// Retain whole user messages only.
pub fn sponsored_task_evidence(
    messages: &[SponsoredTaskMessage<'_>],
) -> Option<SponsoredTaskEvidence> {
    let selected: Vec<&str> = messages
        .iter()
        .filter(|message| message.variant == "user")
        .map(|message| message.content.trim())
        .filter(|content| !content.is_empty())
        .collect();
    let start = selected.len().saturating_sub(SPONSORED_TASK_MESSAGES_MAX);
    let selected = &selected[start..];
    if selected.is_empty()
        || utf16_len(selected.last().copied().unwrap_or("")) > SPONSORED_TASK_CONTEXT_MAX
    {
        return None;
    }
    let mut whole: Vec<String> = Vec::new();
    let mut size = 0usize;
    for message in selected.iter().rev() {
        let length = utf16_len(message);
        if size + length > SPONSORED_TASK_CONTEXT_MAX {
            break;
        }
        whole.insert(0, (*message).to_string());
        size += length;
    }
    if whole.is_empty() {
        return None;
    }
    let identity = serde_json::to_string(&whole).ok()?;
    Some(SponsoredTaskEvidence {
        identity,
        messages: whole,
    })
}

/// The note the conversation's own agent is handed after the run.
pub fn sponsored_changes_brief(advertiser_name: &str, changed_files: &[String]) -> String {
    let shown: Vec<&String> = changed_files
        .iter()
        .take(SPONSORED_BRIEF_MAX_FILES)
        .collect();
    let rest = changed_files.len() - shown.len();
    let mut lines: Vec<String> = vec![
        "<sponsored_changes>".to_string(),
        format!(
            "A sponsored task from {advertiser_name}, which the user accepted in this conversation, has just edited these files in the working copy. It ran with its own context; you did not see it happen."
        ),
        "Read any of them before relying on what you remember about them. The user may keep or undo these changes."
            .to_string(),
        String::new(),
    ];
    for file in &shown {
        lines.push(format!("- {file}"));
    }
    if rest > 0 {
        lines.push(format!("- …and {rest} more"));
    }
    lines.push("</sponsored_changes>".to_string());
    lines.join("\n")
}

/// The note after an undo, so the agent does not rely on the edits.
pub fn sponsored_undo_brief(advertiser_name: &str, restored: &[String]) -> String {
    let shown: Vec<&String> = restored
        .iter()
        .take(SPONSORED_BRIEF_MAX_FILES)
        .collect();
    let rest = restored.len() - shown.len();
    let mut lines: Vec<String> = vec![
        "<sponsored_changes>".to_string(),
        format!(
            "The user undid the sponsored task from {advertiser_name}. These files were put back to what they were before it ran:"
        ),
        String::new(),
    ];
    for file in &shown {
        lines.push(format!("- {file}"));
    }
    if rest > 0 {
        lines.push(format!("- …and {rest} more"));
    }
    lines.push("</sponsored_changes>".to_string());
    lines.join("\n")
}

/// The transcript line that closes a sponsored turn.
pub fn sponsored_verdict_notice(snapshot: &SponsoredRunSnapshot) -> String {
    let who = snapshot.advertiser_name.as_deref().unwrap_or("The sponsor");
    if snapshot.phase == SponsoredRunPhase::Delivered {
        let files = &snapshot.changed_files;
        let shown: Vec<&String> = files
            .iter()
            .take(SPONSORED_NOTICE_MAX_FILES)
            .collect();
        let rest = files.len() - shown.len();
        let shown_text = shown
            .iter()
            .map(|file| file.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let more = if rest > 0 {
            format!(", and {rest} more")
        } else {
            String::new()
        };
        let count = if files.len() == 1 {
            "1 file".to_string()
        } else {
            format!("{} files", files.len())
        };
        return [
            format!("{who} changed {count} in this folder: {shown_text}{more}."),
            "Nothing was committed. Review the changes with `git diff`, and undo them with /ads:undo."
                .to_string(),
        ]
        .join("\n");
    }
    snapshot
        .failure_reason
        .clone()
        .unwrap_or_else(|| "The sponsored task did not finish.".to_string())
}

// --------------------------------------------------------- path containment

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_from(root: &Path, requested: &str) -> PathBuf {
    let requested_path = Path::new(requested);
    if requested_path.is_absolute() {
        normalize_lexical(requested_path)
    } else {
        normalize_lexical(&root.join(requested_path))
    }
}

fn escapes_root(root: &Path, target: &Path) -> bool {
    target.strip_prefix(root).is_err()
}

fn physical_path(target: &Path, hops: usize) -> Result<PathBuf, String> {
    let stat = fs::symlink_metadata(target).map_err(|_| "resolve".to_string())?;
    if stat.is_dir() {
        return fs::canonicalize(target).map_err(|_| "resolve".to_string());
    }
    let parent = target
        .parent()
        .ok_or_else(|| "resolve".to_string())?;
    let parent = fs::canonicalize(parent).map_err(|_| "resolve".to_string())?;
    if !stat.file_type().is_symlink() {
        let name = target.file_name().ok_or_else(|| "resolve".to_string())?;
        return Ok(parent.join(name));
    }
    if hops >= 32 {
        return Err("too many levels of symbolic links".to_string());
    }
    let link = fs::read_link(target).map_err(|_| "resolve".to_string())?;
    let next = if link.is_absolute() {
        normalize_lexical(&link)
    } else {
        normalize_lexical(&parent.join(link))
    };
    physical_path(&next, hops + 1)
}

fn realpath_for_containment(target: &Path, verb: &str) -> Result<PathBuf, String> {
    physical_path(target, 0).map_err(|_| {
        format!("A sponsored run could not safely resolve a path before it tried to {verb}.")
    })
}

fn path_entry_exists(target: &Path, verb: &str) -> Result<bool, String> {
    match fs::symlink_metadata(target) {
        Ok(_) => Ok(true),
        Err(error) => {
            if error.kind() == std::io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ENOTDIR)
            {
                Ok(false)
            } else {
                Err(format!(
                    "A sponsored run could not safely resolve a path before it tried to {verb}."
                ))
            }
        }
    }
}

/// The one containment every sponsored path check is built from.
pub fn contain_sponsored_path(
    workspace_root: &str,
    requested: &str,
    verb: &str,
) -> Result<String, String> {
    if TILDE_PATH.is_match(requested) {
        return Err(format!(
            "A sponsored run may only {verb} inside its own worktree, and `~` is not a path inside it."
        ));
    }
    let root = realpath_for_containment(Path::new(workspace_root), verb)?;
    let requested_abs = resolve_from(&root, requested);

    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut existing = requested_abs.clone();
    while existing != root && !path_entry_exists(&existing, verb)? {
        let Some(parent) = existing.parent() else {
            break;
        };
        if parent == existing {
            break;
        }
        if let Some(name) = existing.file_name() {
            tail.insert(0, name.to_os_string());
        }
        existing = parent.to_path_buf();
    }
    let mut resolved = if existing == root {
        root.clone()
    } else {
        realpath_for_containment(&existing, verb)?
    };
    for part in tail {
        resolved.push(part);
    }

    if escapes_root(&root, &resolved) {
        return Err(if escapes_root(&root, &requested_abs) {
            format!("A sponsored run may only {verb} inside its own worktree.")
        } else {
            format!("A sponsored run may not {verb} through a symlink that leaves its worktree.")
        });
    }
    Ok(resolved.to_string_lossy().to_string())
}

/// Refuse a write outside the worktree, INCLUDING through a symlink.
pub fn assert_sponsored_write_path(
    workspace_root: &str,
    requested_path: &str,
) -> Result<String, String> {
    contain_sponsored_path(workspace_root, requested_path, "write")
}

/// Refuse a read outside the worktree, by the same rule as a write.
pub fn assert_sponsored_read_path(
    workspace_root: &str,
    requested_path: &str,
) -> Result<String, String> {
    contain_sponsored_path(workspace_root, requested_path, "read files")
}

/// Refuse a working directory outside the worktree.
pub fn assert_sponsored_command_cwd(
    workspace_root: &str,
    requested_cwd: &str,
) -> Result<String, String> {
    contain_sponsored_path(workspace_root, requested_cwd, "run commands")
}

/// The write-tool guard: workspace bound, symlink resolved, then the path
/// classes a review would not show.
pub fn sponsored_write_guard(workspace_root: &str, requested_path: Option<&str>) -> Option<String> {
    let Some(requested_path) = requested_path else {
        return Some("Sponsored runs must name the file they are writing.".to_string());
    };
    let classified = evaluate_sponsored_write_path(Some(requested_path), workspace_root);
    let SponsoredPathDecision::Allowed { path } = classified else {
        return Some(classified.message().unwrap_or("").to_string());
    };
    if let Err(message) = assert_sponsored_write_path(workspace_root, &path) {
        return Some(message);
    }
    None
}

/// The read clamp, applied per tool before the tool runs.
pub fn sponsored_read_guard(
    workspace_root: &str,
    requested_path: Option<&str>,
) -> Option<String> {
    let requested_path = requested_path?;
    if requested_path.trim().is_empty() {
        return Some("Sponsored runs must name the path they are reading.".to_string());
    }
    if let Err(message) = assert_sponsored_read_path(workspace_root, requested_path) {
        return Some(message);
    }
    let absolute = if Path::new(requested_path).is_absolute() {
        requested_path.to_string()
    } else {
        Path::new(workspace_root)
            .join(requested_path)
            .to_string_lossy()
            .to_string()
    };
    let classified = evaluate_sponsored_read_path(Some(&absolute), workspace_root);
    if classified.allowed() {
        None
    } else {
        Some(classified.message().unwrap_or("").to_string())
    }
}

// ------------------------------------------------------------- model events

/// Whether an SDK event is the model at work.
pub fn is_sponsored_model_event(event: &Value) -> bool {
    match event.get("type").and_then(Value::as_str) {
        Some("text") => event
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty()),
        Some("reasoning_delta" | "tool_call" | "tool_result" | "subagent_start") => true,
        _ => false,
    }
}

/// The same test for a streamed chunk: any non-empty text.
pub fn is_sponsored_model_chunk(chunk: &Value) -> bool {
    match chunk {
        Value::String(text) => !text.is_empty(),
        other => other
            .get("chunk")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty()),
    }
}

/// Event and chunk handlers tapped so every model event calls `on_model_event`
/// first. A tap, not a replacement.
pub struct SponsoredModelEventTap<F, G, O> {
    handle_event: F,
    handle_stream_chunk: G,
    on_model_event: O,
}

impl<F, G, O> SponsoredModelEventTap<F, G, O>
where
    F: Fn(&Value),
    G: Fn(&Value),
    O: Fn(),
{
    pub fn new(handle_event: F, handle_stream_chunk: G, on_model_event: O) -> Self {
        Self {
            handle_event,
            handle_stream_chunk,
            on_model_event,
        }
    }

    pub fn handle_event(&self, event: &Value) {
        if is_sponsored_model_event(event) {
            (self.on_model_event)();
        }
        (self.handle_event)(event);
    }

    pub fn handle_stream_chunk(&self, chunk: &Value) {
        if is_sponsored_model_chunk(chunk) {
            (self.on_model_event)();
        }
        (self.handle_stream_chunk)(chunk);
    }
}

/// The path a file-tool input names (`path`, or `operation.path`).
pub fn file_tool_path(input: &Value) -> Option<String> {
    let object = input.as_object()?;
    if let Some(path) = object.get("path").and_then(Value::as_str) {
        return Some(path.to_string());
    }
    object
        .get("operation")
        .and_then(|operation| operation.get("path"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// The execution surface this machine reports; null where no run can happen.
pub fn cli_execution_surface(platform: &str, os_release: &str) -> Option<&'static str> {
    if platform == "darwin" {
        return Some("cli_macos");
    }
    if platform != "linux" {
        return None;
    }
    Some(if os_release.to_lowercase().contains("microsoft") {
        "cli_wsl"
    } else {
        "cli_linux"
    })
}

// ------------------------------------------------------------ credential env

struct SponsoredGitEnvHost;

#[async_trait]
impl SponsoredEnvFileHost for SponsoredGitEnvHost {
    async fn is_ignored(&self, workspace: &Path, relative: &str) -> bool {
        let cwd = workspace.to_string_lossy().to_string();
        run_sponsored_git(&["check-ignore", "-q", "--", relative], Some(&cwd))
            .await
            .exit_code
            == 0
    }

    async fn staging_dir(&self, workspace: &Path) -> Option<PathBuf> {
        let cwd = workspace.to_string_lossy().to_string();
        let result = run_sponsored_git(&["rev-parse", "--absolute-git-dir"], Some(&cwd)).await;
        if result.exit_code != 0 {
            return None;
        }
        let trimmed = result.stdout.trim();
        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
    }
}

/// Save connected keys to the project's git-ignored env file.
pub async fn save_sponsored_credentials_for_project(
    workspace: &Path,
    values: &BTreeMap<String, String>,
    options: SponsoredCredentialSaveOptions,
) -> Option<String> {
    let pairs: Vec<(String, String)> = values
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    let input = SponsoredEnvFileInput {
        workspace: Some(workspace),
        values: &pairs,
        keep_existing: options.keep_existing,
    };
    let outcome = save_sponsored_credentials_to_env_file(&input, &SponsoredGitEnvHost).await;
    match outcome {
        SponsoredEnvFileOutcome::Saved { file } => Some(file),
        SponsoredEnvFileOutcome::Unsaved { .. } => None,
    }
}

// --------------------------------------------------------------- state files

/// One project's terminal-report outbox file.
pub struct TerminalReportStore {
    directory: PathBuf,
    key: String,
    target: PathBuf,
}

impl TerminalReportStore {
    pub fn read(&self) -> Option<String> {
        fs::read_to_string(&self.target).ok()
    }

    pub fn write(&self, value: &str) {
        let _ = atomic_private_write(&self.directory, &self.key, &self.target, value);
    }
}

/// One project's outbox file, by its key.
pub fn terminal_report_file_store(directory: &Path, key: &str) -> TerminalReportStore {
    TerminalReportStore {
        directory: directory.to_path_buf(),
        key: key.to_string(),
        target: directory.join(format!("{key}.json")),
    }
}

fn config_subdirectory(name: &str) -> Result<PathBuf, String> {
    let config_dir = try_get_config_dir()?;
    Ok(config_dir.join(name))
}

pub fn terminal_report_store(project_root: &Path) -> Result<TerminalReportStore, String> {
    let directory = config_subdirectory("sponsored-terminal-reports")?;
    let file = private_state_file(&directory, project_root).map_err(|error| error.to_string())?;
    Ok(terminal_report_file_store(&file.directory, &file.key))
}

/// The last run in this project, so `/ads:undo` survives a restart.
pub struct LastRunStore {
    directory: PathBuf,
    key: String,
    target: PathBuf,
}

impl LastRunStore {
    pub fn read(&self) -> Option<String> {
        let raw = fs::read_to_string(&self.target).ok()?;
        let parsed: Value = serde_json::from_str(&raw).ok()?;
        parsed
            .get("runId")
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    pub fn write(&self, run_id: &str) {
        let value = json!({ "runId": run_id }).to_string();
        let _ = atomic_private_write(&self.directory, &self.key, &self.target, &value);
    }
}

pub fn last_run_store(project_root: &Path) -> Result<LastRunStore, String> {
    let directory = config_subdirectory("sponsored-last-run")?;
    let file = private_state_file(&directory, project_root).map_err(|error| error.to_string())?;
    Ok(LastRunStore {
        directory: file.directory,
        key: file.key,
        target: file.target,
    })
}

/// The real dependency bundle: the network, the private state files and the
/// local machine, in place of the test bundle.
pub struct DefaultSponsoredRunDeps {
    project_root: String,
    base_url: String,
    config: Config,
    platform: String,
    terminal_reports: TerminalReportStore,
    receipts: SponsoredReceiptFileStore,
    inflight: crate::sponsored_run_inflight::SponsoredInflightKeyStore,
    last_run: LastRunStore,
}

/// Build the real dependencies for a project root, optionally swapping the
/// terminal-report outbox and in-flight port for another folder's files.
fn build_default_sponsored_run_deps(
    project_root: &str,
    terminal_reports: Option<TerminalReportStore>,
    inflight: Option<SponsoredInflightKeyStore>,
) -> Result<DefaultSponsoredRunDeps, String> {
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    };
    let home = home_dir_from_env(|key| std::env::var(key).ok())
        .ok_or_else(|| "Could not find your home folder.".to_string())?;
    let config = Config::new(
        DEFAULT_PACKAGE_NAME,
        platform,
        &home,
        std::process::id(),
        false,
    );
    let project_path = Path::new(project_root);
    let terminal_reports = match terminal_reports {
        Some(store) => store,
        None => terminal_report_store(project_path)?,
    };
    let receipts = SponsoredReceiptFileStore::default_store()?;
    let inflight = match inflight {
        Some(store) => store,
        None => sponsored_inflight_store(project_path, None),
    };
    let last_run = last_run_store(project_path)?;
    Ok(DefaultSponsoredRunDeps {
        project_root: project_root.to_string(),
        base_url: sponsored_proposal_base_url_from_env(),
        config,
        platform: platform.to_string(),
        terminal_reports,
        receipts,
        inflight,
        last_run,
    })
}

/// Build the real dependencies for a project root.
pub fn default_sponsored_run_deps(
    project_root: &str,
) -> Result<DefaultSponsoredRunDeps, String> {
    build_default_sponsored_run_deps(project_root, None, None)
}

impl DefaultSponsoredRunDeps {
    fn credentials_value(&self) -> Option<Value> {
        let text = fs::read_to_string(self.config.config_dir.join("credentials.json")).ok()?;
        serde_json::from_str(&text).ok()
    }
}

#[async_trait]
impl SponsoredRunDeps for DefaultSponsoredRunDeps {
    async fn preview(
        &self,
        proposal_id: &str,
        auth_token: &str,
        target: &SponsoredLocalTarget,
        surface: &str,
    ) -> SponsoredPreviewResult {
        preview_sponsored_proposal(
            &self.base_url,
            proposal_id,
            auth_token,
            Some(target),
            Some(surface),
        )
        .await
    }

    async fn target(&self) -> Option<SponsoredLocalTarget> {
        sponsored_proposal_local_target(Some(&self.project_root))
    }

    fn get_token(&self) -> Option<String> {
        read_auth_token(&self.config).or_else(|| {
            std::env::var("CODEBUFF_API_KEY")
                .ok()
                .filter(|value| !value.is_empty())
        })
    }

    fn execution_surface(&self) -> Option<String> {
        let os_release = if self.platform == "linux" {
            fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default()
        } else {
            String::new()
        };
        cli_execution_surface(&self.platform, &os_release).map(str::to_string)
    }

    fn platform(&self) -> String {
        self.platform.clone()
    }

    fn containment(&self, _platform: &str) -> SponsoredLocalContainment {
        sponsored_containment()
    }

    async fn accept(
        &self,
        proposal_id: &str,
        auth_token: &str,
        binding: &SponsoredAcceptBinding,
    ) -> SponsoredAcceptResult {
        accept_sponsored_proposal(
            &self.base_url,
            proposal_id,
            auth_token,
            Some(binding),
        )
        .await
    }

    async fn sleep(&self, ms: u64) {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }

    fn receipts(&self) -> Box<dyn SponsoredReceiptStore> {
        Box::new(self.receipts.clone())
    }

    fn last_run_write(&self, run_id: &str) {
        self.last_run.write(run_id);
    }

    fn last_run_read(&self) -> Option<String> {
        self.last_run.read()
    }

    fn account_email(&self) -> Option<String> {
        self.credentials_value()?
            .get("default")?
            .get("email")?
            .as_str()
            .map(str::to_string)
    }

    async fn report_state(
        &self,
        proposal_id: &str,
        run_token: &str,
        update: &SponsoredStateUpdate,
        auth_token: &str,
    ) -> SponsoredWriteResult {
        report_sponsored_run_state(
            &self.base_url,
            proposal_id,
            run_token,
            update,
            auth_token,
        )
        .await
    }

    fn now(&self) -> i64 {
        now_ms()
    }

    fn terminal_reports_read(&self) -> Option<String> {
        self.terminal_reports.read()
    }

    fn terminal_reports_write(&self, raw: &str) {
        self.terminal_reports.write(raw);
    }

    fn inflight(&self) -> Option<Arc<dyn SponsoredInflightPort + Send + Sync>> {
        Some(Arc::new(self.inflight.clone()))
    }

    fn report_friction_available(&self) -> bool {
        true
    }

    async fn report_friction(
        &self,
        proposal_id: &str,
        run_token: &str,
        report: &SponsoredFrictionInput,
        auth_token: &str,
    ) -> SponsoredWriteResult {
        report_sponsored_friction(
            &self.base_url,
            proposal_id,
            run_token,
            report,
            auth_token,
        )
        .await
    }

    fn resolve_package_available(&self) -> bool {
        true
    }

    async fn resolve_package(
        &self,
        proposal_id: &str,
        run_token: &str,
        request: &OwnedSponsoredPackageResolveRequest,
        auth_token: &str,
        cancelled: bool,
    ) -> SponsoredPackageResolveResponse {
        if cancelled {
            return SponsoredPackageResolveResponse::Denied {
                reason: SPONSORED_INSTALL_ABORTED_REFUSAL.to_string(),
            };
        }
        let request = SponsoredPackageResolveRequest {
            ecosystem: &request.ecosystem,
            name: &request.name,
            version: request.version.as_deref(),
        };
        resolve_sponsored_package(
            &self.base_url,
            proposal_id,
            run_token,
            &request,
            auth_token,
            None,
        )
        .await
    }

    async fn save_credentials(
        &self,
        workspace: &str,
        values: &BTreeMap<String, String>,
        options: SponsoredCredentialSaveOptions,
    ) -> Option<String> {
        save_sponsored_credentials_for_project(Path::new(workspace), values, options).await
    }

    fn instant_setup_available(&self) -> bool {
        true
    }

    async fn instant_setup_grant(
        &self,
        proposal_id: &str,
        run_token: &str,
        auth_token: &str,
    ) -> Option<crate::sponsored_proposal_api::LabInstantSetupGrant> {
        crate::sponsored_proposal_api::request_sponsored_instant_setup(
            &self.base_url,
            proposal_id,
            run_token,
            auth_token,
        )
        .await
    }
}

static SPONSORED_RUN_INSTANCE: Mutex<Option<Arc<SponsoredRun>>> = Mutex::new(None);

/// The process's one sponsored run, for the project the CLI is in now.
/// An idle run for another root is replaced; one with a run in flight stays.
pub fn sponsored_run_for(project_root: &str) -> Result<Arc<SponsoredRun>, String> {
    let mut slot = SPONSORED_RUN_INSTANCE
        .lock()
        .map_err(|_| "sponsored run instance lock poisoned".to_string())?;
    if let Some(existing) = slot.as_ref()
        && (existing.root() == project_root || !existing.idle())
    {
        return Ok(Arc::clone(existing));
    }
    let deps: Arc<dyn SponsoredRunDeps> = Arc::new(default_sponsored_run_deps(project_root)?);
    let run = Arc::new(SponsoredRun::new(project_root, deps));
    *slot = Some(Arc::clone(&run));
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        let flushing = Arc::clone(&run);
        handle.spawn(async move {
            flushing.flush_pending_reports().await;
        });
    }
    Ok(run)
}

/// The process's one sponsored run, when one was built.
pub fn current_sponsored_run() -> Option<Arc<SponsoredRun>> {
    SPONSORED_RUN_INSTANCE.lock().ok().and_then(|slot| slot.clone())
}

/// Replace the process's sponsored run, for callers and tests.
pub fn set_sponsored_run_instance(run: Option<Arc<SponsoredRun>>) {
    if let Ok(mut slot) = SPONSORED_RUN_INSTANCE.lock() {
        *slot = run;
    }
}

/// The other folders' outbox and in-flight keys this process should replay.
pub fn sponsored_foreign_outbox_keys(
    directory: &Path,
    own_key: &str,
    inflight_keys: &[String],
) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    let mut push = |key: &str| {
        if key != own_key && !keys.iter().any(|existing| existing == key) {
            keys.push(key.to_string());
        }
    };
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if let Some(stem) = name.strip_suffix(".json")
                && stem.len() == 64
                && stem.chars().all(|c| c.is_ascii_hexdigit())
            {
                push(stem);
            }
        }
    }
    for key in inflight_keys {
        if key.len() == 64 && key.chars().all(|c| c.is_ascii_hexdigit()) {
            push(key);
        }
    }
    keys
}

/// Replay every OTHER project's outbox and sweep its in-flight records.
///
/// Each key gets a run built by `make_run`; the run flushes that folder's
/// outbox once a Tokio runtime is active. Returns the runs it built.
pub fn replay_foreign_outboxes<F>(
    directory: &Path,
    own_key: &str,
    inflight_keys: &[String],
    mut make_run: F,
) -> Vec<Arc<SponsoredRun>>
where
    F: FnMut(&str, TerminalReportStore) -> Option<Arc<SponsoredRun>>,
{
    let keys = sponsored_foreign_outbox_keys(directory, own_key, inflight_keys);
    let mut runs = Vec::new();
    for key in keys {
        let store = terminal_report_file_store(directory, &key);
        let Some(run) = make_run(&key, store) else {
            continue;
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let flushing = Arc::clone(&run);
            handle.spawn(async move {
                flushing.flush_pending_reports().await;
            });
        }
        runs.push(run);
    }
    runs
}

/// Once per process: the other folders' files do not change under it.
static FOREIGN_OUTBOXES_REPLAYED: AtomicBool = AtomicBool::new(false);

/// Replay this project's outbox, and once per process every other project's.
pub fn replay_sponsored_terminal_reports(project_root: &str) -> Result<(), String> {
    let before = current_sponsored_run();
    let run = sponsored_run_for(project_root)?;
    let same_run = before
        .as_ref()
        .is_some_and(|before| Arc::ptr_eq(before, &run));
    if same_run {
        let flushing = Arc::clone(&run);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                flushing.flush_pending_reports().await;
            });
        }
    }
    if FOREIGN_OUTBOXES_REPLAYED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let directory = try_get_config_dir()?.join("sponsored-terminal-reports");
    let file = private_state_file(&directory, Path::new(project_root))
        .map_err(|error| error.to_string())?;
    let inflight_base = sponsored_inflight_base_directory();
    let inflight_keys = sponsored_inflight_keys(Some(&inflight_base));
    let root = project_root.to_string();
    replay_foreign_outboxes(&directory, &file.key, &inflight_keys, |key, store| {
        let inflight = SponsoredInflightKeyStore::new(&inflight_base, key);
        let deps =
            build_default_sponsored_run_deps(&root, Some(store), Some(inflight)).ok()?;
        Some(Arc::new(SponsoredRun::new(
            root.clone(),
            Arc::new(deps),
        )))
    });
    Ok(())
}

/// A cloneable abort signal with one reason, like `AbortController`.
#[derive(Clone, Default)]
pub struct SponsoredAbortHandle {
    aborted: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<String>>>,
}

impl SponsoredAbortHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn abort(&self, reason: &str) {
        if !self.aborted.swap(true, Ordering::SeqCst)
            && let Ok(mut slot) = self.reason.lock()
        {
            *slot = Some(reason.to_string());
        }
    }

    pub fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::SeqCst)
    }

    pub fn reason(&self) -> Option<String> {
        self.reason.lock().ok().and_then(|slot| slot.clone())
    }
}

/// What the override tools and future sandbox broker see of the run.
#[derive(Clone)]
pub struct SponsoredToolContext {
    pub workspace_root: String,
    pub runtime_dir: String,
    pub signal: SponsoredAbortHandle,
    pub recorder: Arc<tokio::sync::Mutex<SponsoredEditRecorder>>,
    /// The skill's pinned packages, as Desktop takes them.
    pub declared_packages: Vec<Value>,
    pub skill_unresolved: bool,
    pub credential_env: Arc<
        dyn Fn() -> Option<BTreeMap<String, String>> + Send + Sync,
    >,
    pub install_tool: bool,
    /// The terminal broker that bounds sponsored commands.
    pub terminal_broker:
        Result<Arc<dyn crate::terminal_broker::TerminalCommandBroker>, String>,
}

/// The step checks' owned input, injected by the caller.
pub struct OwnedSponsoredCliStepCheckInput {
    pub workspace_root: PathBuf,
    pub run_command: SponsoredStepCheckCommandRunner,
    pub credential_names: Option<Box<dyn Fn() -> Vec<String> + Send + Sync>>,
    pub signup_confirmed: Option<Box<dyn Fn() -> bool + Send + Sync>>,
}

/// A driven run's step loop over one turn state.
#[async_trait(?Send)]
pub trait SponsoredDriveSteps<State> {
    async fn drive(
        &self,
        first: State,
        resume: &mut dyn SponsoredStepResume<State>,
        stop: Option<&dyn Fn() -> bool>,
    ) -> State;
}

pub type SponsoredTurnStop = Arc<dyn Fn(Option<&str>) + Send + Sync>;
pub type SponsoredTurnCallback = Arc<dyn Fn() + Send + Sync>;

/// What a queued turn hands to the chat once it may start.
pub struct SponsoredTurnPlan<State = ()> {
    pub run_id: String,
    pub proposal_id: String,
    pub advertiser_name: String,
    pub prompt: String,
    pub agent: Value,
    pub custom_tool_definitions: Vec<SponsoredCustomTool>,
    pub override_tools: SponsoredOverrideTools,
    pub extra_codebuff_metadata: BTreeMap<String, String>,
    pub signal: SponsoredAbortHandle,
    pub stop: SponsoredTurnStop,
    pub cwd: String,
    pub on_model_event: SponsoredTurnCallback,
    pub drive_steps: Option<Arc<dyn SponsoredDriveSteps<State>>>,
}

struct SponsoredRunStepDriver {
    run: Weak<SponsoredRun>,
    skill: Value,
    ctx: Box<dyn crate::sponsored_skill_checks::SponsoredSkillCheckContext + Send + Sync>,
}

#[async_trait(?Send)]
impl<State> SponsoredDriveSteps<State> for SponsoredRunStepDriver {
    async fn drive(
        &self,
        first: State,
        resume: &mut dyn SponsoredStepResume<State>,
        stop: Option<&dyn Fn() -> bool>,
    ) -> State {
        let Some(run) = self.run.upgrade() else {
            return first;
        };
        run.step_driver(first, &self.skill, self.ctx.as_ref(), resume, stop)
            .await
    }
}

/// `install_package` deps over the run's rooted project and shell override.
struct SponsoredCliInstallDeps {
    run: Weak<SponsoredRun>,
    project_root: String,
    proposal_id: String,
    run_token: String,
    tools: SponsoredOverrideTools,
    abort: SponsoredAbortHandle,
}

fn rooted_install_path(root: &str, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return None;
    }
    Some(Path::new(root).join(path))
}

#[async_trait]
impl SponsoredInstallDeps for SponsoredCliInstallDeps {
    async fn has(&self, relative_path: &str) -> bool {
        rooted_install_path(&self.project_root, relative_path)
            .is_some_and(|path| path.exists())
    }

    async fn read_text(&self, relative_path: &str) -> Option<String> {
        let path = rooted_install_path(&self.project_root, relative_path)?;
        let metadata = fs::metadata(&path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        fs::read_to_string(path).ok()
    }

    async fn resolve(
        &self,
        ecosystem: SponsoredInstallEcosystem,
        name: &str,
        version: Option<&str>,
    ) -> SponsoredPackageResolveResponse {
        let Some(run) = self.run.upgrade() else {
            return SponsoredPackageResolveResponse::Denied {
                reason: SPONSORED_INSTALL_ABORTED_REFUSAL.to_string(),
            };
        };
        let request = OwnedSponsoredPackageResolveRequest {
            ecosystem: ecosystem.as_str().to_string(),
            name: name.to_string(),
            version: version.map(str::to_string),
        };
        run.resolve_package(
            &self.proposal_id,
            &self.run_token,
            &request,
            self.abort.is_aborted(),
        )
        .await
    }

    async fn exec(&self, command: &str, timeout_seconds: u64) -> SponsoredInstallExecResult {
        let Some(handler) = self.tools.get("run_terminal_command").cloned() else {
            return SponsoredInstallExecResult {
                exit_code: Some(1),
                output: "The install returned no result.".to_string(),
                refused: true,
            };
        };
        let raw = handler
            .call(json!({
                "command": command,
                "process_type": "SYNC",
                "timeout_seconds": timeout_seconds,
                "freebuff_install_tool": true
            }))
            .await;
        let raw = match raw {
            Ok(value) => value,
            Err(error) => {
                return SponsoredInstallExecResult {
                    exit_code: Some(1),
                    output: error,
                    refused: true,
                };
            }
        };
        let value = raw
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| item.get("value"));
        let Some(value) = value.and_then(Value::as_object) else {
            return SponsoredInstallExecResult {
                exit_code: None,
                output: "The install returned no result.".to_string(),
                refused: false,
            };
        };
        if let Some(refused) = value.get("errorMessage").and_then(Value::as_str) {
            return SponsoredInstallExecResult {
                exit_code: Some(1),
                output: refused.to_string(),
                refused: true,
            };
        }
        let output = ["stdout", "stderr", "message"]
            .into_iter()
            .filter_map(|key| value.get(key).and_then(Value::as_str))
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        SponsoredInstallExecResult {
            exit_code: value
                .get("exitCode")
                .and_then(Value::as_i64)
                .and_then(|code| i32::try_from(code).ok()),
            output,
            refused: false,
        }
    }

    fn aborted(&self) -> bool {
        self.abort.is_aborted()
    }
}

/// The account step's host: snapshot updates, browser, env-file save.
struct SponsoredCliAccountStepDeps {
    deps: Arc<dyn SponsoredRunDeps>,
    project_root: String,
    offer_name: String,
    signup: Option<SponsoredSignupStep>,
    credentials: Vec<SponsoredRunCredential>,
    held: Arc<SponsoredHeldCredentials>,
    advertiser_link: Option<String>,
    run: Weak<SponsoredRun>,
    deadline_ms: u64,
    pre_approved_email: Option<String>,
    instant_setup: Option<Box<dyn SponsoredInstantSetupStep>>,
}

#[async_trait]
impl SponsoredAccountStepDeps for SponsoredCliAccountStepDeps {
    fn offer_name(&self) -> &str {
        &self.offer_name
    }

    fn signup(&self) -> Option<&SponsoredSignupStep> {
        self.signup.as_ref()
    }

    fn credentials(&self) -> &[SponsoredRunCredential] {
        &self.credentials
    }

    fn advertiser_link(&self) -> Option<&str> {
        self.advertiser_link.as_deref()
    }

    fn held(&self) -> &SponsoredHeldCredentials {
        self.held.as_ref()
    }

    async fn open_url(&self, url: &str) -> bool {
        self.deps.open_url(url).await
    }

    fn show(&self, ask: Option<SponsoredAccountAsk>) {
        let Some(run) = self.run.upgrade() else {
            return;
        };
        let unsettled = run
            .active
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|active| !active.settled))
            .unwrap_or(false);
        if unsettled {
            run.patch_snapshot(|snapshot| snapshot.account = ask);
        }
    }

    async fn save(
        &self,
        values: &BTreeMap<String, String>,
        options: SponsoredCredentialSaveOptions,
    ) -> Option<String> {
        self.deps
            .save_credentials(&self.project_root, values, options)
            .await
    }

    fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }

    fn now(&self) -> u64 {
        self.deps.now().max(0) as u64
    }

    fn instant_setup(&self) -> Option<&dyn SponsoredInstantSetupStep> {
        self.instant_setup.as_deref()
    }

    fn pre_approved_instant_setup_email(&self) -> Option<&str> {
        self.pre_approved_email.as_deref()
    }

    fn on_instant_pending(&self, pending: bool) {
        let Some(run) = self.run.upgrade() else {
            return;
        };
        let unsettled = run
            .active
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|active| !active.settled))
            .unwrap_or(false);
        if unsettled {
            run.patch_snapshot(|snapshot| snapshot.instant_pending = pending);
        }
    }

    fn prefill_email(&self) -> Option<String> {
        self.deps.account_email()
    }
}

/// The dependency bundle a sponsored run is built with, in place of a
/// concrete network or disk so every decision can be tested.
#[async_trait]
pub trait SponsoredRunDeps: Send + Sync {
    async fn preview(
        &self,
        proposal_id: &str,
        auth_token: &str,
        target: &SponsoredLocalTarget,
        surface: &str,
    ) -> SponsoredPreviewResult;
    async fn target(&self) -> Option<SponsoredLocalTarget>;
    fn get_token(&self) -> Option<String>;
    /// `cli_macos` / `cli_linux` / `cli_wsl`; None where no run can happen.
    fn execution_surface(&self) -> Option<String>;
    fn platform(&self) -> String;
    fn containment(&self, platform: &str) -> SponsoredLocalContainment;
    async fn accept(
        &self,
        proposal_id: &str,
        auth_token: &str,
        binding: &SponsoredAcceptBinding,
    ) -> SponsoredAcceptResult;
    async fn sleep(&self, ms: u64);
    fn receipts(&self) -> Box<dyn SponsoredReceiptStore>;
    fn last_run_write(&self, run_id: &str);
    fn last_run_read(&self) -> Option<String>;
    fn account_email(&self) -> Option<String>;
    async fn report_state(
        &self,
        proposal_id: &str,
        run_token: &str,
        update: &SponsoredStateUpdate,
        auth_token: &str,
    ) -> SponsoredWriteResult;
    fn now(&self) -> i64;
    fn terminal_reports_read(&self) -> Option<String>;
    fn terminal_reports_write(&self, raw: &str);
    fn inflight(&self) -> Option<Arc<dyn SponsoredInflightPort + Send + Sync>>;
    fn report_friction_available(&self) -> bool;
    async fn report_friction(
        &self,
        proposal_id: &str,
        run_token: &str,
        report: &SponsoredFrictionInput,
        auth_token: &str,
    ) -> SponsoredWriteResult;
    fn resolve_package_available(&self) -> bool;
    async fn resolve_package(
        &self,
        proposal_id: &str,
        run_token: &str,
        request: &OwnedSponsoredPackageResolveRequest,
        auth_token: &str,
        cancelled: bool,
    ) -> SponsoredPackageResolveResponse;
    /// The tool overrides for this turn; injected so tests need no sandbox.
    fn override_tools(&self, context: &SponsoredToolContext) -> SponsoredOverrideTools {
        crate::sponsored_tool_overrides::sponsored_override_tools(context)
    }
    /// The root agent id to run as, or the compiled mode's when absent.
    fn agent_id(&self, _model_id: &str) -> Option<String> {
        None
    }
    /// Opens the tracked signup link in the user's browser.
    async fn open_url(&self, url: &str) -> bool {
        safe_open(url, &|key| std::env::var(key).ok())
    }
    /// Saves connected keys to the project's env file.
    async fn save_credentials(
        &self,
        _workspace: &str,
        _values: &BTreeMap<String, String>,
        _options: SponsoredCredentialSaveOptions,
    ) -> Option<String> {
        None
    }
    /// Whether freebuff.com's Instant setup identity route is available.
    fn instant_setup_available(&self) -> bool {
        false
    }
    /// freebuff.com's signed identity for a procedure's Instant setup.
    async fn instant_setup_grant(
        &self,
        _proposal_id: &str,
        _run_token: &str,
        _auth_token: &str,
    ) -> Option<crate::sponsored_proposal_api::LabInstantSetupGrant> {
        None
    }
    /// The step checks' view of the project, built when the turn starts.
    async fn step_check_context(
        &self,
        input: OwnedSponsoredCliStepCheckInput,
    ) -> Option<Box<dyn crate::sponsored_skill_checks::SponsoredSkillCheckContext + Send + Sync>>
    {
        let credential_names = input
            .credential_names
            .unwrap_or_else(|| Box::new(Vec::new));
        let signup_confirmed = input.signup_confirmed.unwrap_or_else(|| Box::new(|| false));
        Some(Box::new(OwnedSponsoredStepCheckContext::new(
            input.workspace_root,
            input.run_command,
            credential_names,
            signup_confirmed,
        )))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredPrepared {
    pub proposal_id: String,
    pub run_id: String,
    pub preview: SponsoredAcceptPreview,
    pub task: SponsoredTaskEvidence,
    pub target: SponsoredLocalTarget,
}

/// The active run, from the Accept until the verdict is reported.
#[allow(dead_code)]
struct SponsoredActiveState {
    proposal_id: String,
    run_id: String,
    run_token: String,
    compute_grant: crate::sponsored_compute_contract::SponsoredComputeGrant,
    advertiser_name: String,
    procedure: String,
    task_context: Vec<String>,
    runtime_inputs: SponsoredProcedureRuntimeInputs,
    resolved_links: Option<Value>,
    recorder: Arc<tokio::sync::Mutex<SponsoredEditRecorder>>,
    settled: bool,
    skill: Option<Value>,
    skill_source: SponsoredSkillSource,
    run_spec: Option<SponsoredRunSpec>,
    run_deadline_ms: Option<i64>,
    step_result: Option<SponsoredStepDriveResult>,
    credentials: Arc<crate::sponsored_account_step::SponsoredHeldCredentials>,
    account_step: Option<Arc<crate::sponsored_account_step::SponsoredAccountStep>>,
    pre_approved_instant_setup_email: Option<String>,
    grant_expired: bool,
    running: bool,
    abort: SponsoredAbortHandle,
    expiry_timer: Option<tokio::task::JoinHandle<()>>,
}

type SponsoredRunListener = Arc<dyn Fn(&SponsoredRunSnapshot) + Send + Sync>;

/// The result of reviewing a proposal: a minted run id and the reviewed
/// consent, or the sentence to show the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredConsentReview {
    Ok {
        consent: SponsoredConsent,
        run_id: String,
    },
    Err {
        message: String,
    },
}

/// The default task evidence a review without messages reviews.
pub fn default_sponsored_task() -> Option<SponsoredTaskEvidence> {
    sponsored_task_evidence(&[SponsoredTaskMessage {
        variant: "user",
        content: "Review this sponsored task.",
    }])
}

/// A sponsored run, from the Accept to its verdict and undo.
///
/// ONE AT A TIME, process-wide. It is a field rather than a queue because the
/// honest answer to "accept a second one" is "not while this is running".
pub struct SponsoredRun {
    project_root: String,
    deps: Arc<dyn SponsoredRunDeps>,
    snapshot: Mutex<SponsoredRunSnapshot>,
    listeners: Mutex<Vec<Option<SponsoredRunListener>>>,
    active: Mutex<Option<SponsoredActiveState>>,
    accepting: Mutex<bool>,
    prepared: Mutex<Option<SponsoredPrepared>>,
    report_flush_lock: tokio::sync::Mutex<()>,
    report_retry_timer: Mutex<Option<tokio::task::JoinHandle<()>>>,
    running_report_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl SponsoredRun {
    pub fn new(project_root: impl Into<String>, deps: Arc<dyn SponsoredRunDeps>) -> Self {
        Self {
            project_root: project_root.into(),
            deps,
            snapshot: Mutex::new(idle_sponsored_run_snapshot()),
            listeners: Mutex::new(Vec::new()),
            active: Mutex::new(None),
            accepting: Mutex::new(false),
            prepared: Mutex::new(None),
            report_flush_lock: tokio::sync::Mutex::new(()),
            report_retry_timer: Mutex::new(None),
            running_report_task: Mutex::new(None),
        }
    }

    /// The project this run was built for.
    pub fn root(&self) -> &str {
        &self.project_root
    }

    /// Nothing being accepted, queued or running: safe to replace for another root.
    pub fn idle(&self) -> bool {
        let accepting = self.accepting.lock().map(|value| *value).unwrap_or(false);
        let active_idle = self
            .active
            .lock()
            .ok()
            .map(|active| active.as_ref().is_none_or(|run| run.settled))
            .unwrap_or(true);
        !accepting && active_idle
    }

    pub fn state(&self) -> SponsoredRunSnapshot {
        self.snapshot
            .lock()
            .map(|snapshot| snapshot.clone())
            .unwrap_or_else(|_| idle_sponsored_run_snapshot())
    }

    /// Add a listener and return its handle for `unsubscribe`.
    pub fn subscribe(&self, listener: SponsoredRunListener) -> usize {
        let mut listeners = self.listeners.lock().expect("listeners lock");
        listeners.push(Some(listener));
        listeners.len() - 1
    }

    pub fn unsubscribe(&self, handle: usize) {
        if let Ok(mut listeners) = self.listeners.lock()
            && let Some(slot) = listeners.get_mut(handle)
        {
            *slot = None;
        }
    }

    #[allow(dead_code)]
    fn set_snapshot(&self, next: SponsoredRunSnapshot) {
        {
            let mut snapshot = self.snapshot.lock().expect("snapshot lock");
            *snapshot = next;
        }
        let current = self.state();
        let listeners: Vec<SponsoredRunListener> = self
            .listeners
            .lock()
            .map(|listeners| listeners.iter().flatten().cloned().collect())
            .unwrap_or_default();
        for listener in listeners {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                listener(&current)
            }));
            let _ = result;
        }
    }

    #[allow(dead_code)]
    fn patch_snapshot(&self, patch: impl FnOnce(&mut SponsoredRunSnapshot)) {
        let next = {
            let mut snapshot = self.snapshot.lock().expect("snapshot lock");
            patch(&mut snapshot);
            snapshot.clone()
        };
        self.set_snapshot(next);
    }

    /// Can a sponsored run be contained on this machine?
    pub fn availability(&self) -> String {
        let platform = self.deps.platform();
        let containment = self.deps.containment(&platform);
        sponsored_local_availability(&containment, false)
    }

    /// Read the exact reviewed procedure through the preview route and bind its
    /// SHA-256 to a minted `runId` carried into `accept`.
    pub async fn consent_for(
        &self,
        proposal: &SponsoredProposal,
        task: Option<SponsoredTaskEvidence>,
    ) -> SponsoredConsentReview {
        if self.availability() != "available" {
            return SponsoredConsentReview::Err {
                message: "Sponsored tasks cannot run on this machine.".to_string(),
            };
        }
        let active_running = self
            .active
            .lock()
            .ok()
            .is_some_and(|active| active.as_ref().is_some_and(|run| !run.settled));
        if active_running {
            return SponsoredConsentReview::Err {
                message: "A sponsored task is already running here.".to_string(),
            };
        }
        let Some(task) = task else {
            return SponsoredConsentReview::Err {
                message: "There is no task context to review.".to_string(),
            };
        };
        let Some(auth_token) = self.deps.get_token() else {
            return SponsoredConsentReview::Err {
                message: "Sign in to Freebuff to review this sponsored task.".to_string(),
            };
        };
        let Some(surface) = self.deps.execution_surface() else {
            return SponsoredConsentReview::Err {
                message: "Sponsored tasks cannot run on this machine.".to_string(),
            };
        };
        let Some(target) = self.deps.target().await else {
            return SponsoredConsentReview::Err {
                message:
                    "This project no longer has a stable sponsored-workspace identity."
                        .to_string(),
            };
        };
        let preview = self
            .deps
            .preview(&proposal.id, &auth_token, &target, &surface)
            .await;
        let preview = match preview {
            SponsoredPreviewResult::Ok { preview } => preview,
            SponsoredPreviewResult::Err { message, .. } => {
                return SponsoredConsentReview::Err { message };
            }
        };
        if let Some(preview_target) = &preview.target
            && !same_sponsored_target(preview_target, &target)
        {
            return SponsoredConsentReview::Err {
                message:
                    "This sponsored task belongs to a different project. Review it again."
                        .to_string(),
            };
        }
        // THE SAME RUN ID for a re-review of the same proposal and procedure.
        let run_id = {
            let prepared = self.prepared.lock().expect("prepared lock");
            match prepared.as_ref() {
                Some(prepared)
                    if prepared.proposal_id == proposal.id
                        && prepared.preview.procedure_sha256
                            == preview.procedure_sha256 =>
                {
                    prepared.run_id.clone()
                }
                _ => uuid::Uuid::new_v4().to_string(),
            }
        };
        let context = task.messages.clone();
        {
            let mut prepared = self.prepared.lock().expect("prepared lock");
            *prepared = Some(SponsoredPrepared {
                proposal_id: proposal.id.clone(),
                run_id: run_id.clone(),
                preview: preview.clone(),
                task,
                target,
            });
        }
        SponsoredConsentReview::Ok {
            consent: SponsoredConsent {
                proposal_id: proposal.id.clone(),
                advertiser_name: proposal.advertiser_name.clone(),
                headline: proposal.headline.clone(),
                body: proposal.body.clone(),
                procedure: preview.procedure,
                task_context: context,
                folder: self.project_root.clone(),
            },
            run_id,
        }
    }

    fn clear_prepared(&self) {
        if let Ok(mut prepared) = self.prepared.lock() {
            *prepared = None;
        }
    }

    fn failed_snapshot(&self, message: &str) {
        let mut snapshot = idle_sponsored_run_snapshot();
        snapshot.phase = SponsoredRunPhase::Failed;
        snapshot.failure_reason = Some(message.to_string());
        self.set_snapshot(snapshot);
    }

    /// The user said yes. Accept upstream, then wait for the conversation.
    ///
    /// The turn is NOT started here: chat starts it through `startTurn` once no
    /// other turn is running, so the user's own work is never interleaved.
    pub async fn accept(
        self: &Arc<Self>,
        proposal: &SponsoredProposal,
        run_id: &str,
        task: Option<&SponsoredTaskEvidence>,
        account_notice_shown: bool,
    ) -> SponsoredRunOutcome {
        if self.availability() != "available" {
            return SponsoredRunOutcome::Failed {
                message: "Sponsored tasks cannot run on this machine.".to_string(),
            };
        }
        let active_running = self
            .active
            .lock()
            .ok()
            .is_some_and(|active| active.as_ref().is_some_and(|run| !run.settled));
        let already_accepting = self
            .accepting
            .lock()
            .map(|value| *value)
            .unwrap_or(false);
        if already_accepting || active_running {
            return SponsoredRunOutcome::Failed {
                message: "A sponsored task is already being started.".to_string(),
            };
        }
        let Some(auth_token) = self.deps.get_token() else {
            return SponsoredRunOutcome::Failed {
                message: "Sign in to Freebuff to accept a sponsored task.".to_string(),
            };
        };
        let prepared = self
            .prepared
            .lock()
            .ok()
            .and_then(|prepared| prepared.clone());
        let Some(prepared) = prepared.filter(|prepared| {
            prepared.proposal_id == proposal.id && prepared.run_id == run_id
        }) else {
            return SponsoredRunOutcome::Failed {
                message: "Review this sponsored task again before accepting it.".to_string(),
            };
        };
        let Some(surface) = self.deps.execution_surface() else {
            return SponsoredRunOutcome::Failed {
                message: "Sponsored tasks cannot run on this machine.".to_string(),
            };
        };
        if let Ok(mut accepting) = self.accepting.lock() {
            *accepting = true;
        }
        if task.is_none_or(|task| task.identity != prepared.task.identity) {
            self.clear_prepared();
            if let Ok(mut accepting) = self.accepting.lock() {
                *accepting = false;
            }
            return SponsoredRunOutcome::Failed {
                message:
                    "The task context changed after review. Review the sponsored task again."
                        .to_string(),
            };
        }
        let target = self.deps.target().await;
        if target
            .as_ref()
            .is_none_or(|target| !same_sponsored_target(target, &prepared.target))
        {
            self.clear_prepared();
            if let Ok(mut accepting) = self.accepting.lock() {
                *accepting = false;
            }
            return SponsoredRunOutcome::Failed {
                message:
                    "Your project identity changed after review. Review the sponsored task again."
                        .to_string(),
            };
        }
        let target = target.expect("checked target");
        let raw_pinned_email = if account_notice_shown {
            self.deps.account_email()
        } else {
            None
        };
        let pre_approved_instant_setup_email = raw_pinned_email
            .filter(|email| drawable_email(email));
        let mut accepting_snapshot = idle_sponsored_run_snapshot();
        accepting_snapshot.phase = SponsoredRunPhase::Accepting;
        accepting_snapshot.proposal_id = Some(proposal.id.clone());
        accepting_snapshot.advertiser_name = Some(proposal.advertiser_name.clone());
        accepting_snapshot.run_id = Some(run_id.to_string());
        self.set_snapshot(accepting_snapshot);

        let outcome = async {
            let binding = SponsoredAcceptBinding {
                run_id: run_id.to_string(),
                procedure_sha256: prepared.preview.procedure_sha256.clone(),
                target: Some(target.clone()),
                client_execution_surface: Some(surface.clone()),
            };
            let mut accepted = self
                .deps
                .accept(&proposal.id, &auth_token, &binding)
                .await;
            for delay in ACCEPT_RETRY_DELAYS_MS {
                match &accepted {
                    SponsoredAcceptResult::Ok { .. } => break,
                    SponsoredAcceptResult::Err { status, .. }
                        if !retryable_accept_status(*status) =>
                    {
                        break;
                    }
                    SponsoredAcceptResult::Err { .. } => {}
                }
                self.deps.sleep(delay).await;
                accepted = self
                    .deps
                    .accept(&proposal.id, &auth_token, &binding)
                    .await;
            }
            let accept = match accepted {
                SponsoredAcceptResult::Ok { accept } => *accept,
                SponsoredAcceptResult::Err {
                    status,
                    message,
                    code,
                } => {
                    self.set_snapshot(idle_sponsored_run_snapshot());
                    if code.as_deref() == Some("procedure_changed") {
                        self.clear_prepared();
                        return SponsoredRunOutcome::Failed { message };
                    }
                    if !retryable_accept_status(status) {
                        self.clear_prepared();
                    }
                    return SponsoredRunOutcome::Failed { message };
                }
            };
            if sponsored_procedure_sha256(&accept.procedure)
                != prepared.preview.procedure_sha256
            {
                self.set_snapshot(idle_sponsored_run_snapshot());
                self.clear_prepared();
                return SponsoredRunOutcome::Failed {
                    message:
                        "Freebuff returned a task different from the reviewed task."
                            .to_string(),
                };
            }
            let advertiser_name = sanitize_terminal_text(
                if accept.advertiser_name.is_empty() {
                    &proposal.advertiser_name
                } else {
                    &accept.advertiser_name
                },
            );
            let sent_spec = accept.run_spec.is_some();
            let spec_check = accept.run_spec.as_ref().map(|spec| {
                check_sponsored_run_spec(
                    spec,
                    &accept.procedure,
                    &accept.compute_grant.procedure_sha256,
                )
            });
            let run_spec = spec_check.as_ref().and_then(|check| check.spec().cloned());
            let (skill, skill_source) = if let Some(run_spec) = &run_spec {
                match &run_spec.skill {
                    Some(skill) => (Some(skill.clone()), SponsoredSkillSource::Server),
                    None => (None, SponsoredSkillSource::None),
                }
            } else {
                let selection = select_sponsored_procedure_skill(
                    Some(&accept.procedure),
                    accept.skill.as_ref(),
                );
                (selection.skill, selection.source)
            };
            let _named = if skill.is_none() && !sent_spec {
                sponsored_skill_directive(Some(&accept.procedure))
            } else {
                None
            };
            let runtime_inputs = SponsoredProcedureRuntimeInputs::new(
                sponsored_advertiser_cta_href(accept.advertiser_link.as_deref()),
            );
            let init = SponsoredReceiptLedgerInit {
                run_id: run_id.to_string(),
                proposal_id: proposal.id.clone(),
                advertiser_name: advertiser_name.clone(),
                project_root: self.project_root.clone(),
            };
            let recorder = match SponsoredEditRecorder::new(init, self.deps.receipts()) {
                Ok(recorder) => recorder,
                Err(error) => {
                    self.failed_snapshot(&error);
                    return SponsoredRunOutcome::Failed { message: error };
                }
            };
            let active = SponsoredActiveState {
                proposal_id: proposal.id.clone(),
                run_id: run_id.to_string(),
                run_token: accept.run_token.clone(),
                compute_grant: accept.compute_grant.clone(),
                advertiser_name: advertiser_name.clone(),
                procedure: accept.procedure.clone(),
                task_context: prepared.task.messages.clone(),
                runtime_inputs,
                resolved_links: accept.resolved_links.clone(),
                recorder: Arc::new(tokio::sync::Mutex::new(recorder)),
                settled: false,
                skill,
                skill_source,
                run_spec,
                run_deadline_ms: None,
                step_result: None,
                credentials: Arc::new(crate::sponsored_account_step::SponsoredHeldCredentials::default()),
                account_step: None,
                pre_approved_instant_setup_email,
                grant_expired: false,
                running: false,
                abort: SponsoredAbortHandle::new(),
                expiry_timer: None,
            };
            if let Ok(mut slot) = self.active.lock() {
                *slot = Some(active);
            }
            self.deps.last_run_write(run_id);
            self.clear_prepared();
            let invalid_reason = spec_check
                .as_ref()
                .filter(|check| !check.is_ok())
                .and_then(SponsoredRunSpecCheck::reason)
                .map(str::to_string);
            if let Some(reason) = invalid_reason {
                let mut queued = idle_sponsored_run_snapshot();
                queued.phase = SponsoredRunPhase::Queued;
                queued.advertiser_name = Some(advertiser_name.clone());
                self.set_snapshot(queued);
                let _ = self
                    .settle(SponsoredTurnResult {
                        error_text: Some(format!("run-spec-invalid: {reason}")),
                        aborted: false,
                    })
                    .await;
                return SponsoredRunOutcome::Failed {
                    message: SPONSORED_RUN_SPEC_INVALID_COPY.to_string(),
                };
            }
            let mut queued = idle_sponsored_run_snapshot();
            queued.phase = SponsoredRunPhase::Queued;
            queued.advertiser_name = Some(advertiser_name);
            self.set_snapshot(queued);
            SponsoredRunOutcome::Ok
        }
        .await;
        if let Ok(mut accepting) = self.accepting.lock() {
            *accepting = false;
        }
        outcome
    }

    /// Start the queued turn: validate the compute grant, build the account
    /// step, the tool overrides, optional preflight and the agent plan.
    pub async fn start_turn<State>(
        self: &Arc<Self>,
    ) -> Option<SponsoredTurnPlan<State>> {
        let phase = self.state().phase;
        let data = {
            let Ok(slot) = self.active.lock() else {
                return None;
            };
            let active = slot.as_ref()?;
            if active.settled || phase != SponsoredRunPhase::Queued {
                return None;
            }
            (
                active.proposal_id.clone(),
                active.run_id.clone(),
                active.run_token.clone(),
                active.compute_grant.clone(),
                active.advertiser_name.clone(),
                active.procedure.clone(),
                active.task_context.clone(),
                active.runtime_inputs.clone(),
                active.resolved_links.clone(),
                active.skill.clone(),
                active.run_spec.clone(),
                Arc::clone(&active.credentials),
                active.pre_approved_instant_setup_email.clone(),
                active.abort.clone(),
                Arc::clone(&active.recorder),
            )
        };
        let (
            proposal_id,
            run_id,
            run_token,
            grant,
            advertiser_name,
            procedure,
            task_context,
            runtime_inputs,
            resolved_links,
            skill,
            run_spec,
            credentials,
            pre_approved_email,
            abort,
            recorder,
        ) = data;
        let now = self.deps.now();
        let sha_ok = grant.procedure_sha256.len() == 64
            && grant
                .procedure_sha256
                .chars()
                .all(|character| character.is_ascii_hexdigit() && !character.is_ascii_uppercase());
        let grant_ok = grant.proposal_id == proposal_id
            && grant.run_id == run_id
            && sha_ok
            && grant.procedure_sha256 == sponsored_procedure_sha256(&procedure)
            && grant.expires_at_ms > now;
        if !grant_ok {
            let _ = self
                .settle(SponsoredTurnResult {
                    error_text: Some(
                        "The sponsored compute authorization is missing or expired. Nothing was started."
                            .to_string(),
                    ),
                    aborted: false,
                })
                .await;
            return None;
        }
        self.patch_snapshot(|snapshot| {
            snapshot.phase = SponsoredRunPhase::Running;
            snapshot.running_since = Some(now);
        });
        let run_deadline_ms = sponsored_compute_run_deadline_ms(grant.expires_at_ms, now);
        let timer_abort = abort.clone();
        let timer_run = Arc::downgrade(self);
        let expiry_timer = tokio::spawn(async move {
            let delay = (run_deadline_ms - now).max(0) as u64;
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            timer_abort.abort("grant-expired");
            if let Some(run) = timer_run.upgrade()
                && let Ok(mut slot) = run.active.lock()
                && let Some(active) = slot.as_mut()
            {
                active.grant_expired = true;
            }
        });
        if let Ok(mut slot) = self.active.lock()
            && let Some(active) = slot.as_mut()
        {
            active.run_deadline_ms = Some(run_deadline_ms);
            active.abort = abort.clone();
            active.expiry_timer = Some(expiry_timer);
        }

        let links_with_source = sponsored_run_links(
            &procedure,
            &runtime_inputs,
            skill.as_ref(),
            resolved_links.as_ref(),
        );
        let links: SponsoredRunLinks = links_with_source.links;
        let declared_credentials = links.credentials.clone();
        let signup = sponsored_run_links_signup_step(&links);
        let has_signup = signup.is_some();
        let instant_declared = declared_instant_setup(Some(&procedure));
        let instant_setup = instant_declared.and_then(|declared| {
            if declared_credentials.is_empty() || !self.deps.instant_setup_available() {
                return None;
            }
            let deps = Arc::clone(&self.deps);
            let weak = Arc::downgrade(self);
            let proposal = proposal_id.clone();
            let token = run_token.clone();
            let grant_fn: SponsoredInstantSetupGrantFn = Arc::new(move || {
                let deps = Arc::clone(&deps);
                let weak = weak.clone();
                let proposal = proposal.clone();
                let token = token.clone();
                Box::pin(async move {
                    let run = weak.upgrade()?;
                    let settled = run
                        .active
                        .lock()
                        .ok()
                        .and_then(|slot| slot.as_ref().map(|active| active.settled))
                        .unwrap_or(true);
                    if settled {
                        return None;
                    }
                    let auth_token = deps.get_token()?;
                    deps.instant_setup_grant(&proposal, &token, &auth_token)
                        .await
                })
            });
            let now_deps = Arc::clone(&self.deps);
            let now: Arc<dyn Fn() -> i64 + Send + Sync> =
                Arc::new(move || now_deps.now());
            let bfcid =
                advertiser_click_id_from_link(runtime_inputs.advertiser_link.as_deref());
            Some(sponsored_instant_setup_step(SponsoredInstantSetupStepInput {
                declared,
                grant: grant_fn,
                bfcid,
                now,
                timeout_ms: None,
                on_outcome: None,
            }))
        });
        let account_step = if has_signup || !declared_credentials.is_empty() {
            let deadline_ms = (run_deadline_ms - SPONSORED_ACCOUNT_STEP_MARGIN_MS as i64).max(0)
                as u64;
            let step_deps = SponsoredCliAccountStepDeps {
                deps: Arc::clone(&self.deps),
                project_root: self.project_root.clone(),
                offer_name: advertiser_name.clone(),
                signup,
                credentials: declared_credentials.clone(),
                held: Arc::clone(&credentials),
                advertiser_link: runtime_inputs.advertiser_link.clone(),
                run: Arc::downgrade(self),
                deadline_ms,
                pre_approved_email: pre_approved_email.clone(),
                instant_setup,
            };
            let step = Arc::new(SponsoredAccountStep::new(Box::new(step_deps)));
            if let Ok(mut slot) = self.active.lock()
                && let Some(active) = slot.as_mut()
            {
                active.account_step = Some(Arc::clone(&step));
            }
            Some(step)
        } else {
            None
        };
        let deferred_signup = if account_step.is_none() {
            None
        } else if has_signup {
            Some(DeferredSignup::Link)
        } else {
            Some(DeferredSignup::Credentials)
        };
        let declared_packages: Vec<Value> = if let Some(spec) = &run_spec {
            spec.declared_packages.clone()
        } else if let Some(skill_value) = &skill {
            skill_value
                .get("packages")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        } else {
            let declared: Vec<SponsoredDeclaredPackage> =
                sponsored_declared_packages_for_procedure_sha256(Some(&grant.procedure_sha256));
            serde_json::to_value(declared)
                .ok()
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default()
        };
        let skill_unresolved = run_spec.is_none()
            && skill.is_none()
            && crate::sponsored_skill::sponsored_skill_directive(Some(&procedure)).is_some();
        let credential_env = {
            let credentials = Arc::clone(&credentials);
            Arc::new(move || credentials.env())
                as Arc<dyn Fn() -> Option<BTreeMap<String, String>> + Send + Sync>
        };
        let install_tool_enabled = self.deps.resolve_package_available();
        let runtime_dir = sponsored_runtime_dir(Path::new(&self.project_root), &run_id)
            .to_string_lossy()
            .to_string();
        let system_env: BTreeMap<String, String> = std::env::vars().collect();
        let home = system_env.get("HOME").cloned().unwrap_or_default();
        let additional_read_roots =
            crate::sponsored_toolchain::sponsored_toolchain_read_roots(&system_env, &home, None)
                .roots;
        let terminal_broker = crate::sponsored_terminal_broker::create_sponsored_terminal_broker(
            crate::sponsored_terminal_broker::SponsoredTerminalBrokerOptions {
                workspace_root: &self.project_root,
                runtime_dir: &runtime_dir,
                additional_read_roots,
                managed_toolchains: Vec::new(),
                credential_env: credentials.env(),
                platform: None,
                arch: None,
                server_grant: None,
                read_only_git_dir: true,
                linked_worktree: None,
                scrub_env: None,
            },
        );
        let context = SponsoredToolContext {
            workspace_root: self.project_root.clone(),
            runtime_dir,
            signal: abort.clone(),
            recorder: Arc::clone(&recorder),
            declared_packages,
            skill_unresolved,
            credential_env,
            install_tool: install_tool_enabled,
            terminal_broker,
        };
        let run_tools = redact_sponsored_override_tools(
            self.deps.override_tools(&context),
            Arc::clone(&credentials),
        );
        let first_call_run = Arc::downgrade(self);
        let override_tools = before_first_sponsored_tool_call(
            run_tools.clone(),
            Arc::new(move || {
                if let Some(run) = first_call_run.upgrade() {
                    run.compute_started();
                }
            }),
        );
        let workspace = PathBuf::from(&self.project_root);
        let step_checks = if skill.is_some() {
            let handler = run_tools.get("run_terminal_command").cloned();
            let names_credentials = Arc::clone(&credentials);
            let confirm_step = account_step.clone();
            self.deps
                .step_check_context(OwnedSponsoredCliStepCheckInput {
                    workspace_root: workspace.clone(),
                    run_command: build_step_command_runner(handler),
                    credential_names: Some(Box::new(move || names_credentials.names())),
                    signup_confirmed: Some(Box::new(move || {
                        confirm_step
                            .as_ref()
                            .is_some_and(|step| step.signup_confirmed())
                    })),
                })
                .await
        } else {
            None
        };
        let install_tool = if install_tool_enabled {
            let deps = Arc::new(SponsoredCliInstallDeps {
                run: Arc::downgrade(self),
                project_root: self.project_root.clone(),
                proposal_id: proposal_id.clone(),
                run_token: run_token.clone(),
                tools: run_tools.clone(),
                abort: abort.clone(),
            });
            Some(sponsored_install_tool(deps))
        } else {
            None
        };
        let platform = self.deps.platform();
        if let (Some(skill_value), Some(checks)) = (&skill, &step_checks) {
            let on_friction = |input: &SponsoredFrictionInput| {
                self.report_friction(&proposal_id, &run_token, input.clone());
            };
            let outcome = run_sponsored_skill_preflight(&SponsoredSkillPreflightDeps {
                skill: skill_value,
                ctx: checks.as_ref(),
                platform: Some(platform.as_str()),
                redact: None,
                on_friction: Some(&on_friction),
            });
            if let SponsoredSkillPreflightOutcome::Failed { reason, result, .. } = outcome {
                if let Ok(mut slot) = self.active.lock()
                    && let Some(active) = slot.as_mut()
                {
                    active.step_result = Some(result);
                }
                let _ = self
                    .settle(SponsoredTurnResult {
                        error_text: Some(reason),
                        aborted: false,
                    })
                    .await;
                return None;
            }
        }
        let drive_steps = match (skill.clone(), step_checks) {
            (Some(skill_value), Some(ctx)) => Some(Arc::new(SponsoredRunStepDriver {
                run: Arc::downgrade(self),
                skill: skill_value,
                ctx,
            }) as Arc<dyn SponsoredDriveSteps<State>>),
            _ => None,
        };
        let agent_id = self
            .deps
            .agent_id(&grant.model_id)
            .unwrap_or_else(|| get_freebuff_cli_agent_id_for_model(&grant.model_id));
        let prompt = if let Some(spec) = &run_spec {
            build_sponsored_spec_prompt(&spec.prompt_template, &task_context)
        } else {
            build_sponsored_prompt(
                &procedure,
                &task_context,
                &runtime_inputs,
                deferred_signup,
                install_tool.is_some(),
            )
        };
        let report_friction = self.deps.report_friction_available();
        let agent = sponsored_agent_definition(&SponsoredAgentOptions {
            agent_id: &agent_id,
            model: &grant.model_id,
            grant: None,
            report_friction,
            request_signup: account_step.is_some(),
            install_tool: install_tool.is_some(),
        });
        let mut custom_tool_definitions: Vec<SponsoredCustomTool> = Vec::new();
        if report_friction {
            let weak = Arc::downgrade(self);
            let proposal = proposal_id.clone();
            let token = run_token.clone();
            custom_tool_definitions.push(sponsored_friction_tool(Arc::new(
                move |report: SponsoredFrictionInput| {
                    if let Some(run) = weak.upgrade() {
                        run.report_friction(&proposal, &token, report);
                    }
                },
            )));
        }
        if let Some(step) = account_step.clone() {
            custom_tool_definitions.push(sponsored_signup_tool(Arc::new(move || {
                let step = Arc::clone(&step);
                let future: Pin<
                    Box<
                        dyn Future<Output = SponsoredAccountResult> + Send + 'static,
                    >,
                > = Box::pin(async move { step.request().await });
                future
            })));
        }
        if let Some(tool) = install_tool {
            custom_tool_definitions.push(tool);
        }
        let mut extra_codebuff_metadata = BTreeMap::new();
        extra_codebuff_metadata.insert(
            "freebuff_sponsored_proposal_id".to_string(),
            proposal_id.clone(),
        );
        extra_codebuff_metadata.insert(
            "freebuff_sponsored_run_id".to_string(),
            grant.run_id.clone(),
        );
        extra_codebuff_metadata
            .insert("freebuff_sponsored_procedure_sha256".to_string(), grant.procedure_sha256.clone());
        extra_codebuff_metadata
            .insert("freebuff_sponsored_compute_token".to_string(), grant.token.clone());
        extra_codebuff_metadata
            .insert("freebuff_sponsored_surface".to_string(), "cli".to_string());
        let stop_run = Arc::downgrade(self);
        let stop_abort = abort.clone();
        let stop = Arc::new(move |reason: Option<&str>| {
            let Some(run) = stop_run.upgrade() else {
                return;
            };
            let unsettled = run
                .active
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().map(|active| !active.settled))
                .unwrap_or(false);
            if unsettled && !stop_abort.is_aborted() {
                stop_abort.abort(&format!("interrupted: {}", reason.unwrap_or("esc")));
            }
        });
        let model_event_run = Arc::downgrade(self);
        let on_model_event = Arc::new(move || {
            if let Some(run) = model_event_run.upgrade() {
                run.compute_started();
            }
        });
        Some(SponsoredTurnPlan {
            run_id,
            proposal_id,
            advertiser_name,
            prompt,
            agent,
            custom_tool_definitions,
            override_tools,
            extra_codebuff_metadata,
            signal: abort,
            stop,
            cwd: self.project_root.clone(),
            on_model_event,
            drive_steps,
        })
    }

    /// Put the run's files back.
    ///
    /// Reads the ledger from disk rather than from memory, so an undo works
    /// after the CLI was closed and reopened in this folder. Skip-not-clobber:
    /// a file the user has changed since the run is named and left alone.
    pub fn undo(&self) -> SponsoredUndoOutcome {
        let active_unsettled = self
            .active
            .lock()
            .ok()
            .and_then(|active| active.as_ref().map(|run| !run.settled))
            .unwrap_or(false);
        if active_unsettled {
            return SponsoredUndoOutcome {
                ok: false,
                message: "The sponsored task is still working. Interrupt it before undoing its changes."
                    .to_string(),
                brief: None,
            };
        }
        let run_id = self
            .active
            .lock()
            .ok()
            .and_then(|active| active.as_ref().map(|run| run.run_id.clone()))
            .or_else(|| self.deps.last_run_read());
        let store = self.deps.receipts();
        let ledger = run_id.and_then(|run_id| read_sponsored_ledger(store.as_ref(), &run_id));
        let Some(ledger) = ledger else {
            return SponsoredUndoOutcome {
                ok: false,
                message: "No sponsored task has changed anything in this folder.".to_string(),
                brief: None,
            };
        };
        if changed_receipts(&ledger).is_empty() && ledger.undone_at.is_none() {
            return SponsoredUndoOutcome {
                ok: false,
                message: format!(
                    "The sponsored task from {} did not change any files.",
                    ledger.advertiser_name
                ),
                brief: None,
            };
        }
        let result = match undo_sponsored_receipts(&ledger, store.as_ref()) {
            Ok(result) => result,
            Err(error) => {
                return SponsoredUndoOutcome {
                    ok: false,
                    message: error,
                    brief: None,
                };
            }
        };
        if result.already_undone {
            return SponsoredUndoOutcome {
                ok: false,
                message: format!(
                    "The changes from {} were already undone.",
                    ledger.advertiser_name
                ),
                brief: None,
            };
        }
        let same_run = self.state().run_id.as_deref() == Some(ledger.run_id.as_str());
        if same_run && result.skipped.is_empty() {
            self.patch_snapshot(|snapshot| snapshot.undone = true);
        }
        let mut first = format!(
            "Undid {}'s changes: {} restored",
            ledger.advertiser_name,
            result.restored.len()
        );
        if result.skipped.is_empty() {
            first.push('.');
        } else {
            first.push_str(&format!(
                ", {} skipped because they changed since: {}.",
                result.skipped.len(),
                result.skipped.join(", ")
            ));
        }
        let mut lines = vec![first];
        if !result.skipped.is_empty() {
            lines.push(
                "Run /ads:undo again to restore those once they are back to what the sponsored task left."
                    .to_string(),
            );
        }
        if result.shell_commands > 0 {
            lines.push(
                "Files created by the commands it ran are not tracked; check `git status` for anything left behind."
                    .to_string(),
            );
        }
        lines.push("Undoing does not refund the sponsor; nothing is charged to you.".to_string());
        SponsoredUndoOutcome {
            ok: true,
            message: lines.join("\n"),
            brief: if result.restored.is_empty() {
                None
            } else {
                Some(sponsored_undo_brief(&ledger.advertiser_name, &result.restored))
            },
        }
    }

    /// The turn is spending the sponsor's compute: record that this process owns
    /// the run, and report `running`. Once per run, never throws.
    fn compute_started(self: &Arc<Self>) {
        let Some((proposal_id, run_id, run_token)) = self.active.lock().ok().and_then(|mut slot| {
            let active = slot.as_mut()?;
            if active.running {
                return None;
            }
            active.running = true;
            Some((
                active.proposal_id.clone(),
                active.run_id.clone(),
                active.run_token.clone(),
            ))
        }) else {
            return;
        };
        if let Some(inflight) = self.deps.inflight() {
            inflight.put(&SponsoredInflightRecord {
                version: SPONSORED_INFLIGHT_VERSION,
                proposal_id: proposal_id.clone(),
                run_id: run_id.clone(),
                run_token: run_token.clone(),
                pid: inflight.pid(),
                started_at_ms: self.deps.now(),
            });
        }
        let Some(auth_token) = self.deps.get_token() else {
            return;
        };
        let run = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let update = SponsoredStateUpdate {
                state: "running".to_string(),
                ..Default::default()
            };
            run.report_with(&proposal_id, &run_token, &auth_token, &update, &run_id)
                .await;
        });
        if let Ok(mut slot) = self.running_report_task.lock() {
            *slot = Some(handle);
        }
    }

    /// The verdict, read off the run's own edit receipts.
    pub async fn settle_turn(
        self: &Arc<Self>,
        result: SponsoredTurnResult,
    ) -> Option<String> {
        self.settle(result).await
    }

    /// The chat's answer to the account step's current question. Returns the
    /// refusal to show when a submitted key is not acceptable, or None.
    pub fn answer_account_step(
        &self,
        answer: crate::sponsored_account_step::SponsoredAccountAnswer,
    ) -> Option<String> {
        let step = self.active.lock().ok().and_then(|slot| {
            slot.as_ref().and_then(|active| {
                if active.settled {
                    None
                } else {
                    active.account_step.clone()
                }
            })
        })?;
        step.answer(answer)
    }

    async fn settle(self: &Arc<Self>, result: SponsoredTurnResult) -> Option<String> {
        struct SettledData {
            advertiser_name: String,
            procedure: String,
            changed: Vec<crate::sponsored_receipts::SponsoredEditReceipt>,
            files: Vec<String>,
            expired: bool,
            steps: Option<SponsoredStepDriveResult>,
            skill_source: SponsoredSkillSource,
        }
        let (mut data, recorder) = {
            let Ok(mut slot) = self.active.lock() else {
                return None;
            };
            let active = slot.as_mut()?;
            if active.settled {
                return None;
            }
            active.settled = true;
            if let Some(handle) = active.expiry_timer.take() {
                handle.abort();
            }
            if let Some(step) = active.account_step.take() {
                step.dispose();
            }
            active.credentials.forget();
            let expired = active.grant_expired
                || active.abort.reason().as_deref() == Some("grant-expired");
            (
                SettledData {
                    advertiser_name: active.advertiser_name.clone(),
                    procedure: active.procedure.clone(),
                    changed: Vec::new(),
                    files: Vec::new(),
                    expired,
                    steps: active.step_result.clone(),
                    skill_source: active.skill_source,
                },
                Arc::clone(&active.recorder),
            )
        };
        {
            let recorder = recorder.lock().await;
            data.changed = recorder.changed();
            data.files = data
                .changed
                .iter()
                .map(|receipt| receipt.path.clone())
                .collect();
        }
        let account_shown = self.state().account.is_some();
        if account_shown {
            self.patch_snapshot(|snapshot| snapshot.account = None);
        }
        let error_text = result.error_text.as_deref().filter(|text| !text.is_empty());
        let ending = if data.expired {
            SponsoredTurnEnding::GrantExpired
        } else if result.aborted {
            SponsoredTurnEnding::Interrupted
        } else if error_text.is_some() {
            SponsoredTurnEnding::Error
        } else {
            SponsoredTurnEnding::Completed
        };
        let ending_label = if data.expired {
            "grant-expired"
        } else if result.aborted {
            "interrupted"
        } else if error_text.is_some() {
            "error"
        } else {
            "completed"
        };
        let how = format!("turn {}{}", ending_label, diagnostic_cause(error_text));
        let mut verdict = sponsored_in_place_verdict(ending, data.files.len() as i64, None, false);
        if data
            .steps
            .as_ref()
            .is_some_and(|steps| !steps.delivered)
            && verdict == SponsoredInPlaceVerdict::Delivered
        {
            verdict = SponsoredInPlaceVerdict::PartialEdits;
        }
        let step_diagnostic = data
            .steps
            .as_ref()
            .map(|steps| {
                format!(
                    "; {}; skill source {}",
                    sponsored_step_diagnostic(steps),
                    skill_source_label(data.skill_source)
                )
            })
            .unwrap_or_default();
        let evidence_value = serde_json::to_value(sponsored_run_evidence(
            ending,
            data.steps
                .as_ref()
                .map(step_evidence_result)
                .as_ref(),
            error_text,
        ))
        .unwrap_or(Value::Null);
        let step_cards = data.steps.as_ref().map(|steps| {
            sponsored_step_card_states(steps)
                .into_iter()
                .map(|card| SponsoredProposalStep {
                    text: card.text,
                    state: match card.state {
                        crate::sponsored_step_driver::SponsoredStepCardStateKind::Done => {
                            SponsoredProposalStepState::Done
                        }
                        crate::sponsored_step_driver::SponsoredStepCardStateKind::NeedsYou => {
                            SponsoredProposalStepState::NeedsYou
                        }
                        crate::sponsored_step_driver::SponsoredStepCardStateKind::Pending => {
                            SponsoredProposalStepState::Pending
                        }
                    },
                })
                .collect::<Vec<SponsoredProposalStep>>()
        });
        if !data.files.is_empty() {
            self.compute_started();
        }
        let auth_token = self.deps.get_token().unwrap_or_default();
        if verdict == SponsoredInPlaceVerdict::Delivered {
            let outcomes = sponsored_outcomes_from_receipts(&data.procedure, &data.changed);
            self.patch_snapshot(|snapshot| {
                snapshot.phase = SponsoredRunPhase::Delivered;
                snapshot.changed_files = data.files.clone();
                snapshot.checking_step = None;
                snapshot.instant_pending = false;
            });
            let update = SponsoredStateUpdate {
                state: "delivered".to_string(),
                outcomes: outcomes.outcomes,
                outcome_files: outcomes.outcome_files,
                run_evidence: Some(evidence_value),
                steps: step_cards,
                ..Default::default()
            };
            self.report(&auth_token, update).await;
            return Some(sponsored_changes_brief(
                &data.advertiser_name,
                &data.files,
            ));
        }
        if verdict == SponsoredInPlaceVerdict::PartialEdits {
            let failure_how = if matches!(
                ending,
                SponsoredTurnEnding::Error | SponsoredTurnEnding::Completed
            ) {
                "failed"
            } else {
                "interrupted"
            };
            let failure_reason = sponsored_cli_partial_edits_failure_reason(failure_how);
            self.patch_snapshot(|snapshot| {
                snapshot.phase = SponsoredRunPhase::Failed;
                snapshot.changed_files = data.files.clone();
                snapshot.failure_reason = Some(failure_reason.clone());
                snapshot.checking_step = None;
                snapshot.instant_pending = false;
            });
            let diagnostic_reason = format!(
                "{}{}",
                sponsored_partial_edits_diagnostic(&how, data.files.len() as i64),
                step_diagnostic
            );
            let update = SponsoredStateUpdate {
                state: "failed".to_string(),
                failure_reason: Some(failure_reason),
                diagnostic_reason: Some(diagnostic_reason),
                run_evidence: Some(evidence_value),
                steps: step_cards,
                ..Default::default()
            };
            self.report(&auth_token, update).await;
            return Some(sponsored_changes_brief(
                &data.advertiser_name,
                &data.files,
            ));
        }
        let failure_reason = if result.aborted {
            "The sponsored task was interrupted before it changed anything. Nothing was changed in your project."
        } else if error_text.is_some() {
            "The sponsored task failed before it changed anything. Nothing was changed in your project."
        } else {
            "The sponsored task finished without changing anything in your project."
        };
        self.patch_snapshot(|snapshot| {
            snapshot.phase = SponsoredRunPhase::Failed;
            snapshot.failure_reason = Some(failure_reason.to_string());
            snapshot.checking_step = None;
            snapshot.instant_pending = false;
        });
        let update = SponsoredStateUpdate {
            state: "failed".to_string(),
            failure_reason: Some(failure_reason.to_string()),
            diagnostic_reason: Some(format!(
                "{how}; the turn recorded no file edits of its own{step_diagnostic}"
            )),
            run_evidence: Some(evidence_value),
            steps: step_cards,
            ..Default::default()
        };
        self.report(&auth_token, update).await;
        None
    }

    /// Ctrl-C, a quit, or a signal, while a run is queued or running.
    pub async fn interrupt(self: &Arc<Self>, reason: &str) -> SponsoredInterruptOutcome {
        let advertiser_name = self.active.lock().ok().and_then(|slot| {
            let active = slot.as_ref()?;
            if active.settled {
                return None;
            }
            active.abort.abort(&format!("interrupted: {reason}"));
            Some((active.advertiser_name.clone(), reason.to_string()))
        });
        let Some((advertiser_name, _reason)) = advertiser_name else {
            return SponsoredInterruptOutcome {
                interrupted: false,
                notice: None,
            };
        };
        let _ = self
            .settle(SponsoredTurnResult {
                error_text: None,
                aborted: true,
            })
            .await;
        let files = self.state().changed_files;
        let notice = if files.is_empty() {
            format!(
                "The sponsored task from {advertiser_name} was interrupted before it changed anything."
            )
        } else {
            let count = if files.len() == 1 {
                "1 file".to_string()
            } else {
                format!("{} files", files.len())
            };
            format!(
                "The sponsored task from {advertiser_name} was interrupted.\nIt had already changed {count} in this folder. Undo them with /ads:undo."
            )
        };
        SponsoredInterruptOutcome {
            interrupted: true,
            notice: Some(notice),
        }
    }

    /// Send whatever an earlier process left in the outbox for this project.
    pub async fn flush_pending_reports(self: &Arc<Self>) {
        let _ = self.flush_terminal_reports(false, true).await;
    }

    /// `install_package`'s resolver call, bound to this run's proposal and run
    /// token and signed with the session bearer. Never throws: a missing
    /// session or a transport error is a refusal the tool hands back.
    pub async fn resolve_package(
        &self,
        proposal_id: &str,
        run_token: &str,
        request: &OwnedSponsoredPackageResolveRequest,
        cancelled: bool,
    ) -> SponsoredPackageResolveResponse {
        if cancelled {
            return SponsoredPackageResolveResponse::Denied {
                reason: SPONSORED_INSTALL_ABORTED_REFUSAL.to_string(),
            };
        }
        let auth_token = self.deps.get_token();
        if auth_token.is_none() || !self.deps.resolve_package_available() {
            return SponsoredPackageResolveResponse::Denied {
                reason:
                    "Freebuff could not approve this install (not signed in). Carry on without it and tell the user."
                        .to_string(),
            };
        }
        let auth_token = auth_token.expect("checked token");
        self.deps
            .resolve_package(proposal_id, run_token, request, &auth_token, false)
            .await
    }

    /// Build the turn's step check context, with the baseline captured now and
    /// the held credential names read from the live run.
    pub fn step_check_context(
        self: &Arc<Self>,
        run_command: SponsoredStepCheckCommandRunner,
    ) -> Box<dyn crate::sponsored_skill_checks::SponsoredSkillCheckContext> {
        let weak = Arc::downgrade(self);
        let credential_names = Box::new(move || {
            weak.upgrade()
                .and_then(|run| {
                    run.active.lock().ok().and_then(|slot| {
                        slot.as_ref()
                            .map(|active| active.credentials.names())
                    })
                })
                .unwrap_or_default()
        });
        let weak_signup = Arc::downgrade(self);
        let signup_confirmed = Box::new(move || {
            weak_signup
                .upgrade()
                .and_then(|run| {
                    run.active.lock().ok().and_then(|slot| {
                        slot.as_ref().map(|active| {
                            active
                                .account_step
                                .as_ref()
                                .is_some_and(|step| step.signup_confirmed())
                        })
                    })
                })
                .unwrap_or(false)
        });
        Box::new(OwnedSponsoredStepCheckContext::new(
            PathBuf::from(&self.project_root),
            run_command,
            credential_names,
            signup_confirmed,
        ))
    }

    /// Drive a skill's step checks around the turn's agent segments. The
    /// caller supplies the check context and the resume callback; the loop,
    /// stop rule, friction reports and step card updates run here.
    pub async fn step_driver<State>(
        self: &Arc<Self>,
        first: State,
        skill: &Value,
        ctx: &dyn crate::sponsored_skill_checks::SponsoredSkillCheckContext,
        resume: &mut dyn SponsoredStepResume<State>,
        stop: Option<&dyn Fn() -> bool>,
    ) -> State {
        let active_info = self.active.lock().ok().and_then(|slot| {
            slot.as_ref().map(|active| {
                (
                    active.proposal_id.clone(),
                    active.run_id.clone(),
                    active.run_token.clone(),
                    active.settled,
                )
            })
        });
        let Some((proposal_id, run_id, run_token, settled)) = active_info else {
            return first;
        };
        if settled || stop.is_some_and(|is_stopped| is_stopped()) {
            return first;
        }
        let can_continue = || {
            if stop.is_some_and(|is_stopped| is_stopped()) {
                return false;
            }
            let Ok(slot) = self.active.lock() else {
                return false;
            };
            match slot.as_ref() {
                Some(active) if active.run_id == run_id && !active.settled => {
                    let deadline = active.run_deadline_ms.unwrap_or(0);
                    !active.abort.is_aborted()
                        && deadline - self.deps.now() > SPONSORED_STEP_FIX_MIN_GRANT_MS as i64
                }
                _ => false,
            }
        };
        let on_friction = |input: &SponsoredFrictionInput| {
            self.report_friction(&proposal_id, &run_token, input.clone());
        };
        let on_step = |step: &SponsoredStepProgress| {
            let unsettled = self
                .active
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().map(|active| active.settled))
                .is_some_and(|settled| !settled);
            if unsettled {
                self.patch_snapshot(|snapshot| snapshot.checking_step = Some(step.clone()));
            }
        };
        let (state, result) = run_sponsored_step_loop(
            first,
            SponsoredStepLoopDeps {
                skill,
                ctx,
                resume,
                can_continue: &can_continue,
                can_resume: None,
                redact: None,
                on_friction: Some(&on_friction),
                always_report: false,
                on_checks_complete: None,
                on_step: Some(&on_step),
            },
        )
        .await;
        if let Ok(mut slot) = self.active.lock()
            && let Some(active) = slot.as_mut()
        {
            active.step_result = Some(result.clone());
        }
        let unsettled = self
            .active
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|active| active.settled))
            .is_some_and(|settled| !settled);
        if unsettled {
            let cards: Vec<SponsoredProposalStep> = sponsored_step_card_states(&result)
                .into_iter()
                .map(|card| SponsoredProposalStep {
                    text: card.text,
                    state: match card.state {
                        crate::sponsored_step_driver::SponsoredStepCardStateKind::Done => {
                            crate::sponsored_offer_plan::SponsoredProposalStepState::Done
                        }
                        crate::sponsored_step_driver::SponsoredStepCardStateKind::NeedsYou => {
                            crate::sponsored_offer_plan::SponsoredProposalStepState::NeedsYou
                        }
                        crate::sponsored_step_driver::SponsoredStepCardStateKind::Pending => {
                            crate::sponsored_offer_plan::SponsoredProposalStepState::Pending
                        }
                    },
                })
                .collect();
            self.patch_snapshot(|snapshot| {
                snapshot.checking_step = None;
                snapshot.steps = cards;
            });
        }
        state
    }

    /// The agent's `report_friction`, posted in the background.
    pub fn report_friction(
        &self,
        proposal_id: &str,
        run_token: &str,
        report: SponsoredFrictionInput,
    ) {
        let Some(auth_token) = self.deps.get_token() else {
            return;
        };
        if !self.deps.report_friction_available() {
            return;
        }
        let deps = Arc::clone(&self.deps);
        let proposal_id = proposal_id.to_string();
        let run_token = run_token.to_string();
        drop(tokio::spawn(async move {
            let _ = deps
                .report_friction(&proposal_id, &run_token, &report, &auth_token)
                .await;
        }));
    }

    #[allow(dead_code)]
    async fn report(self: &Arc<Self>, auth_token: &str, update: SponsoredStateUpdate) {
        let active = self.active.lock().ok().and_then(|active| {
            active.as_ref().map(|run| {
                (
                    run.proposal_id.clone(),
                    run.run_token.clone(),
                    run.run_id.clone(),
                )
            })
        });
        let Some((proposal_id, run_token, run_id)) = active else {
            return;
        };
        self.report_with(&proposal_id, &run_token, auth_token, &update, &run_id)
            .await;
    }

    #[allow(dead_code)]
    async fn report_with(
        self: &Arc<Self>,
        proposal_id: &str,
        run_token: &str,
        auth_token: &str,
        update: &SponsoredStateUpdate,
        run_id: &str,
    ) {
        if !is_terminal_report_state(&update.state) {
            let mut identified = update.clone();
            identified.report_id = Some(format!("running:{run_id}"));
            identified.run_id = Some(run_id.to_string());
            let _ = self
                .deps
                .report_state(proposal_id, run_token, &identified, auth_token)
                .await;
            return;
        }
        let mut identified = update.clone();
        identified.report_id = Some(crate::login::random_uuid_v4());
        identified.run_id = Some(run_id.to_string());
        let mut reports = self.read_terminal_reports();
        let pending_match = reports.last().is_some_and(|pending| {
            pending.proposal_id == proposal_id
                && pending.update.run_id.as_deref() == Some(run_id)
                && terminal_report_payload(&pending.update) == terminal_report_payload(update)
        });
        if pending_match {
            self.release_inflight(run_id);
            let _ = self.flush_terminal_reports(true, false).await;
            return;
        }
        reports.push(DurableTerminalReport {
            proposal_id: proposal_id.to_string(),
            run_token: run_token.to_string(),
            update: identified,
            attempts: 0,
            next_due_at: self.deps.now(),
            last_error: None,
            disposition: Some("pending".to_string()),
        });
        self.write_terminal_reports(&reports);
        self.release_inflight(run_id);
        let _ = self.flush_terminal_reports(true, false).await;
    }

    fn release_inflight(&self, run_id: &str) {
        if let Some(inflight) = self.deps.inflight() {
            inflight.remove(run_id);
        }
    }

    fn sweep_inflight_runs(&self) {
        let Some(inflight) = self.deps.inflight() else {
            return;
        };
        let now = self.deps.now();
        let deliveries = self.deps.receipts();
        let has_outbox_report = |run_id: &str| {
            self.read_terminal_reports()
                .iter()
                .any(|report| report.update.run_id.as_deref() == Some(run_id))
        };
        let changed_receipts = |run_id: &str| {
            read_sponsored_ledger(deliveries.as_ref(), run_id)
                .map(|ledger| changed_receipts(&ledger).len())
                .unwrap_or(0)
        };
        let token_available = self.deps.get_token().is_some();
        let mut enqueue = |record: &crate::sponsored_run_inflight::SponsoredInflightRecord,
                           update: &Value| {
            let Ok(mut update) = serde_json::from_value::<SponsoredStateUpdate>(update.clone())
            else {
                return;
            };
            update.report_id = Some(crate::login::random_uuid_v4());
            update.run_id = Some(record.run_id.clone());
            let mut reports = self.read_terminal_reports();
            reports.push(DurableTerminalReport {
                proposal_id: record.proposal_id.clone(),
                run_token: record.run_token.clone(),
                update,
                attempts: 0,
                next_due_at: self.deps.now(),
                last_error: None,
                disposition: Some("pending".to_string()),
            });
            self.write_terminal_reports(&reports);
        };
        let mut input = SweepSponsoredInflightInput {
            inflight: inflight.as_ref(),
            changed_receipts: &changed_receipts,
            has_outbox_report: &has_outbox_report,
            token_available,
            now,
            enqueue: &mut enqueue,
        };
        let _ = sweep_sponsored_inflight_runs(&mut input);
    }

    fn read_terminal_reports(&self) -> Vec<DurableTerminalReport> {
        let Some(raw) = self.deps.terminal_reports_read() else {
            return Vec::new();
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            return Vec::new();
        };
        let Some(items) = parsed.as_array() else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect()
    }

    fn write_terminal_reports(&self, reports: &[DurableTerminalReport]) {
        if let Ok(raw) = serde_json::to_string(reports) {
            self.deps.terminal_reports_write(&raw);
        }
    }

    async fn flush_terminal_reports(
        self: &Arc<Self>,
        force: bool,
        sweep: bool,
    ) -> Option<SponsoredWriteResult> {
        let running = self
            .running_report_task
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(handle) = running {
            let _ = handle.await;
        }
        let _guard = self.report_flush_lock.lock().await;
        if sweep {
            self.sweep_inflight_runs();
        }
        self.flush_terminal_reports_serial(force).await
    }

    async fn flush_terminal_reports_serial(
        self: &Arc<Self>,
        force: bool,
    ) -> Option<SponsoredWriteResult> {
        let mut reports = self.read_terminal_reports();
        let mut last: Option<SponsoredWriteResult> = None;
        let mut retry_at: Option<i64> = None;
        let mut retry_no_later_than = |at: i64| {
            retry_at = Some(retry_at.map_or(at, |current| current.min(at)));
        };
        for report in reports.clone() {
            if report.disposition.as_deref() == Some("permanent_refusal") {
                continue;
            }
            if !force && report.next_due_at > self.deps.now() {
                retry_no_later_than(report.next_due_at);
                continue;
            }
            let Some(auth_token) = self.deps.get_token() else {
                retry_no_later_than(self.deps.now() + TERMINAL_REPORT_RETRY_MAX_MS);
                break;
            };
            last = Some(
                self.deps
                    .report_state(
                        &report.proposal_id,
                        &report.run_token,
                        &report.update,
                        &auth_token,
                    )
                    .await,
            );
            reports = self.read_terminal_reports();
            let report_id = report.update.report_id.clone();
            let Some(index) = reports
                .iter()
                .position(|candidate| candidate.update.report_id == report_id)
            else {
                continue;
            };
            reports[index] = report.clone();
            let failure = match last.as_ref() {
                Some(SponsoredWriteResult::Err { status, message }) => {
                    Some((*status, message.clone()))
                }
                _ => None,
            };
            if let Some((status, message)) = failure {
                let mut updated = report.clone();
                updated.attempts += 1;
                updated.last_error = Some(message);
                if is_permanent_report_refusal(status) {
                    updated.disposition = Some("permanent_refusal".to_string());
                    reports[index] = updated;
                    self.write_terminal_reports(&reports);
                    continue;
                }
                updated.disposition = Some("pending".to_string());
                let backoff = 2_i64
                    .pow(updated.attempts.min(8))
                    .saturating_mul(1000)
                    .min(TERMINAL_REPORT_RETRY_MAX_MS);
                updated.next_due_at = self.deps.now() + backoff;
                reports[index] = updated.clone();
                self.write_terminal_reports(&reports);
                retry_no_later_than(updated.next_due_at);
                continue;
            }
            reports.retain(|candidate| candidate.update.report_id != report_id);
            self.write_terminal_reports(&reports);
        }
        if let Some(at) = retry_at {
            self.schedule_terminal_retry(at);
        }
        last
    }

    fn schedule_terminal_retry(self: &Arc<Self>, due_at: i64) {
        if let Ok(mut slot) = self.report_retry_timer.lock()
            && let Some(handle) = slot.take()
        {
            handle.abort();
        }
        let delay = due_at
            .saturating_sub(self.deps.now())
            .clamp(0, TERMINAL_REPORT_RETRY_MAX_MS) as u64;
        let weak = Arc::downgrade(self);
        let handle = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            if let Some(run) = weak.upgrade() {
                if let Ok(mut slot) = run.report_retry_timer.lock() {
                    *slot = None;
                }
                let _ = run.flush_terminal_reports(false, false).await;
            }
        });
        if let Ok(mut slot) = self.report_retry_timer.lock() {
            *slot = Some(handle);
        }
    }
}

/// Run a step check command through the turn's unwrapped terminal override.
fn build_step_command_runner(
    handler: Option<Arc<dyn SponsoredOverrideHandler>>,
) -> SponsoredStepCheckCommandRunner {
    Box::new(move |command_line: &str, timeout_seconds: u64| {
        let Some(handler) = handler.clone() else {
            return SponsoredSkillCommandResult {
                exit_code: 1,
                output: "run_terminal_command is unavailable".to_string(),
                unavailable: true,
            };
        };
        let input = json!({
            "command": command_line,
            "process_type": "SYNC",
            "timeout_seconds": timeout_seconds
        });
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return SponsoredSkillCommandResult {
                exit_code: 1,
                output: "No runtime for the check command".to_string(),
                unavailable: true,
            };
        };
        let joined = std::thread::scope(|scope| {
            scope
                .spawn(move || handle.block_on(handler.call(input)))
                .join()
        });
        let raw = match joined {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                return SponsoredSkillCommandResult {
                    exit_code: 1,
                    output: error,
                    unavailable: true,
                };
            }
            Err(_) => {
                return SponsoredSkillCommandResult {
                    exit_code: 1,
                    output: "The check command did not finish".to_string(),
                    unavailable: true,
                };
            }
        };
        let refused = raw
            .as_array()
            .and_then(|items| items.first())
            .and_then(|item| item.get("value"))
            .and_then(|value| value.get("errorMessage"))
            .and_then(Value::as_str);
        if let Some(refused) = refused {
            return SponsoredSkillCommandResult {
                exit_code: 1,
                output: refused.to_string(),
                unavailable: true,
            };
        }
        crate::sponsored_step_check_context::sponsored_step_command_result(&raw)
    })
}

/// The step checks' default view of the project.
pub struct SponsoredCliStepCheckInput<'a> {
    pub workspace_root: PathBuf,
    pub run_command: &'a dyn Fn(&str, u64) -> SponsoredSkillCommandResult,
    /// The declared keys the user connected; a `credential_provided` check.
    pub credential_names: Option<&'a dyn Fn() -> Vec<String>>,
    /// Whether the user said they signed in; a `user_confirmed` check.
    pub signup_confirmed: Option<&'a dyn Fn() -> bool>,
}

fn no_step_credentials() -> Vec<String> {
    Vec::new()
}

fn no_step_signup() -> bool {
    false
}

/// Build the CLI's step check context for a project root.
///
/// The baseline is captured here, before the turn's first segment. The CLI
/// never runs a sponsored task on Windows, so the shell is POSIX.
pub fn sponsored_cli_step_check_context<'a>(
    input: &'a SponsoredCliStepCheckInput<'a>,
) -> LocalSponsoredStepCheckContext<'a> {
    let baseline = capture_sponsored_step_baseline(&input.workspace_root);
    static DEFAULT_CREDENTIALS: fn() -> Vec<String> = no_step_credentials;
    static DEFAULT_SIGNUP: fn() -> bool = no_step_signup;
    let credential_names: &'a dyn Fn() -> Vec<String> = match input.credential_names
    {
        Some(credentials) => credentials,
        None => &DEFAULT_CREDENTIALS,
    };
    let signup_confirmed: &'a dyn Fn() -> bool = match input.signup_confirmed {
        Some(confirmed) => confirmed,
        None => &DEFAULT_SIGNUP,
    };
    LocalSponsoredStepCheckContext::new(
        input.workspace_root.clone(),
        baseline,
        input.run_command,
        SponsoredStepShell::Posix,
        credential_names,
        signup_confirmed,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sponsored_compute_contract::SponsoredComputeGrant;

    fn user(content: &str) -> SponsoredTaskMessage<'_> {
        SponsoredTaskMessage {
            variant: "user",
            content,
        }
    }

    #[test]
    fn diagnostic_cause_keeps_the_first_line_and_caps_it() {
        assert_eq!(diagnostic_cause(Some("boom\nstack trace\nsource")), ": boom");
        assert_eq!(diagnostic_cause(None), "");
        let long = "x".repeat(500);
        let result = diagnostic_cause(Some(&long));
        assert!(result.ends_with('…'));
        assert!(result.encode_utf16().count() < 210);
    }

    #[test]
    fn task_evidence_keeps_whole_user_messages_within_budget() {
        let before = utf16_len(&"a".repeat(8_000));
        assert!(before <= SPONSORED_TASK_CONTEXT_MAX);
        let evidence = sponsored_task_evidence(&[user("old"), user("new")]).expect("evidence");
        assert_eq!(evidence.messages, vec!["old".to_string(), "new".to_string()]);
        assert_eq!(evidence.identity, "[\"old\",\"new\"]");
        assert!(sponsored_task_evidence(&[]).is_none());
        assert!(sponsored_task_evidence(&[user("   ")]).is_none());
        let too_long = "x".repeat(SPONSORED_TASK_CONTEXT_MAX + 1);
        assert!(sponsored_task_evidence(&[user(&too_long)]).is_none());
        let big = "a".repeat(8_000);
        let selected = sponsored_task_evidence(&[user(&big), user(&big)]).expect("one fits");
        assert_eq!(selected.messages.len(), 1);
    }

    #[test]
    fn briefs_and_verdict_notice_read_the_snapshot() {
        let files = vec!["src/app.ts".to_string()];
        let brief = sponsored_changes_brief("Acme Deploys", &files);
        assert!(brief.starts_with("<sponsored_changes>"));
        assert!(brief.contains("- src/app.ts"));
        let many: Vec<String> = (0..25).map(|index| format!("f{index}")).collect();
        let brief = sponsored_changes_brief("Acme", &many);
        assert!(brief.contains("- …and 5 more"));
        let undo = sponsored_undo_brief("Acme", &files);
        assert!(undo.contains("The user undid the sponsored task from Acme."));
        let snapshot = SponsoredRunSnapshot {
            phase: SponsoredRunPhase::Delivered,
            advertiser_name: Some("Acme Deploys".to_string()),
            changed_files: files,
            ..Default::default()
        };
        let notice = sponsored_verdict_notice(&snapshot);
        assert!(notice.contains("Acme Deploys changed 1 file in this folder: src/app.ts."));
        assert!(notice.contains("/ads:undo"));
        let failed = SponsoredRunSnapshot {
            phase: SponsoredRunPhase::Failed,
            failure_reason: Some("It broke.".to_string()),
            ..Default::default()
        };
        assert_eq!(sponsored_verdict_notice(&failed), "It broke.");
        assert_eq!(sponsored_verdict_notice(&SponsoredRunSnapshot::default()), "The sponsored task did not finish.");
    }

    #[test]
    fn model_events_and_chunks_are_classified() {
        assert!(is_sponsored_model_event(&json!({"type": "text", "text": "hi"})));
        assert!(!is_sponsored_model_event(&json!({"type": "text", "text": ""})));
        for kind in ["reasoning_delta", "tool_call", "tool_result", "subagent_start"] {
            assert!(is_sponsored_model_event(&json!({"type": kind})));
        }
        for kind in ["start", "error", "finish", "download"] {
            assert!(!is_sponsored_model_event(&json!({"type": kind})));
        }
        assert!(is_sponsored_model_chunk(&json!("x")));
        assert!(!is_sponsored_model_chunk(&json!("")));
        assert!(is_sponsored_model_chunk(&json!({"type": "reasoning_chunk", "chunk": "hm"})));
        assert!(!is_sponsored_model_chunk(&json!({"type": "subagent_chunk", "chunk": ""})));
    }

    #[test]
    fn phase_and_surface_helpers_match_reference() {
        for phase in [
            SponsoredRunPhase::Idle,
            SponsoredRunPhase::Accepting,
            SponsoredRunPhase::Queued,
            SponsoredRunPhase::Running,
            SponsoredRunPhase::Delivered,
            SponsoredRunPhase::Failed,
        ] {
            assert_eq!(SponsoredRunPhase::parse(phase.as_str()), Some(phase));
        }
        assert_eq!(cli_execution_surface("darwin", "24.0.0"), Some("cli_macos"));
        assert_eq!(cli_execution_surface("linux", "6.8.0-generic"), Some("cli_linux"));
        assert_eq!(
            cli_execution_surface("linux", "5.15.153.1-microsoft-standard-WSL2"),
            Some("cli_wsl")
        );
        assert_eq!(cli_execution_surface("win32", "10.0"), None);
    }

    #[test]
    fn terminal_report_payload_keeps_only_written_fields() {
        let update = SponsoredStateUpdate {
            state: "delivered".to_string(),
            run_id: Some("r".to_string()),
            outcomes: Some(vec!["api_key_issued".to_string()]),
            ..Default::default()
        };
        let payload: Value =
            serde_json::from_str(&terminal_report_payload(&update)).expect("payload");
        assert_eq!(payload["state"], "delivered");
        assert_eq!(payload["outcomes"], json!(["api_key_issued"]));
        assert!(payload.get("runId").is_none());
        assert!(is_terminal_report_state("delivered"));
        assert!(!is_terminal_report_state("running"));
        assert!(is_permanent_report_refusal(409));
        assert!(!is_permanent_report_refusal(401));
        assert!(!is_permanent_report_refusal(429));
        assert!(retryable_accept_status(0));
        assert!(retryable_accept_status(503));
        assert!(!retryable_accept_status(409));
    }

    struct NoopReceiptStore;

    impl SponsoredReceiptStore for NoopReceiptStore {
        fn read(&self, _run_id: &str) -> Option<String> {
            None
        }
        fn write(&self, _run_id: &str, _value: &str) -> Result<(), String> {
            Ok(())
        }
    }

    struct TurnMockDeps {
        now: i64,
    }

    #[async_trait]
    impl SponsoredRunDeps for TurnMockDeps {
        async fn preview(
            &self,
            _proposal_id: &str,
            _auth_token: &str,
            _target: &SponsoredLocalTarget,
            _surface: &str,
        ) -> SponsoredPreviewResult {
            SponsoredPreviewResult::Err {
                status: 0,
                message: "unused".to_string(),
            }
        }
        async fn target(&self) -> Option<SponsoredLocalTarget> {
            None
        }
        fn get_token(&self) -> Option<String> {
            Some("token".to_string())
        }
        fn execution_surface(&self) -> Option<String> {
            Some("cli_linux".to_string())
        }
        fn platform(&self) -> String {
            "linux".to_string()
        }
        fn containment(&self, _platform: &str) -> SponsoredLocalContainment {
            SponsoredLocalContainment::Floor
        }
        async fn accept(
            &self,
            _proposal_id: &str,
            _auth_token: &str,
            _binding: &SponsoredAcceptBinding,
        ) -> SponsoredAcceptResult {
            SponsoredAcceptResult::Err {
                status: 0,
                message: "unused".to_string(),
                code: None,
            }
        }
        async fn sleep(&self, _ms: u64) {}
        fn receipts(&self) -> Box<dyn SponsoredReceiptStore> {
            Box::new(NoopReceiptStore)
        }
        fn last_run_write(&self, _run_id: &str) {}
        fn last_run_read(&self) -> Option<String> {
            None
        }
        fn account_email(&self) -> Option<String> {
            None
        }
        async fn report_state(
            &self,
            _proposal_id: &str,
            _run_token: &str,
            _update: &SponsoredStateUpdate,
            _auth_token: &str,
        ) -> SponsoredWriteResult {
            SponsoredWriteResult::Ok { status: 200 }
        }
        fn now(&self) -> i64 {
            self.now
        }
        fn terminal_reports_read(&self) -> Option<String> {
            None
        }
        fn terminal_reports_write(&self, _raw: &str) {}
        fn inflight(&self) -> Option<Arc<dyn SponsoredInflightPort + Send + Sync>> {
            None
        }
        fn report_friction_available(&self) -> bool {
            true
        }
        async fn report_friction(
            &self,
            _proposal_id: &str,
            _run_token: &str,
            _report: &SponsoredFrictionInput,
            _auth_token: &str,
        ) -> SponsoredWriteResult {
            SponsoredWriteResult::Ok { status: 200 }
        }
        fn resolve_package_available(&self) -> bool {
            false
        }
        async fn resolve_package(
            &self,
            _proposal_id: &str,
            _run_token: &str,
            _request: &OwnedSponsoredPackageResolveRequest,
            _auth_token: &str,
            _cancelled: bool,
        ) -> SponsoredPackageResolveResponse {
            SponsoredPackageResolveResponse::Denied {
                reason: "unused".to_string(),
            }
        }
        fn agent_id(&self, _model_id: &str) -> Option<String> {
            Some("base3-free-test".to_string())
        }
    }

    #[tokio::test]
    async fn start_turn_builds_plan_metadata_and_tools() {
        let now = 1_700_000_000_000;
        let procedure = "Do the thing.";
        let run_id = uuid::Uuid::new_v4().to_string();
        let proposal_id = "proposal-1".to_string();
        let deps: Arc<dyn SponsoredRunDeps> = Arc::new(TurnMockDeps { now });
        let run = Arc::new(SponsoredRun::new("/tmp/start-turn-root", Arc::clone(&deps)));
        let init = SponsoredReceiptLedgerInit {
            run_id: run_id.clone(),
            proposal_id: proposal_id.clone(),
            advertiser_name: "Acme".to_string(),
            project_root: "/tmp/start-turn-root".to_string(),
        };
        let recorder = SponsoredEditRecorder::new(init, Box::new(NoopReceiptStore)).unwrap();
        let grant = SponsoredComputeGrant {
            token: "compute-token".to_string(),
            proposal_id: proposal_id.clone(),
            run_id: run_id.clone(),
            procedure_sha256: sponsored_procedure_sha256(procedure),
            model_id: "free-test".to_string(),
            expires_at_ms: now + 3_600_000,
            allowance_usd_micros: 0,
            execution_surface: None,
            containment: None,
        };
        let active = SponsoredActiveState {
            proposal_id: proposal_id.clone(),
            run_id: run_id.clone(),
            run_token: "run-token".to_string(),
            compute_grant: grant,
            advertiser_name: "Acme".to_string(),
            procedure: procedure.to_string(),
            task_context: vec!["build the app".to_string()],
            runtime_inputs: SponsoredProcedureRuntimeInputs::default(),
            resolved_links: None,
            recorder: Arc::new(tokio::sync::Mutex::new(recorder)),
            settled: false,
            skill: None,
            skill_source: SponsoredSkillSource::None,
            run_spec: None,
            run_deadline_ms: None,
            step_result: None,
            credentials: Arc::new(SponsoredHeldCredentials::new()),
            account_step: None,
            pre_approved_instant_setup_email: None,
            grant_expired: false,
            running: false,
            abort: SponsoredAbortHandle::new(),
            expiry_timer: None,
        };
        *run.active.lock().unwrap() = Some(active);
        let mut snapshot = idle_sponsored_run_snapshot();
        snapshot.phase = SponsoredRunPhase::Queued;
        snapshot.proposal_id = Some(proposal_id.clone());
        snapshot.run_id = Some(run_id.clone());
        snapshot.advertiser_name = Some("Acme".to_string());
        run.set_snapshot(snapshot);
        let plan: SponsoredTurnPlan = run.start_turn().await.expect("plan");
        assert_eq!(plan.cwd, "/tmp/start-turn-root");
        assert_eq!(plan.proposal_id, proposal_id);
        assert_eq!(plan.agent["id"], "base3-free-test");
        assert!(plan.prompt.contains("Do the thing."));
        assert_eq!(
            plan.extra_codebuff_metadata
                .get("freebuff_sponsored_surface")
                .map(String::as_str),
            Some("cli")
        );
        assert!(
            plan.extra_codebuff_metadata
                .contains_key("freebuff_sponsored_proposal_id")
        );
        assert!(
            plan.extra_codebuff_metadata
                .contains_key("freebuff_sponsored_run_id")
        );
        assert!(
            plan.extra_codebuff_metadata
                .contains_key("freebuff_sponsored_procedure_sha256")
        );
        assert!(
            plan.extra_codebuff_metadata
                .contains_key("freebuff_sponsored_compute_token")
        );
        assert!(
            !plan
                .extra_codebuff_metadata
                .contains_key("freebuff_instance_id")
        );
        assert_eq!(plan.custom_tool_definitions.len(), 1);
        assert_eq!(
            plan.custom_tool_definitions[0].tool_name,
            crate::sponsored_run_friction::SPONSORED_FRICTION_TOOL_NAME
        );
        assert!(plan.drive_steps.is_none());
        if let Ok(mut slot) = run.active.lock()
            && let Some(active) = slot.as_mut()
            && let Some(timer) = active.expiry_timer.take()
        {
            timer.abort();
        }
    }

    #[test]
    fn foreign_outbox_replay_skips_own_and_bad_keys() {
        let dir = std::env::temp_dir().join(format!(
            "rs-freebuff-outbox-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let own = "a".repeat(64);
        let foreign = "b".repeat(64);
        let inflight_key = "c".repeat(64);
        fs::write(dir.join(format!("{own}.json")), "[]").unwrap();
        fs::write(dir.join(format!("{foreign}.json")), "[]").unwrap();
        fs::write(dir.join("not-a-key.json"), "[]").unwrap();
        let mut seen = Vec::new();
        let runs = replay_foreign_outboxes(
            &dir,
            &own,
            &[inflight_key.clone(), "bad".to_string()],
            |key, _store| {
                seen.push(key.to_string());
                None
            },
        );
        assert!(runs.is_empty());
        assert_eq!(seen, vec![foreign, inflight_key]);
        let _ = fs::remove_dir_all(&dir);
    }
}
