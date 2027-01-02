//! The step driver: the harness, not the model, decides when a sponsored
//! skill's steps are done.
//! Ported from `common/src/ads/sponsored-step-driver.ts`.
//!
//! Pure: the caller hands in the check context (its worktree, its sandbox) and
//! how to prompt the agent, so the whole loop runs in tests without a model,
//! a sandbox or a disk.

use std::collections::HashMap;
use std::sync::LazyLock;

use async_trait::async_trait;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::sponsored_run_friction::{SPONSORED_FRICTION_DETAIL_MAX, SponsoredFrictionInput};
use crate::sponsored_run_summary::SPONSORED_RUN_SUMMARY_INSTRUCTION;
use crate::sponsored_skill::{
    DEFAULT_SKILL_MAX_ATTEMPTS, SPONSORED_SKILL_OS, sponsored_skill_directive, sponsored_skill_key,
    sponsored_skill_matches_procedure, sponsored_skill_preflight_checks, sponsored_skill_sha256,
};
use crate::sponsored_skill_checks::{
    SponsoredSkillCheckContext, SponsoredSkillCheckResult, SponsoredSkillCheckStatus,
    SponsoredSkillChecksOutcome, SponsoredSkillCommandResult, SponsoredSkillScriptRun,
    evaluate_sponsored_skill_checks, sponsored_skill_check_feedback,
};
use crate::sponsored_skill_delivery::{
    delivered_sponsored_skill_for_procedure, delivered_sponsored_skill_for_ref,
};
use crate::sponsored_skill_fit::{
    SponsoredRepoFacts, sponsored_repo_facts_files, sponsored_skill_fact_checks_only,
    sponsored_static_check_context,
};
use crate::sponsored_skill_registry::resolve_sponsored_skill;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredStepStatus {
    /// No check failed.
    Passed,
    /// A check still failed after the last fix the driver could ask for.
    Blocked,
    /// Not reached: the walk stopped before this step, and its checks fail.
    NotReached,
    /// A user step whose checks do not pass yet.
    NeedsUser,
}

impl SponsoredStepStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Blocked => "blocked",
            Self::NotReached => "not_reached",
            Self::NeedsUser => "needs_user",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredStepResult {
    /// 1-based, as the rendered procedure numbers it.
    pub number: usize,
    pub id: String,
    pub title: String,
    pub kind: String,
    pub status: SponsoredStepStatus,
    /// How many fix prompts this step was given.
    pub fixes: usize,
    /// The last time its checks ran.
    pub checks: Vec<SponsoredSkillCheckResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredStepDriveResult {
    pub skill: String,
    pub steps: Vec<SponsoredStepResult>,
    /// Every agent and check step passed.
    pub delivered: bool,
    /// Fix prompts sent in all.
    pub fixes: usize,
    /// Why the walk stopped early, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_because: Option<String>,
    /// The skill's preflight (and its `requirements.os`), when it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preflight: Option<Vec<SponsoredSkillCheckResult>>,
}

pub const SPONSORED_STEP_MAX_FIXES_PER_RUN: usize = 6;

/// Where the skill a run drives came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SponsoredSkillSource {
    Bundled,
    Server,
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SponsoredSkillSelection {
    pub skill: Option<Value>,
    pub source: SponsoredSkillSource,
}

fn no_skill() -> SponsoredSkillSelection {
    SponsoredSkillSelection {
        skill: None,
        source: SponsoredSkillSource::None,
    }
}

/// The skill an accepted procedure names, and where it came from.
pub fn select_sponsored_procedure_skill(
    procedure: Option<&str>,
    offered: Option<&Value>,
) -> SponsoredSkillSelection {
    let Some(directive) = sponsored_skill_directive(procedure) else {
        return no_skill();
    };
    let Some(procedure) = procedure else {
        return no_skill();
    };
    let reference = format!("{}@{}", directive.id, directive.version);
    if let Some(bundled) = resolve_sponsored_skill(&reference)
        && sponsored_skill_matches_procedure(&bundled, procedure)
    {
        return SponsoredSkillSelection {
            skill: Some(bundled),
            source: SponsoredSkillSource::Bundled,
        };
    }
    let offered_value = offered.cloned().unwrap_or(Value::Null);
    match delivered_sponsored_skill_for_procedure(&offered_value, Some(procedure)) {
        Some(server) => SponsoredSkillSelection {
            skill: Some(server),
            source: SponsoredSkillSource::Server,
        },
        None => no_skill(),
    }
}

/// The skill an accepted procedure names, or None.
pub fn sponsored_procedure_skill(
    procedure: Option<&str>,
    offered: Option<&Value>,
) -> Option<Value> {
    select_sponsored_procedure_skill(procedure, offered).skill
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredRunSkillRef {
    pub id: String,
    pub version: String,
    pub sha256: String,
}

/// The skill a run record names, held to the hash recorded at accept.
pub fn sponsored_run_skill(
    reference: &SponsoredRunSkillRef,
    stored: Option<&Value>,
) -> Option<Value> {
    let stored_value = stored.cloned().unwrap_or(Value::Null);
    if let Some(kept) = delivered_sponsored_skill_for_ref(
        &stored_value,
        &reference.id,
        &reference.version,
        &reference.sha256,
    ) {
        return Some(kept);
    }
    let key = format!("{}@{}", reference.id, reference.version);
    resolve_sponsored_skill(&key)
        .filter(|skill| sponsored_skill_sha256(skill) == reference.sha256)
}

/// Which step the driver is on, for a progress line. Never affects the walk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredStepProgress {
    pub number: usize,
    pub total: usize,
    pub title: String,
}

/// Run one more segment of the agent's turn with this prompt.
#[async_trait(?Send)]
pub trait SponsoredStepPrompt {
    async fn prompt(&mut self, text: &str) -> bool;
}

/// One more segment of the run's turn. Updates `state` in place on
/// completion and returns true; returns false when it did not complete
/// (the state stays at the last completed segment).
#[async_trait(?Send)]
pub trait SponsoredStepResume<State> {
    async fn resume(&mut self, prompt: &str, state: &mut State) -> bool;
}

pub struct SponsoredStepDriverDeps<'a> {
    pub skill: &'a Value,
    pub ctx: &'a dyn SponsoredSkillCheckContext,
    pub prompt: &'a mut dyn SponsoredStepPrompt,
    /// False once the run is aborted or its compute grant is about to lapse.
    pub can_continue: &'a dyn Fn() -> bool,
    /// The host may close further agent turns while keeping checks enabled.
    pub can_resume: Option<&'a dyn Fn() -> bool>,
    pub max_fixes_per_run: Option<usize>,
    /// Progress only: the step about to be checked.
    pub on_step: Option<&'a dyn Fn(&SponsoredStepProgress)>,
}

