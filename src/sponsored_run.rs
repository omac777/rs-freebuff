//! The CLI's in-place sponsored run: shared helpers and state types.
//! Ported from `cli/src/utils/sponsored-run.ts` (helper layer; the run object
//! follows in a later slice).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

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
    SponsoredAccountAsk, SponsoredCredentialSaveOptions, drawable_email,
};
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
use crate::sponsored_procedure_inputs::SponsoredProcedureRuntimeInputs;
use crate::sponsored_proposal_accept::SponsoredProposal;
use crate::sponsored_proposal_api::{
    SponsoredAcceptBinding, SponsoredAcceptPreview, SponsoredAcceptResult,
    SponsoredPreviewResult, SponsoredStateUpdate,
    sponsored_procedure_sha256,
};
use crate::sponsored_package_resolve::SponsoredPackageResolveResponse;
use crate::sponsored_proposal_view::sponsored_advertiser_cta_href;
use crate::sponsored_install_tool::SPONSORED_INSTALL_ABORTED_REFUSAL;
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
    SponsoredSkillSource, SponsoredStepDriveResult, SponsoredStepLoopDeps, SponsoredStepProgress,
    SponsoredStepResume, run_sponsored_step_loop, select_sponsored_procedure_skill,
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

#[async_trait(?Send)]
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
    recorder: SponsoredEditRecorder,
    settled: bool,
    skill: Option<Value>,
    skill_source: SponsoredSkillSource,
    run_spec: Option<SponsoredRunSpec>,
    run_deadline_ms: Option<i64>,
    step_result: Option<SponsoredStepDriveResult>,
    credentials: crate::sponsored_account_step::SponsoredHeldCredentials,
    account_step: Option<Arc<crate::sponsored_account_step::SponsoredAccountStep>>,
    pre_approved_instant_setup_email: Option<String>,
    grant_expired: bool,
    running: bool,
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
                recorder,
                settled: false,
                skill,
                skill_source,
                run_spec,
                run_deadline_ms: None,
                step_result: None,
                credentials: crate::sponsored_account_step::SponsoredHeldCredentials::default(),
                account_step: None,
                pre_approved_instant_setup_email,
                grant_expired: false,
                running: false,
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
        let data = {
            let Ok(mut slot) = self.active.lock() else {
                return None;
            };
            let active = slot.as_mut()?;
            if active.settled {
                return None;
            }
            active.settled = true;
            if let Some(step) = active.account_step.take() {
                step.dispose();
            }
            active.credentials.forget();
            let changed = active.recorder.changed();
            let files = changed.iter().map(|receipt| receipt.path.clone()).collect();
            SettledData {
                advertiser_name: active.advertiser_name.clone(),
                procedure: active.procedure.clone(),
                changed,
                files,
                expired: active.grant_expired,
                steps: active.step_result.clone(),
                skill_source: active.skill_source,
            }
        };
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
        Box::new(OwnedSponsoredStepCheckContext::new(
            PathBuf::from(&self.project_root),
            run_command,
            credential_names,
            Box::new(|| false),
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
                    deadline - self.deps.now() > SPONSORED_STEP_FIX_MIN_GRANT_MS as i64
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