struct CheckDeps<'a> {
    skill: &'a Value,
    ctx: &'a dyn SponsoredSkillCheckContext,
}

fn check_checks(
    skill: &Value,
    ctx: &dyn SponsoredSkillCheckContext,
    checks: &[Value],
) -> SponsoredSkillChecksOutcome {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        evaluate_sponsored_skill_checks(checks, ctx, skill)
    })) {
        Ok(outcome) => outcome,
        Err(payload) => {
            // The evaluator never throws for a check's own failure; this is
            // the context failing. A failure, not a pass.
            let detail = payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "check evaluation failed".to_string());
            SponsoredSkillChecksOutcome {
                passed: false,
                results: vec![SponsoredSkillCheckResult {
                    id: "check-error".to_string(),
                    kind: None,
                    label: "Run the checks".to_string(),
                    status: SponsoredSkillCheckStatus::Fail,
                    detail,
                }],
            }
        }
    }
}

fn check(deps: &CheckDeps<'_>, step: &Value) -> SponsoredSkillChecksOutcome {
    let checks: Vec<Value> = step
        .get("checks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    check_checks(deps.skill, deps.ctx, &checks)
}

fn step_max_attempts(step: &Value) -> usize {
    step.get("maxAttempts")
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite() && *number >= 1.0)
        .map(|number| number as usize)
        .unwrap_or(DEFAULT_SKILL_MAX_ATTEMPTS)
}

fn step_str<'a>(step: &'a Value, field: &str) -> &'a str {
    step.get(field).and_then(Value::as_str).unwrap_or("")
}

/// Walk the steps, check each, and have the agent fix what fails.
pub async fn drive_sponsored_skill_steps(
    deps: SponsoredStepDriverDeps<'_>,
) -> SponsoredStepDriveResult {
    let max_per_run = deps
        .max_fixes_per_run
        .unwrap_or(SPONSORED_STEP_MAX_FIXES_PER_RUN);
    let steps: Vec<Value> = deps
        .skill
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total = steps.len();
    let check_deps = CheckDeps {
        skill: deps.skill,
        ctx: deps.ctx,
    };
    let mut results: Vec<SponsoredStepResult> = Vec::new();
    // The fix count at which each step last passed: a later fix may undo it.
    let mut passed_at: HashMap<usize, usize> = HashMap::new();
    let mut fixes: usize = 0;
    let mut walking = true;
    let mut stopped_because: Option<String> = None;

    for (index, step) in steps.iter().enumerate() {
        let number = index + 1;
        let id = step_str(step, "id").to_string();
        let title = step_str(step, "title").to_string();
        let kind = step_str(step, "kind").to_string();
        if let Some(on_step) = deps.on_step {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                on_step(&SponsoredStepProgress {
                    number,
                    total,
                    title: title.clone(),
                });
            }));
        }
        let mut outcome = check(&check_deps, step);

        if kind == "user" {
            results.push(SponsoredStepResult {
                number,
                id,
                title,
                kind,
                status: if outcome.passed {
                    SponsoredStepStatus::Passed
                } else {
                    SponsoredStepStatus::NeedsUser
                },
                fixes: 0,
                checks: outcome.results,
            });
            continue;
        }

        let walking_at_entry = walking;
        // The turn's own work was the first attempt.
        let max_fixes = step_max_attempts(step).saturating_sub(1);
        let mut step_fixes: usize = 0;
        while walking && !outcome.passed {
            if step_fixes >= max_fixes || fixes >= max_per_run {
                break;
            }
            if deps.can_resume.is_some_and(|can_resume| !can_resume()) {
                break;
            }
            if !(deps.can_continue)() {
                walking = false;
                stopped_because = Some("out_of_time".to_string());
                break;
            }
            step_fixes += 1;
            fixes += 1;
            let prompt_text = sponsored_step_fix_prompt(
                step,
                number,
                total,
                &outcome.results,
                step_fixes,
                max_fixes,
            );
            let completed = deps.prompt.prompt(&prompt_text).await;
            if !completed {
                walking = false;
                stopped_because = Some("turn_failed".to_string());
            }
            outcome = check(&check_deps, step);
        }

        if outcome.passed {
            passed_at.insert(number, fixes);
        }
        // Blocked: the driver tried, or would have but the fix budget is spent.
        // Not reached: the walk had already stopped (or ran out of time) first.
        let blocked = step_fixes > 0 || (walking_at_entry && walking);
        results.push(SponsoredStepResult {
            number,
            id,
            title,
            kind,
            status: if outcome.passed {
                SponsoredStepStatus::Passed
            } else if blocked {
                SponsoredStepStatus::Blocked
            } else {
                SponsoredStepStatus::NotReached
            },
            fixes: step_fixes,
            checks: outcome.results,
        });
        if !outcome.passed {
            walking = false;
        }
    }

    for result in results.iter_mut() {
        let Some(&at) = passed_at.get(&result.number) else {
            continue;
        };
        if at == fixes {
            continue;
        }
        let Some(step) = steps.get(result.number - 1) else {
            continue;
        };
        let again = check(&check_deps, step);
        result.checks = again.results;
        if !again.passed {
            result.status = SponsoredStepStatus::Blocked;
        }
    }

    let delivered = results
        .iter()
        .all(|result| result.kind == "user" || result.status == SponsoredStepStatus::Passed);

    SponsoredStepDriveResult {
        skill: sponsored_skill_key(deps.skill),
        steps: results,
        delivered,
        fixes,
        stopped_because,
        preflight: None,
    }
}

pub struct SponsoredStepLoopDeps<'a, State> {
    pub skill: &'a Value,
    pub ctx: &'a dyn SponsoredSkillCheckContext,
    /// One more segment of the run's turn.
    pub resume: &'a mut dyn SponsoredStepResume<State>,
    /// False once the run is aborted or out of time.
    pub can_continue: &'a dyn Fn() -> bool,
    /// See [`SponsoredStepDriverDeps::can_resume`].
    pub can_resume: Option<&'a dyn Fn() -> bool>,
    /// Takes the run's credentials out of command output before the agent reads it.
    pub redact: Option<&'a dyn Fn(&str) -> String>,
    /// A `report_friction` blocker, sent for each step left blocked.
    pub on_friction: Option<&'a dyn Fn(&SponsoredFrictionInput)>,
    /// Ask for an agent closing summary after checks even when no fixes were needed.
    pub always_report: bool,
    /// Persist checked completion before the optional final report segment.
    pub on_checks_complete: Option<&'a dyn Fn(&SponsoredStepDriveResult)>,
    /// Progress only.
    pub on_step: Option<&'a dyn Fn(&SponsoredStepProgress)>,
}

struct LoopPrompt<'a, State> {
    resume: &'a mut dyn SponsoredStepResume<State>,
    state: &'a mut State,
}

#[async_trait(?Send)]
impl<State> SponsoredStepPrompt for LoopPrompt<'_, State> {
    async fn prompt(&mut self, text: &str) -> bool {
        self.resume.resume(text, self.state).await
    }
}

fn identity_redact(text: &str) -> String {
    text.to_string()
}

static COMMAND_FAILED_DETAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bexited\b|could not run").expect("command failed pattern valid")
});

/// The driver run inside a turn, for any runtime: fixes are more segments of
/// the SAME run, and the state it resolves is the last segment that COMPLETED.
pub async fn run_sponsored_step_loop<'a, State>(
    mut state: State,
    deps: SponsoredStepLoopDeps<'a, State>,
) -> (State, SponsoredStepDriveResult) {
    let redact: &dyn Fn(&str) -> String = match deps.redact {
        Some(redact) => redact,
        None => &identity_redact as &dyn Fn(&str) -> String,
    };
    let redacted = RedactedCheckContext {
        inner: deps.ctx,
        redact,
    };

    let result = {
        let mut prompt = LoopPrompt {
            resume: &mut *deps.resume,
            state: &mut state,
        };
        drive_sponsored_skill_steps(SponsoredStepDriverDeps {
            skill: deps.skill,
            ctx: &redacted,
            prompt: &mut prompt,
            can_continue: deps.can_continue,
            can_resume: deps.can_resume,
            max_fixes_per_run: None,
            on_step: deps.on_step,
        })
        .await
    };

    if let Some(on_checks_complete) = deps.on_checks_complete {
        on_checks_complete(&result);
    }

    // The report the user reads must match the checks, not the model's memory.
    if (result.fixes > 0 || deps.always_report)
        && deps.can_resume.is_none_or(|can_resume| can_resume())
        && (deps.can_continue)()
    {
        let report = sponsored_step_report_prompt(&result);
        let _ = deps.resume.resume(&report, &mut state).await;
    }

    for step in &result.steps {
        if step.kind == "user" || step.status != SponsoredStepStatus::Blocked {
            continue;
        }
        let Some(on_friction) = deps.on_friction else {
            continue;
        };
        let category = if step.checks.iter().any(|check| {
            check.status == SponsoredSkillCheckStatus::Fail
                && COMMAND_FAILED_DETAIL.is_match(&check.detail)
        }) {
            "command_failed"
        } else {
            "other"
        };
        let detail = format!(
            "Step check: step {} still failed its checks after {} fix{} by the agent, so Freebuff marked it blocked.",
            step.number,
            step.fixes,
            if step.fixes == 1 { "" } else { "es" }
        );
        on_friction(&SponsoredFrictionInput {
            blocking: true,
            category: category.to_string(),
            detail,
            step: Some(step.number as i64),
        });
    }
    (state, result)
}

/// Command output reaches the agent and the report: redacted first.
struct RedactedCheckContext<'a> {
    inner: &'a dyn SponsoredSkillCheckContext,
    redact: &'a dyn Fn(&str) -> String,
}

impl SponsoredSkillCheckContext for RedactedCheckContext<'_> {
    fn files(&self) -> Vec<String> {
        self.inner.files()
    }

    fn changed_files(&self) -> Vec<String> {
        self.inner.changed_files()
    }

    fn read_file(&self, path: &str) -> Option<String> {
        self.inner.read_file(path)
    }

    fn test_pattern(
        &self,
        pattern: &str,
        flags: Option<&str>,
        text: &str,
    ) -> Option<Option<bool>> {
        self.inner.test_pattern(pattern, flags, text)
    }

    fn run_script(&self, script: &str, timeout_seconds: u64) -> SponsoredSkillScriptRun {
        match self.inner.run_script(script, timeout_seconds) {
            SponsoredSkillScriptRun::Missing => SponsoredSkillScriptRun::Missing,
            SponsoredSkillScriptRun::Completed(out) => {
                SponsoredSkillScriptRun::Completed(SponsoredSkillCommandResult {
                    exit_code: out.exit_code,
                    output: (self.redact)(&out.output),
                    unavailable: out.unavailable,
                })
            }
        }
    }

    fn run_command(
        &self,
        argv: &[String],
        timeout_seconds: u64,
    ) -> SponsoredSkillCommandResult {
        let out = self.inner.run_command(argv, timeout_seconds);
        SponsoredSkillCommandResult {
            exit_code: out.exit_code,
            output: (self.redact)(&out.output),
            unavailable: out.unavailable,
        }
    }

    fn credential_provided(&self, env: &str) -> bool {
        self.inner.credential_provided(env)
    }

    fn user_confirmed(&self, check_id: &str) -> bool {
        self.inner.user_confirmed(check_id)
    }
}

/// The synthetic check a skill's `requirements.os` becomes in its preflight.
pub const SPONSORED_PREFLIGHT_OS_CHECK_ID: &str = "requirements-os";

/// `process.platform` as a skill's `requirements.os` names it, or None.
pub fn sponsored_skill_os(platform: Option<&str>) -> Option<&'static str> {
    let platform = platform?;
    SPONSORED_SKILL_OS
        .iter()
        .copied()
        .find(|candidate| *candidate == platform)
}

pub struct SponsoredSkillPreflightDeps<'a> {
    pub skill: &'a Value,
    /// The same check context the steps are checked over.
    pub ctx: &'a dyn SponsoredSkillCheckContext,
    /// The `process.platform` of where the checks run; unknown skips the
    /// `requirements.os` check.
    pub platform: Option<&'a str>,
    /// Takes the run's credentials out of command output.
    pub redact: Option<&'a dyn Fn(&str) -> String>,
    /// The `report_friction` blocker a failed preflight sends.
    pub on_friction: Option<&'a dyn Fn(&SponsoredFrictionInput)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SponsoredSkillPreflightOutcome {
    Passed {
        checks: Vec<SponsoredSkillCheckResult>,
    },
    Failed {
        checks: Vec<SponsoredSkillCheckResult>,
        /// Names each failed preflight (and a missing path tool's install hint).
        reason: String,
        /// The run's step result: no step reached, stopped by the preflight.
        result: SponsoredStepDriveResult,
    },
}

const PREFLIGHT_DETAIL_CHARS: usize = 200;

static PREFLIGHT_WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("whitespace pattern valid"));

fn slice_utf16(text: &str, max_units: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max_units {
        text.to_string()
    } else {
        String::from_utf16_lossy(&units[..max_units])
    }
}

/// A failed preflight check, as the run's error and friction name it.
fn preflight_failure_line(skill: &Value, failed: &SponsoredSkillCheckResult) -> String {
    // One line: the runs' diagnostics keep only an error's first line.
    let collapsed = PREFLIGHT_WHITESPACE.replace_all(&failed.detail, " ");
    let one_line = collapsed.trim();
    let detail = if one_line.encode_utf16().count() > PREFLIGHT_DETAIL_CHARS {
        format!(
            "{}…",
            slice_utf16(one_line, PREFLIGHT_DETAIL_CHARS - 1)
        )
    } else {
        one_line.to_string()
    };
    let declared = sponsored_skill_preflight_checks(skill)
        .into_iter()
        .find(|check| {
            check.get("id").and_then(Value::as_str) == Some(failed.id.as_str())
                && check.get("kind").and_then(Value::as_str) == Some("command_succeeds")
        });
    let hint = if let Some(declared) = declared {
        let head = declared
            .get("argv")
            .and_then(Value::as_array)
            .and_then(|argv| argv.first())
            .and_then(Value::as_str)
            .unwrap_or("");
        let tool = skill
            .get("tools")
            .and_then(Value::as_array)
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|tool| tool.get("name").and_then(Value::as_str) == Some(head))
            });
        match tool {
            Some(tool) if tool.get("source").and_then(Value::as_str) == Some("path") => {
                format!(
                    " Install `{}`: {}",
                    tool.get("name").and_then(Value::as_str).unwrap_or(""),
                    tool.get("installHint").and_then(Value::as_str).unwrap_or("")
                )
            }
            _ => String::new(),
        }
    } else {
        String::new()
    };
    format!("\"{}\" ({}).{}", failed.label, detail, hint)
}

/// THE PREFLIGHT, run before the agent's first turn: the skill's
/// `requirements.os` against the platform the checks run on, then its
/// `preflight` checks through the same evaluator as the steps.
pub fn run_sponsored_skill_preflight(
    deps: &SponsoredSkillPreflightDeps<'_>,
) -> SponsoredSkillPreflightOutcome {
    let skill = deps.skill;
    let mut checks: Vec<SponsoredSkillCheckResult> = Vec::new();
    let os = sponsored_skill_os(deps.platform);
    let supported: Vec<String> = skill
        .get("requirements")
        .and_then(|requirements| requirements.get("os"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if let Some(os) = os
        && !supported.is_empty()
    {
        let ok = supported.iter().any(|item| item == os);
        checks.push(SponsoredSkillCheckResult {
            id: SPONSORED_PREFLIGHT_OS_CHECK_ID.to_string(),
            kind: None,
            label: format!("Runs on {}", supported.join(" or ")),
            status: if ok {
                SponsoredSkillCheckStatus::Pass
            } else {
                SponsoredSkillCheckStatus::Fail
            },
            detail: if ok {
                format!("this run is on {os}")
            } else {
                format!(
                    "this skill supports {}; this run is on {os}",
                    supported.join(", ")
                )
            },
        });
    }
    let redact: &dyn Fn(&str) -> String = match deps.redact {
        Some(redact) => redact,
        None => &identity_redact as &dyn Fn(&str) -> String,
    };
    let redacted = RedactedCheckContext {
        inner: deps.ctx,
        redact,
    };
    if checks
        .iter()
        .all(|result| result.status != SponsoredSkillCheckStatus::Fail)
    {
        let preflight_checks = sponsored_skill_preflight_checks(skill);
        let outcome = check_checks(skill, &redacted, &preflight_checks);
        checks.extend(outcome.results);
    }
    let failed: Vec<SponsoredSkillCheckResult> = checks
        .iter()
        .filter(|result| result.status == SponsoredSkillCheckStatus::Fail)
        .cloned()
        .collect();
    if failed.is_empty() {
        return SponsoredSkillPreflightOutcome::Passed { checks };
    }

    let reason = format!(
        "Preflight failed before any edit: {}",
        failed
            .iter()
            .map(|result| preflight_failure_line(skill, result))
            .collect::<Vec<_>>()
            .join(" ")
    );
    // A wrong OS or a file/package check is the project not fitting the skill;
    // only a command or script check is a missing toolchain.
    let declared_checks = sponsored_skill_preflight_checks(skill);
    let toolchain_only = failed.iter().all(|result| {
        let declared = declared_checks.iter().find(|check| {
            check.get("id").and_then(Value::as_str) == Some(result.id.as_str())
        });
        matches!(
            declared.and_then(|check| check.get("kind")).and_then(Value::as_str),
            Some("command_succeeds" | "script_passes")
        )
    });
    if let Some(on_friction) = deps.on_friction {
        on_friction(&SponsoredFrictionInput {
            blocking: true,
            category: if toolchain_only {
                "missing_toolchain"
            } else {
                "project_mismatch"
            }
            .to_string(),
            // The server keeps the first SPONSORED_FRICTION_DETAIL_MAX characters.
            detail: slice_utf16(&reason, SPONSORED_FRICTION_DETAIL_MAX),
            step: None,
        });
    }
    let steps: Vec<SponsoredStepResult> = skill
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .enumerate()
                .map(|(index, step)| SponsoredStepResult {
                    number: index + 1,
                    id: step_str(step, "id").to_string(),
                    title: step_str(step, "title").to_string(),
                    kind: step_str(step, "kind").to_string(),
                    status: SponsoredStepStatus::NotReached,
                    fixes: 0,
                    checks: Vec::new(),
                })
                .collect()
        })
        .unwrap_or_default();
    SponsoredSkillPreflightOutcome::Failed {
        checks: checks.clone(),
        reason,
        result: SponsoredStepDriveResult {
            skill: sponsored_skill_key(skill),
            steps,
            delivered: false,
            fixes: 0,
            stopped_because: Some("preflight_failed".to_string()),
            preflight: Some(checks),
        },
    }
}

/// THE PREFLIGHT over repository facts instead of a worktree.
pub fn run_sponsored_skill_preflight_over_facts(
    skill: &Value,
    facts: &SponsoredRepoFacts,
    platform: Option<&str>,
) -> SponsoredSkillPreflightOutcome {
    let reduced = sponsored_skill_fact_checks_only(skill);
    let ctx = sponsored_static_check_context(sponsored_repo_facts_files(facts));
    run_sponsored_skill_preflight(&SponsoredSkillPreflightDeps {
        skill: &reduced,
        ctx: &ctx,
        platform,
        redact: None,
        on_friction: None,
    })
}

/// The run error's opening, as [`run_sponsored_skill_preflight`] writes it.
pub const SPONSORED_PREFLIGHT_FAILED_PREFIX: &str = "Preflight failed before any edit:";

static REFUSAL_OS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"this skill supports [^;]*; this run is on").expect("refusal os pattern valid")
});
static REFUSAL_FIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"no file matches |no (?:changed )?file matching .*? contains |no (?:changed )?file matches |, which must not appear|package\.json is missing|package\.json does not declare|pins [^\s]+ below >=|declares [a-z0-9_]+=",
    )
    .expect("refusal fit pattern valid")
});
static REFUSAL_COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"could not run |exited -?(?:\d+|n)\b|has no [a-z]+ script")
        .expect("refusal command pattern valid")
});

/// What a preflight refusal was, read back from its run error.
pub fn sponsored_preflight_refusal_kind(text: Option<&str>) -> Option<&'static str> {
    let text = text.filter(|text| !text.is_empty())?;
    let lower = text.to_lowercase();
    let prefix = SPONSORED_PREFLIGHT_FAILED_PREFIX.to_lowercase();
    let at = lower.find(&prefix)?;
    let body = &lower[at..];
    if REFUSAL_OS.is_match(body) {
        return Some("os");
    }
    if REFUSAL_FIT.is_match(body) {
        return Some("fit");
    }
    if REFUSAL_COMMAND.is_match(body) {
        return Some("command");
    }
    // A preflight refusal whose detail was cut: the project did not pass a
    // check before any edit, which is a fit question first.
    Some("fit")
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

fn js_trim(text: &str) -> &str {
    text.trim_matches(js_is_whitespace)
}

/// What the agent reads when a step's checks failed.
pub fn sponsored_step_fix_prompt(
    step: &Value,
    number: usize,
    total: usize,
    results: &[SponsoredSkillCheckResult],
    attempt: usize,
    max_attempts: usize,
) -> String {
    let title = step_str(step, "title");
    let instructions = js_trim(step_str(step, "instructions"));
    let mut lines: Vec<String> = vec![
        format!("Freebuff checked step {number} of {total} with code, and it is not done yet."),
        String::new(),
        format!("Step {number}: {title}"),
    ];
    if !instructions.is_empty() {
        lines.push(instructions.to_string());
    }
    lines.push(String::new());
    lines.push(sponsored_skill_check_feedback(results));
    lines.push(String::new());
    lines.push(format!(
        "Work only on step {number}: do not redo other steps and do not write the final report yet. This is fix {attempt} of {max_attempts} for this step."
    ));
    lines.push(
        "If it cannot pass without something only the user can provide (an account, a key, a login), call report_friction with blocking true and stop instead of working around it.".to_string(),
    );
    lines.join("\n")
}

fn status_line(status: SponsoredStepStatus) -> &'static str {
    match status {
        SponsoredStepStatus::Passed => "done (its checks passed)",
        SponsoredStepStatus::Blocked => "NOT done: a check still fails",
        SponsoredStepStatus::NotReached => "NOT done: not reached, an earlier step is blocked",
        SponsoredStepStatus::NeedsUser => "needs the user",
    }
}

/// The run's last prompt after any fixes: the report it writes has to match
/// what the checks found, not what the model remembers trying.
pub fn sponsored_step_report_prompt(result: &SponsoredStepDriveResult) -> String {
    let mut lines: Vec<String> = vec![
        "Freebuff has now checked every step of the procedure with code:".to_string(),
    ];
    for step in &result.steps {
        lines.push(format!(
            "- Step {}: {}",
            step.number,
            status_line(step.status)
        ));
    }
    lines.push(String::new());
    lines.push(SPONSORED_RUN_SUMMARY_INSTRUCTION.to_string());
    lines.push(
        "Make no more changes. Write your final report in the format the task asked for. Report a step as done only if it is done above; for each step that is not, say plainly what is still needed.".to_string(),
    );
    lines.join("\n")
}

/// One operator line: the tally, then each step that is not done.
pub fn sponsored_step_diagnostic(result: &SponsoredStepDriveResult) -> String {
    let open: Vec<&SponsoredStepResult> = result
        .steps
        .iter()
        .filter(|step| step.kind != "user" && step.status != SponsoredStepStatus::Passed)
        .collect();
    let done = result
        .steps
        .iter()
        .filter(|step| step.status == SponsoredStepStatus::Passed)
        .count();
    let stopped = result
        .stopped_because
        .as_ref()
        .map_or_else(String::new, |reason| format!(" (stopped: {reason})"));
    let head = format!(
        "step checks ({}): {done}/{} ok after {} fix{}{stopped}",
        result.skill,
        result.steps.len(),
        result.fixes,
        if result.fixes == 1 { "" } else { "es" }
    );
    let mut parts: Vec<String> = vec![head];
    if let Some(preflight) = &result.preflight {
        for check in preflight
            .iter()
            .filter(|check| check.status == SponsoredSkillCheckStatus::Fail)
        {
            parts.push(format!("preflight {} failed", check.id));
        }
    }
    for step in open {
        parts.push(format!("step {} {}", step.number, step.status.as_str()));
    }
    parts.join("; ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredStepCardStateKind {
    Done,
    NeedsYou,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredStepCardState {
    pub text: String,
    pub state: SponsoredStepCardStateKind,
}

/// The run card's step states, from the checks: passed is `done`, a user step
/// is `needs_you`, and anything else is still `pending`.
pub fn sponsored_step_card_states(result: &SponsoredStepDriveResult) -> Vec<SponsoredStepCardState> {
    result
        .steps
        .iter()
        .map(|step| SponsoredStepCardState {
            text: step.title.clone(),
            state: match step.status {
                SponsoredStepStatus::Passed => SponsoredStepCardStateKind::Done,
                SponsoredStepStatus::NeedsUser => SponsoredStepCardStateKind::NeedsYou,
                _ => SponsoredStepCardStateKind::Pending,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    struct CountingPrompt {
        calls: usize,
    }

    #[async_trait(?Send)]
    impl SponsoredStepPrompt for CountingPrompt {
        async fn prompt(&mut self, _text: &str) -> bool {
            self.calls += 1;
            true
        }
    }

    fn static_ctx() -> impl SponsoredSkillCheckContext {
        let mut files = BTreeMap::new();
        files.insert("src/app.ts".to_string(), "hello".to_string());
        sponsored_static_check_context(files)
    }

    fn skill() -> Value {
        json!({
            "id": "acme",
            "version": "1.0.0",
            "advertiser": "acme",
            "goal": "signup",
            "requirements": { "os": ["darwin", "linux"] },
            "preflight": [],
            "steps": [
                {
                    "id": "build",
                    "kind": "agent",
                    "title": "Build",
                    "instructions": "Do it",
                    "maxAttempts": 2,
                    "checks": [
                        { "id": "exists", "label": "exists", "kind": "file_exists", "path": "src/app.ts" }
                    ]
                }
            ]
        })
    }

    #[tokio::test]
    async fn passing_step_is_delivered_without_fix() {
        let skill = skill();
        let ctx = static_ctx();
        let mut prompt = CountingPrompt { calls: 0 };
        let result = drive_sponsored_skill_steps(SponsoredStepDriverDeps {
            skill: &skill,
            ctx: &ctx,
            prompt: &mut prompt,
            can_continue: &|| true,
            can_resume: None,
            max_fixes_per_run: None,
            on_step: None,
        })
        .await;
        assert!(result.delivered);
        assert_eq!(result.fixes, 0);
        assert_eq!(prompt.calls, 0);
        assert_eq!(result.skill, "acme@1.0.0");
        assert_eq!(result.steps[0].status, SponsoredStepStatus::Passed);
    }

    #[tokio::test]
    async fn failing_step_gets_fixes_and_is_blocked() {
        let mut skill = skill();
        skill["steps"][0]["checks"][0]["path"] = json!("missing.ts");
        let ctx = static_ctx();
        let mut prompt = CountingPrompt { calls: 0 };
        let result = drive_sponsored_skill_steps(SponsoredStepDriverDeps {
            skill: &skill,
            ctx: &ctx,
            prompt: &mut prompt,
            can_continue: &|| true,
            can_resume: None,
            max_fixes_per_run: None,
            on_step: None,
        })
        .await;
        assert!(!result.delivered);
        assert_eq!(result.fixes, 1);
        assert_eq!(prompt.calls, 1);
        assert_eq!(result.steps[0].status, SponsoredStepStatus::Blocked);
        assert_eq!(result.steps[0].fixes, 1);
    }

    #[test]
    fn preflight_os_refusal_is_os() {
        let skill = skill();
        let ctx = static_ctx();
        let outcome = run_sponsored_skill_preflight(&SponsoredSkillPreflightDeps {
            skill: &skill,
            ctx: &ctx,
            platform: Some("win32"),
            redact: None,
            on_friction: None,
        });
        let SponsoredSkillPreflightOutcome::Failed { reason, result, .. } = outcome else {
            panic!("expected failed preflight");
        };
        assert!(reason.starts_with(SPONSORED_PREFLIGHT_FAILED_PREFIX));
        assert_eq!(sponsored_preflight_refusal_kind(Some(&reason)), Some("os"));
        assert_eq!(result.stopped_because.as_deref(), Some("preflight_failed"));
        assert_eq!(result.steps[0].status, SponsoredStepStatus::NotReached);
    }

    #[test]
    fn report_prompt_and_diagnostic_read_statuses() {
        let result = SponsoredStepDriveResult {
            skill: "acme@1.0.0".to_string(),
            steps: vec![
                SponsoredStepResult {
                    number: 1,
                    id: "build".to_string(),
                    title: "Build".to_string(),
                    kind: "agent".to_string(),
                    status: SponsoredStepStatus::Passed,
                    fixes: 0,
                    checks: Vec::new(),
                },
                SponsoredStepResult {
                    number: 2,
                    id: "blocked".to_string(),
                    title: "Blocked".to_string(),
                    kind: "agent".to_string(),
                    status: SponsoredStepStatus::Blocked,
                    fixes: 1,
                    checks: Vec::new(),
                },
            ],
            delivered: false,
            fixes: 1,
            stopped_because: None,
            preflight: None,
        };
        let report = sponsored_step_report_prompt(&result);
        assert!(report.contains("- Step 2: NOT done: a check still fails"));
        let diagnostic = sponsored_step_diagnostic(&result);
        assert!(diagnostic.starts_with("step checks (acme@1.0.0): 1/2 ok after 1 fix"));
        assert!(diagnostic.contains("step 2 blocked"));
        let cards = sponsored_step_card_states(&result);
        assert_eq!(cards[0].state, SponsoredStepCardStateKind::Done);
        assert_eq!(cards[1].state, SponsoredStepCardStateKind::Pending);
    }
}
