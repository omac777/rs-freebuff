//! Sponsored proposals — the channel logic, with no surface attached.
//! Ported from `common/src/ads/sponsored-proposal-view.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ad_creative_safety::sanitize_ad_url;
use crate::sponsored_offer_plan::{
    sponsored_offer_plan_from_wire, SponsoredOfferPlan, SponsoredProposalState,
    SponsoredProposalStepState,
};
use crate::sponsored_procedure_steps::{
    format_sponsored_step_count, sponsored_done_step_count, SponsoredStepState,
};

pub use crate::sponsored_offer_plan::{SponsoredProposalState as ProposalState, SponsoredProposalStepState as ProposalStepState};

/// Plain words for what is happening to the user's project.
pub fn sponsored_state_title(state: SponsoredProposalState) -> &'static str {
    match state {
        SponsoredProposalState::Offered => "Sponsored offer",
        SponsoredProposalState::Accepted => "Getting started…",
        SponsoredProposalState::Running => "Setting it up…",
        SponsoredProposalState::Committed => "Done — committed to its own branch",
        SponsoredProposalState::Delivered => "Done — the changes are in your files",
        SponsoredProposalState::Landed => "Done — pull request opened",
        SponsoredProposalState::Failed => "Couldn’t finish the setup",
        SponsoredProposalState::Merged => "Done — pull request merged",
    }
}

pub fn sponsored_state_is_terminal(state: SponsoredProposalState) -> bool {
    matches!(
        state,
        SponsoredProposalState::Committed
            | SponsoredProposalState::Delivered
            | SponsoredProposalState::Landed
            | SponsoredProposalState::Failed
            | SponsoredProposalState::Merged
    )
}

/// Does this card owe the user a verdict it does not have yet?
pub fn sponsored_proposal_awaits_verdict(
    state: SponsoredProposalState,
    run_started: bool,
) -> bool {
    if sponsored_state_is_terminal(state) {
        return false;
    }
    run_started || state != SponsoredProposalState::Offered
}

pub fn is_sponsored_proposal_step_state(value: Option<&str>) -> bool {
    value.is_some_and(|value| SponsoredProposalStepState::parse(value).is_some())
}

impl SponsoredProposalState {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "offered" => Some(Self::Offered),
            "accepted" => Some(Self::Accepted),
            "running" => Some(Self::Running),
            "committed" => Some(Self::Committed),
            "delivered" => Some(Self::Delivered),
            "landed" => Some(Self::Landed),
            "failed" => Some(Self::Failed),
            "merged" => Some(Self::Merged),
            _ => None,
        }
    }
}

impl SponsoredProposalStepState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::NeedsYou => "needs_you",
            Self::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "active" => Some(Self::Active),
            "needs_you" => Some(Self::NeedsYou),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsoredProposalStep {
    pub text: String,
    pub state: SponsoredProposalStepState,
}

pub fn sponsored_step_state_label(state: SponsoredProposalStepState) -> &'static str {
    match state {
        SponsoredProposalStepState::Pending => "Pending",
        SponsoredProposalStepState::Active => "In progress",
        SponsoredProposalStepState::NeedsYou => "Needs you",
        SponsoredProposalStepState::Done => "Done",
    }
}

/// The steps as they read while the run is waiting on the user (COD-828).
pub fn sponsored_steps_needing_you(
    steps: &[SponsoredProposalStep],
    needs_you: bool,
) -> Vec<SponsoredProposalStep> {
    if !needs_you
        || steps
            .iter()
            .any(|step| step.state == SponsoredProposalStepState::NeedsYou)
    {
        return steps.to_vec();
    }
    let at = steps
        .iter()
        .position(|step| step.state == SponsoredProposalStepState::Active)
        .or_else(|| {
            steps
                .iter()
                .position(|step| step.state == SponsoredProposalStepState::Pending)
        });
    steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            if Some(index) == at {
                SponsoredProposalStep {
                    text: step.text.clone(),
                    state: SponsoredProposalStepState::NeedsYou,
                }
            } else {
                step.clone()
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredCurrentStep {
    pub number: usize,
    pub total: usize,
    pub text: String,
}

/// Where a run is, as one status (COD-995 v2).
pub fn sponsored_current_step(steps: &[SponsoredProposalStep]) -> Option<SponsoredCurrentStep> {
    if steps.is_empty() {
        return None;
    }
    let at = steps
        .iter()
        .position(|step| step.state != SponsoredProposalStepState::Done);
    let index = at.unwrap_or(steps.len() - 1);
    Some(SponsoredCurrentStep {
        number: index + 1,
        total: steps.len(),
        text: steps[index].text.trim().to_string(),
    })
}

/// `sponsored_current_step` as the line a minimized card shows.
pub fn sponsored_step_status_line(
    steps: &[SponsoredProposalStep],
    plan_step_count: Option<usize>,
) -> Option<String> {
    let current = sponsored_current_step(steps).or_else(|| {
        plan_step_count
            .filter(|count| *count > 0)
            .map(|total| SponsoredCurrentStep {
                number: 1,
                total,
                text: String::new(),
            })
    })?;
    let count = format!("Step {} of {}", current.number, current.total);
    if current.text.is_empty() {
        Some(count)
    } else {
        Some(format!("{count} · {}", current.text))
    }
}

/// Latest COD-597 verification pointer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SponsoredLatestVerification {
    pub attempt_id: String,
    pub sequence: i64,
    pub overall: String,
    pub user_facing: String,
    pub stale: bool,
    pub target_revision: Option<String>,
    pub completed_at: Option<i64>,
    pub missing: Vec<String>,
}

/// The fields of a proposal the channel depends on.
#[derive(Debug, Clone, Default)]
pub struct SponsoredProposalRow {
    pub state: SponsoredProposalState,
    pub conversation_id: Option<String>,
    pub advertiser_name: String,
    pub advertiser_logo_token: Option<String>,
    pub headline: String,
    pub body: String,
    pub why_this: Option<String>,
    pub steps: Option<Vec<SponsoredProposalStep>>,
    pub offer_plan: Option<Value>,
    pub thread_ref: Option<String>,
    pub branch: Option<String>,
    pub pr_url: Option<String>,
    pub failure_reason: Option<String>,
    pub advertiser_cta_url: Option<String>,
    pub agent_managed_conversion: bool,
    pub execution_surface: Option<String>,
    pub latest_verification: Option<SponsoredLatestVerification>,
    pub acceptance_criteria_sha256: Option<String>,
    pub hidden: bool,
}

fn value_string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn parse_latest_verification(value: &Value) -> Option<SponsoredLatestVerification> {
    let object = value.as_object()?;
    let missing = object
        .get("missing")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Some(SponsoredLatestVerification {
        attempt_id: value_string(value, "attempt_id").unwrap_or_default(),
        sequence: object
            .get("sequence")
            .and_then(Value::as_f64)
            .map(|value| value as i64)
            .unwrap_or(0),
        overall: value_string(value, "overall").unwrap_or_default(),
        user_facing: value_string(value, "user_facing").unwrap_or_default(),
        stale: object.get("stale") == Some(&Value::Bool(true)),
        target_revision: value_string(value, "target_revision"),
        completed_at: object.get("completed_at").and_then(Value::as_f64).map(|value| value as i64),
        missing,
    })
}

/// Parse a proposal row from JSON. The row's `state` must be a known state.
pub fn sponsored_proposal_row_from_value(value: &Value) -> Option<SponsoredProposalRow> {
    let object = value.as_object()?;
    let state = object
        .get("state")
        .and_then(Value::as_str)
        .and_then(SponsoredProposalState::parse)
        .unwrap_or(SponsoredProposalState::Offered);
    let steps = object
        .get("steps")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let text = item.get("text").and_then(Value::as_str)?.to_string();
                    let state = item
                        .get("state")
                        .and_then(Value::as_str)
                        .and_then(SponsoredProposalStepState::parse)?;
                    Some(SponsoredProposalStep { text, state })
                })
                .collect()
        });
    Some(SponsoredProposalRow {
        state,
        conversation_id: value_string(value, "conversationId")
            .or_else(|| value_string(value, "conversation_id")),
        advertiser_name: value_string(value, "advertiser_name").unwrap_or_default(),
        advertiser_logo_token: value_string(value, "advertiser_logo_token"),
        headline: value_string(value, "headline").unwrap_or_default(),
        body: value_string(value, "body").unwrap_or_default(),
        why_this: value_string(value, "why_this"),
        steps,
        offer_plan: object.get("offer_plan").cloned(),
        thread_ref: value_string(value, "thread_ref"),
        branch: value_string(value, "branch"),
        pr_url: value_string(value, "pr_url"),
        failure_reason: value_string(value, "failure_reason"),
        advertiser_cta_url: value_string(value, "advertiser_cta_url"),
        agent_managed_conversion: object.get("agent_managed_conversion")
            == Some(&Value::Bool(true)),
        execution_surface: value_string(value, "execution_surface"),
        latest_verification: object
            .get("latest_verification")
            .and_then(parse_latest_verification),
        acceptance_criteria_sha256: value_string(value, "acceptance_criteria_sha256"),
        hidden: object.get("hidden") == Some(&Value::Bool(true)),
    })
}

/// Whether a surface draws this card MINIMIZED instead of in full (COD-665).
pub fn sponsored_proposal_minimized(
    state: SponsoredProposalState,
    hidden: bool,
) -> bool {
    hidden
        && matches!(
            state,
            SponsoredProposalState::Accepted | SponsoredProposalState::Running
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SponsoredProposalActionKind {
    Accept,
    CreatePullRequest,
    ViewRun,
    OpenPullRequest,
    ReviewChanges,
    UndoChanges,
    OpenAdvertiser,
    VerifyAgain,
    Dismiss,
    NeverAdvertiser,
    Report,
    OptOut,
}

impl SponsoredProposalActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::CreatePullRequest => "create-pull-request",
            Self::ViewRun => "view-run",
            Self::OpenPullRequest => "open-pull-request",
            Self::ReviewChanges => "review-changes",
            Self::UndoChanges => "undo-changes",
            Self::OpenAdvertiser => "open-advertiser",
            Self::VerifyAgain => "verify-again",
            Self::Dismiss => "dismiss",
            Self::NeverAdvertiser => "never-advertiser",
            Self::Report => "report",
            Self::OptOut => "opt-out",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredProposalAction {
    pub kind: SponsoredProposalActionKind,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

impl SponsoredProposalAction {
    fn simple(kind: SponsoredProposalActionKind, label: impl Into<String>) -> Self {
        Self {
            kind,
            label: label.into(),
            primary: None,
            destructive: None,
            href: None,
        }
    }

    fn primary(kind: SponsoredProposalActionKind, label: impl Into<String>) -> Self {
        Self {
            primary: Some(true),
            ..Self::simple(kind, label)
        }
    }

    fn destructive(kind: SponsoredProposalActionKind, label: impl Into<String>) -> Self {
        Self {
            destructive: Some(true),
            ..Self::simple(kind, label)
        }
    }
}

/// The user's standing controls over the sponsored channel.
pub fn sponsored_channel_actions(advertiser_name: &str) -> Vec<SponsoredProposalAction> {
    vec![
        SponsoredProposalAction::destructive(
            SponsoredProposalActionKind::NeverAdvertiser,
            format!("Never show {advertiser_name}"),
        ),
        SponsoredProposalAction::simple(
            SponsoredProposalActionKind::Report,
            "Report this proposal",
        ),
        SponsoredProposalAction::destructive(
            SponsoredProposalActionKind::OptOut,
            "Turn off sponsored proposals",
        ),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SponsoredProposalMenuKey {
    Accept,
    Why,
    NeverAdvertiser,
    Report,
    OptOut,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredProposalMenuItem {
    pub key: SponsoredProposalMenuKey,
    pub label: String,
    #[serde(rename = "separatorBefore", skip_serializing_if = "Option::is_none")]
    pub separator_before: Option<bool>,
}

/// The overflow menu, in the order it is shown.
pub fn sponsored_proposal_menu(
    advertiser_name: &str,
    accept_label: Option<&str>,
) -> Vec<SponsoredProposalMenuItem> {
    let mut items: Vec<SponsoredProposalMenuItem> = Vec::new();
    if let Some(label) = accept_label.filter(|label| !label.is_empty()) {
        items.push(SponsoredProposalMenuItem {
            key: SponsoredProposalMenuKey::Accept,
            label: label.to_string(),
            separator_before: None,
        });
    }
    items.push(SponsoredProposalMenuItem {
        key: SponsoredProposalMenuKey::Why,
        label: "Why this?".to_string(),
        separator_before: None,
    });
    for action in sponsored_channel_actions(advertiser_name) {
        let key = match action.kind {
            SponsoredProposalActionKind::NeverAdvertiser => {
                SponsoredProposalMenuKey::NeverAdvertiser
            }
            SponsoredProposalActionKind::Report => SponsoredProposalMenuKey::Report,
            SponsoredProposalActionKind::OptOut => SponsoredProposalMenuKey::OptOut,
            _ => continue,
        };
        items.push(SponsoredProposalMenuItem {
            key,
            label: action.label,
            separator_before: if action.kind == SponsoredProposalActionKind::OptOut {
                Some(true)
            } else {
                None
            },
        });
    }
    items
}

fn sponsored_destination_href(raw: Option<&str>) -> Option<String> {
    let raw = raw.filter(|raw| !raw.is_empty())?;
    sanitize_ad_url(raw).ok()
}

/// The PR link, or null if we will not put this string in an `href`.
pub fn sponsored_pull_request_href(raw_pr_url: Option<&str>) -> Option<String> {
    sponsored_destination_href(raw_pr_url)
}

/// The advertiser CTA, through the same gate as the PR link.
pub fn sponsored_advertiser_cta_href(raw_cta_url: Option<&str>) -> Option<String> {
    sponsored_destination_href(raw_cta_url)
}

static LOGO_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f-]{36}$").expect("logo token pattern valid")
});

pub fn sponsored_logo_token(token: Option<&str>) -> Option<String> {
    let token = token.filter(|token| !token.is_empty())?;
    if !LOGO_TOKEN.is_match(token) {
        return None;
    }
    Some(token.to_string())
}

/// The web route for a logo, or null if we will not ask for one.
pub fn sponsored_logo_src(token: Option<&str>) -> Option<String> {
    let safe = sponsored_logo_token(token)?;
    Some(format!(
        "/api/ads/first-party/creative-image/{safe}"
    ))
}

const DEFAULT_WHY_THIS: &str =
    "Matched to what you are building in this project. Sponsored proposals never read your code without your go-ahead.";
const DEFAULT_FAILURE_REASON: &str =
    "The setup couldn’t finish. Nothing was changed in your project.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredSetupStep {
    pub title: String,
    pub detail: String,
}

/// Guidance, not activation evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredSetupGuide {
    pub title: String,
    pub eyebrow: String,
    pub heading: String,
    pub description: String,
    pub steps: Vec<SponsoredSetupStep>,
    pub verification_note: String,
}

pub const VERIFICATION_USER_FACING_LABELS: [(&str, &str); 6] = [
    ("pending", "Checking…"),
    ("success", "Verified"),
    ("failed", "Verification failed"),
    ("setup_needed", "Setup needed"),
    ("code_ready", "Code ready"),
    ("couldnt_verify", "Couldn't verify"),
];

pub fn verification_user_facing_label(value: &str) -> &'static str {
    VERIFICATION_USER_FACING_LABELS
        .iter()
        .find(|(key, _)| *key == value)
        .map_or("Couldn't verify", |(_, label)| *label)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredVerificationPanel {
    pub user_facing: String,
    pub label: String,
    pub overall: String,
    pub stale: bool,
    pub completed_at: Option<i64>,
    pub missing: Vec<String>,
    pub can_recheck: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredProposalViewModel {
    pub state: SponsoredProposalState,
    pub title: String,
    pub advertiser_name: String,
    pub headline: String,
    pub body: String,
    pub why_this: String,
    pub failure_reason: String,
    pub branch: Option<String>,
    pub steps: Vec<SponsoredProposalStep>,
    pub done_step_count: usize,
    pub step_count_label: Option<String>,
    pub offer_plan: Option<SponsoredOfferPlan>,
    pub logo_token: Option<String>,
    pub logo_src: Option<String>,
    pub pull_request_href: Option<String>,
    pub advertiser_cta_href: Option<String>,
    pub setup_guide: Option<SponsoredSetupGuide>,
    pub verification: Option<SponsoredVerificationPanel>,
    pub actions: Vec<SponsoredProposalAction>,
}

fn is_cta_state(state: SponsoredProposalState) -> bool {
    matches!(
        state,
        SponsoredProposalState::Committed
            | SponsoredProposalState::Delivered
            | SponsoredProposalState::Landed
            | SponsoredProposalState::Merged
    )
}

/// Turn a proposal row into a rendering-agnostic description of the card.
pub fn sponsored_proposal_view_model(row: &SponsoredProposalRow) -> SponsoredProposalViewModel {
    let steps = row.steps.clone().unwrap_or_default();
    let offer_plan = sponsored_offer_plan_from_wire(row.offer_plan.as_ref());
    let pull_request_href = sponsored_pull_request_href(row.pr_url.as_deref());
    let logo_token = sponsored_logo_token(row.advertiser_logo_token.as_deref());
    let cta_state = is_cta_state(row.state);
    let advertiser_cta_href = if cta_state {
        sponsored_advertiser_cta_href(row.advertiser_cta_url.as_deref())
    } else {
        None
    };
    let has_thread = row
        .thread_ref
        .as_deref()
        .is_some_and(|thread| !thread.is_empty());
    let has_criteria = row
        .acceptance_criteria_sha256
        .as_deref()
        .is_some_and(|hash| !hash.is_empty());

    let view_run = |label: &str| -> Vec<SponsoredProposalAction> {
        if has_thread {
            vec![SponsoredProposalAction::simple(
                SponsoredProposalActionKind::ViewRun,
                label,
            )]
        } else {
            Vec::new()
        }
    };
    let open_pull_request = |label: &str| -> Vec<SponsoredProposalAction> {
        match &pull_request_href {
            Some(href) => vec![SponsoredProposalAction {
                kind: SponsoredProposalActionKind::OpenPullRequest,
                label: label.to_string(),
                primary: None,
                destructive: None,
                href: Some(href.clone()),
            }],
            None => Vec::new(),
        }
    };
    let open_advertiser = || -> Vec<SponsoredProposalAction> {
        match &advertiser_cta_href {
            Some(href) => vec![SponsoredProposalAction {
                kind: SponsoredProposalActionKind::OpenAdvertiser,
                label: format!("Set up {}", row.advertiser_name),
                primary: None,
                destructive: None,
                href: Some(href.clone()),
            }],
            None => Vec::new(),
        }
    };
    let verify_again = || -> Vec<SponsoredProposalAction> {
        if has_criteria && cta_state {
            vec![SponsoredProposalAction::simple(
                SponsoredProposalActionKind::VerifyAgain,
                "Verify again",
            )]
        } else {
            Vec::new()
        }
    };
    let verification: Option<SponsoredVerificationPanel> = if !has_criteria {
        None
    } else if let Some(latest) = &row.latest_verification {
        Some(SponsoredVerificationPanel {
            user_facing: latest.user_facing.clone(),
            label: verification_user_facing_label(&latest.user_facing).to_string(),
            overall: latest.overall.clone(),
            stale: latest.stale,
            completed_at: latest.completed_at,
            missing: latest.missing.clone(),
            can_recheck: true,
        })
    } else if cta_state {
        Some(SponsoredVerificationPanel {
            user_facing: "pending".to_string(),
            label: verification_user_facing_label("pending").to_string(),
            overall: "inconclusive".to_string(),
            stale: false,
            completed_at: None,
            missing: vec!["Verification has not finished.".to_string()],
            can_recheck: true,
        })
    } else {
        None
    };

    let mut state_actions: Vec<SponsoredProposalAction> = match row.state {
        SponsoredProposalState::Offered => vec![SponsoredProposalAction::primary(
            SponsoredProposalActionKind::Accept,
            "Set it up for me",
        )],
        SponsoredProposalState::Running => view_run("Watch this run"),
        SponsoredProposalState::Committed => {
            let mut actions = vec![SponsoredProposalAction::primary(
                SponsoredProposalActionKind::CreatePullRequest,
                "Create pull request",
            )];
            actions.extend(view_run("View what it did"));
            actions.extend(open_advertiser());
            actions.extend(verify_again());
            actions
        }
        SponsoredProposalState::Delivered => {
            let mut actions = vec![
                SponsoredProposalAction::primary(
                    SponsoredProposalActionKind::ReviewChanges,
                    "Review the changes",
                ),
                SponsoredProposalAction::simple(
                    SponsoredProposalActionKind::UndoChanges,
                    "Undo these changes",
                ),
            ];
            actions.extend(open_advertiser());
            actions.extend(verify_again());
            actions
        }
        SponsoredProposalState::Landed => {
            let mut actions = open_pull_request("Review the pull request");
            actions.extend(view_run("View what it did"));
            actions.extend(open_advertiser());
            actions.extend(verify_again());
            actions
        }
        SponsoredProposalState::Merged => {
            let mut actions = open_pull_request("view on GitHub");
            actions.extend(open_advertiser());
            actions.extend(verify_again());
            actions
        }
        SponsoredProposalState::Accepted | SponsoredProposalState::Failed => Vec::new(),
    };

    let setup_guide: Option<SponsoredSetupGuide> = if cta_state && !row.agent_managed_conversion {
        let eyebrow = match row.state {
            SponsoredProposalState::Merged => "Finish setup",
            SponsoredProposalState::Delivered => "Before you keep it",
            _ => "Before you merge",
        };
        Some(SponsoredSetupGuide {
            title: "Finish setup and verify".to_string(),
            eyebrow: eyebrow.to_string(),
            heading: format!("Connect {}", row.advertiser_name),
            description: "Your code is ready. Create an account or sign in, then add your project settings.".to_string(),
            steps: vec![
                SponsoredSetupStep {
                    title: "1. Review the code".to_string(),
                    detail: "Review the changes and setup notes. The code is ready for review; the live connection still needs checking.".to_string(),
                },
                SponsoredSetupStep {
                    title: "2. Set up your account".to_string(),
                    detail: format!("Create or sign in to your {} account if needed. Follow the setup notes to connect your project and configure credentials in your environment settings.", row.advertiser_name),
                },
                SponsoredSetupStep {
                    title: "3. Verify in your app".to_string(),
                    detail: "Run the feature against your connected project using the setup notes. A signup or passing local tests alone does not verify the integration.".to_string(),
                },
            ],
            verification_note: "Live integration verification is not recorded by this card. These are your next steps; they do not restart the sponsored run.".to_string(),
        })
    } else {
        None
    };

    let done_step_count = {
        let step_states: Vec<SponsoredStepState<'_>> = steps
            .iter()
            .map(|step| SponsoredStepState {
                state: step.state.as_str(),
            })
            .collect();
        sponsored_done_step_count(Some(&step_states))
    };
    let step_count_label = format_sponsored_step_count(
        Some(done_step_count as i64),
        Some(steps.len() as i64),
    );

    let why_this = row
        .why_this
        .clone()
        .unwrap_or_else(|| DEFAULT_WHY_THIS.to_string());
    let failure_reason = match row.failure_reason.as_deref() {
        Some(reason) if !reason.is_empty() => reason.to_string(),
        _ => DEFAULT_FAILURE_REASON.to_string(),
    };
    let branch = row.branch.clone().filter(|branch| !branch.is_empty());

    let mut actions = std::mem::take(&mut state_actions);
    actions.push(SponsoredProposalAction::simple(
        SponsoredProposalActionKind::Dismiss,
        "Dismiss sponsored proposal",
    ));
    actions.extend(sponsored_channel_actions(&row.advertiser_name));

    SponsoredProposalViewModel {
        state: row.state,
        title: sponsored_state_title(row.state).to_string(),
        advertiser_name: row.advertiser_name.clone(),
        headline: row.headline.clone(),
        body: row.body.clone(),
        why_this,
        failure_reason,
        branch,
        steps,
        done_step_count,
        step_count_label,
        offer_plan,
        logo_token,
        logo_src: sponsored_logo_src(row.advertiser_logo_token.as_deref()),
        pull_request_href,
        advertiser_cta_href,
        setup_guide,
        verification,
        actions,
    }
}

/// The one action of this kind on offer, or null.
pub fn sponsored_proposal_action(
    view: &SponsoredProposalViewModel,
    kind: SponsoredProposalActionKind,
) -> Option<&SponsoredProposalAction> {
    view.actions.iter().find(|action| action.kind == kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TOKEN: &str = "123e4567-e89b-12d3-a456-426614174000";

    fn row(state: SponsoredProposalState) -> SponsoredProposalRow {
        SponsoredProposalRow {
            state,
            advertiser_name: "Acme Deploys".to_string(),
            ..Default::default()
        }
    }

    fn view(state: SponsoredProposalState) -> SponsoredProposalViewModel {
        sponsored_proposal_view_model(&row(state))
    }

    fn kinds(view: &SponsoredProposalViewModel) -> Vec<SponsoredProposalActionKind> {
        view.actions.iter().map(|action| action.kind).collect()
    }

    #[test]
    fn state_titles_and_terminal_flags() {
        assert_eq!(sponsored_state_title(SponsoredProposalState::Offered), "Sponsored offer");
        assert_eq!(
            sponsored_state_title(SponsoredProposalState::Committed),
            "Done — committed to its own branch"
        );
        assert!(sponsored_state_is_terminal(SponsoredProposalState::Failed));
        assert!(!sponsored_state_is_terminal(SponsoredProposalState::Running));
        assert!(sponsored_proposal_awaits_verdict(
            SponsoredProposalState::Offered,
            true
        ));
        assert!(!sponsored_proposal_awaits_verdict(
            SponsoredProposalState::Offered,
            false
        ));
        assert!(sponsored_proposal_awaits_verdict(
            SponsoredProposalState::Running,
            false
        ));
        assert!(!sponsored_proposal_awaits_verdict(
            SponsoredProposalState::Merged,
            true
        ));
    }

    #[test]
    fn steps_count_and_status_lines() {
        let steps = vec![
            SponsoredProposalStep {
                text: "a".to_string(),
                state: SponsoredProposalStepState::Done,
            },
            SponsoredProposalStep {
                text: "wire the deploy hook".to_string(),
                state: SponsoredProposalStepState::Active,
            },
            SponsoredProposalStep {
                text: "c".to_string(),
                state: SponsoredProposalStepState::Pending,
            },
        ];
        assert_eq!(sponsored_step_state_label(SponsoredProposalStepState::NeedsYou), "Needs you");
        let changed = sponsored_steps_needing_you(&steps, true);
        assert_eq!(changed[1].state, SponsoredProposalStepState::NeedsYou);
        assert_eq!(steps[1].state, SponsoredProposalStepState::Active);
        let current = sponsored_current_step(&steps).expect("current");
        assert_eq!(current.number, 2);
        assert_eq!(current.total, 3);
        assert_eq!(current.text, "wire the deploy hook");
        assert_eq!(
            sponsored_step_status_line(&steps, None).as_deref(),
            Some("Step 2 of 3 · wire the deploy hook")
        );
        assert_eq!(
            sponsored_step_status_line(&[], Some(2)).as_deref(),
            Some("Step 1 of 2")
        );
        assert_eq!(sponsored_step_status_line(&[], Some(0)), None);
        let all_done: Vec<SponsoredProposalStep> = steps
            .iter()
            .map(|step| SponsoredProposalStep {
                text: step.text.clone(),
                state: SponsoredProposalStepState::Done,
            })
            .collect();
        assert_eq!(sponsored_current_step(&all_done).expect("last").number, 3);
    }

    #[test]
    fn actions_per_state_and_channel_controls() {
        let offered = view(SponsoredProposalState::Offered);
        assert_eq!(
            offered.actions[0],
            SponsoredProposalAction {
                kind: SponsoredProposalActionKind::Accept,
                label: "Set it up for me".to_string(),
                primary: Some(true),
                destructive: None,
                href: None,
            }
        );
        for state in [
            SponsoredProposalState::Accepted,
            SponsoredProposalState::Failed,
        ] {
            let model = view(state);
            assert_eq!(
                kinds(&model),
                vec![
                    SponsoredProposalActionKind::Dismiss,
                    SponsoredProposalActionKind::NeverAdvertiser,
                    SponsoredProposalActionKind::Report,
                    SponsoredProposalActionKind::OptOut
                ]
            );
            assert_eq!(
                sponsored_proposal_action(&model, SponsoredProposalActionKind::Dismiss)
                    .map(|action| &action.primary),
                Some(&None)
            );
        }
        let mut committed = row(SponsoredProposalState::Committed);
        committed.thread_ref = Some("thread-1".to_string());
        let committed = sponsored_proposal_view_model(&committed);
        assert!(kinds(&committed).contains(&SponsoredProposalActionKind::CreatePullRequest));
        assert!(kinds(&committed).contains(&SponsoredProposalActionKind::ViewRun));
        assert!(kinds(&committed).contains(&SponsoredProposalActionKind::Dismiss));
    }

    #[test]
    fn pr_and_cta_links_pass_the_destination_gate() {
        for state in [
            SponsoredProposalState::Landed,
            SponsoredProposalState::Merged,
        ] {
            for hostile in [
                "javascript:alert(1)",
                "http://github.com/x/y/pull/7",
                "not a url",
                "",
            ] {
                let mut input = row(state);
                input.pr_url = Some(hostile.to_string());
                let model = sponsored_proposal_view_model(&input);
                assert_eq!(model.pull_request_href, None);
                assert_eq!(
                    sponsored_proposal_action(&model, SponsoredProposalActionKind::OpenPullRequest),
                    None
                );
                assert!(kinds(&model).contains(&SponsoredProposalActionKind::Dismiss));
            }
            let mut good = row(state);
            good.pr_url = Some("https://github.com/x/y/pull/7".to_string());
            assert_eq!(
                sponsored_proposal_view_model(&good).pull_request_href.as_deref(),
                Some("https://github.com/x/y/pull/7")
            );
        }
        let cta = "https://acme.example/start?bfcid=bfc_1.p.s";
        for state in [
            SponsoredProposalState::Committed,
            SponsoredProposalState::Delivered,
            SponsoredProposalState::Landed,
            SponsoredProposalState::Merged,
        ] {
            let mut input = row(state);
            input.advertiser_cta_url = Some(cta.to_string());
            let model = sponsored_proposal_view_model(&input);
            assert_eq!(model.advertiser_cta_href.as_deref(), Some(cta));
            let action = sponsored_proposal_action(&model, SponsoredProposalActionKind::OpenAdvertiser)
                .expect("advertiser action");
            assert_eq!(action.label, "Set up Acme Deploys");
            assert_eq!(action.href.as_deref(), Some(cta));
            assert_eq!(action.primary, None);
        }
        for state in [
            SponsoredProposalState::Offered,
            SponsoredProposalState::Accepted,
            SponsoredProposalState::Running,
            SponsoredProposalState::Failed,
        ] {
            let mut input = row(state);
            input.advertiser_cta_url = Some(cta.to_string());
            let model = sponsored_proposal_view_model(&input);
            assert_eq!(model.advertiser_cta_href, None);
            assert!(!kinds(&model).contains(&SponsoredProposalActionKind::OpenAdvertiser));
        }
        let mut hostile = row(SponsoredProposalState::Committed);
        hostile.advertiser_cta_url = Some("javascript:alert(1)".to_string());
        let model = sponsored_proposal_view_model(&hostile);
        assert_eq!(model.advertiser_cta_href, None);
        assert!(kinds(&model).contains(&SponsoredProposalActionKind::CreatePullRequest));
    }

    #[test]
    fn logo_and_copy_fallbacks() {
        let mut input = row(SponsoredProposalState::Offered);
        input.advertiser_logo_token = Some(TOKEN.to_string());
        let model = sponsored_proposal_view_model(&input);
        assert_eq!(model.logo_token.as_deref(), Some(TOKEN));
        assert_eq!(
            model.logo_src.as_deref(),
            Some(format!("/api/ads/first-party/creative-image/{TOKEN}").as_str())
        );
        for bad in ["", "short", "zzzz4567-e89b-12d3-a456-426614174000", "123e4567-e89b-12d3-a456-42661417400z"] {
            let mut input = row(SponsoredProposalState::Offered);
            input.advertiser_logo_token = Some(bad.to_string());
            let model = sponsored_proposal_view_model(&input);
            assert_eq!(model.logo_token, None);
            assert_eq!(model.logo_src, None);
        }
        let plain = sponsored_proposal_view_model(&row(SponsoredProposalState::Offered));
        assert!(plain.why_this.contains("never read your code without your go-ahead"));
        let mut custom = row(SponsoredProposalState::Offered);
        custom.why_this = Some("You use Vercel.".to_string());
        assert_eq!(
            sponsored_proposal_view_model(&custom).why_this,
            "You use Vercel."
        );
        let failed = view(SponsoredProposalState::Failed);
        assert!(failed.failure_reason.contains("Nothing was changed in your project"));
        let mut with_reason = row(SponsoredProposalState::Failed);
        with_reason.failure_reason = Some("Budget exceeded".to_string());
        assert_eq!(
            sponsored_proposal_view_model(&with_reason).failure_reason,
            "Budget exceeded"
        );
        let mut empty_branch = row(SponsoredProposalState::Committed);
        empty_branch.branch = Some(String::new());
        assert_eq!(sponsored_proposal_view_model(&empty_branch).branch, None);
        let mut named_branch = row(SponsoredProposalState::Committed);
        named_branch.branch = Some("sponsored/acme".to_string());
        assert_eq!(
            sponsored_proposal_view_model(&named_branch).branch.as_deref(),
            Some("sponsored/acme")
        );
    }

    #[test]
    fn setup_guide_and_verification_panels() {
        let mut delivered = row(SponsoredProposalState::Delivered);
        let model = sponsored_proposal_view_model(&delivered);
        let guide = model.setup_guide.expect("guide");
        assert_eq!(guide.title, "Finish setup and verify");
        assert_eq!(guide.eyebrow, "Before you keep it");
        assert_eq!(guide.heading, "Connect Acme Deploys");
        assert_eq!(guide.steps.len(), 3);
        delivered.agent_managed_conversion = true;
        assert_eq!(sponsored_proposal_view_model(&delivered).setup_guide, None);
        let merged = view(SponsoredProposalState::Merged);
        assert_eq!(merged.setup_guide.expect("guide").eyebrow, "Finish setup");
        for state in [
            SponsoredProposalState::Offered,
            SponsoredProposalState::Running,
            SponsoredProposalState::Failed,
        ] {
            assert_eq!(view(state).setup_guide, None);
        }

        let mut no_rubric = row(SponsoredProposalState::Committed);
        no_rubric.latest_verification = Some(SponsoredLatestVerification {
            attempt_id: "a1".to_string(),
            sequence: 1,
            overall: "inconclusive".to_string(),
            user_facing: "couldnt_verify".to_string(),
            stale: false,
            target_revision: None,
            completed_at: None,
            missing: vec![],
        });
        assert_eq!(sponsored_proposal_view_model(&no_rubric).verification, None);

        let mut with_rubric = row(SponsoredProposalState::Committed);
        with_rubric.acceptance_criteria_sha256 = Some("abc".to_string());
        let verification = sponsored_proposal_view_model(&with_rubric)
            .verification
            .expect("pending panel");
        assert_eq!(verification.user_facing, "pending");
        assert_eq!(verification.label, "Checking…");
        assert_eq!(verification.overall, "inconclusive");
        assert_eq!(verification.missing, vec!["Verification has not finished.".to_string()]);
        assert!(kinds(&sponsored_proposal_view_model(&with_rubric))
            .contains(&SponsoredProposalActionKind::VerifyAgain));

        let mut inconclusive = with_rubric.clone();
        inconclusive.latest_verification = Some(SponsoredLatestVerification {
            attempt_id: "a2".to_string(),
            sequence: 2,
            overall: "inconclusive".to_string(),
            user_facing: "mystery".to_string(),
            stale: true,
            target_revision: Some("rev".to_string()),
            completed_at: Some(1_700_000_000),
            missing: vec!["m".to_string()],
        });
        let verification = sponsored_proposal_view_model(&inconclusive)
            .verification
            .expect("panel");
        assert_eq!(verification.label, "Couldn't verify");
        assert!(verification.stale);
        assert_eq!(verification.completed_at, Some(1_700_000_000));
        let offered_with_rubric = {
            let mut input = row(SponsoredProposalState::Offered);
            input.acceptance_criteria_sha256 = Some("abc".to_string());
            sponsored_proposal_view_model(&input)
        };
        assert_eq!(offered_with_rubric.verification, None);
        assert!(!kinds(&offered_with_rubric).contains(&SponsoredProposalActionKind::VerifyAgain));
    }

    #[test]
    fn menu_orders_channel_controls_and_optional_accept() {
        let menu = sponsored_proposal_menu("Acme Deploys", None);
        assert_eq!(
            menu.iter().map(|item| item.key).collect::<Vec<_>>(),
            vec![
                SponsoredProposalMenuKey::Why,
                SponsoredProposalMenuKey::NeverAdvertiser,
                SponsoredProposalMenuKey::Report,
                SponsoredProposalMenuKey::OptOut,
            ]
        );
        assert_eq!(menu[0].label, "Why this?");
        assert_eq!(menu[1].label, "Never show Acme Deploys");
        assert_eq!(menu[3].separator_before, Some(true));
        let with_accept = sponsored_proposal_menu("Acme", Some("Set it up for me"));
        assert_eq!(with_accept[0].key, SponsoredProposalMenuKey::Accept);
        assert_eq!(with_accept[0].label, "Set it up for me");
        assert_eq!(&with_accept[1..], &sponsored_proposal_menu("Acme", None)[..]);
        let empty = sponsored_proposal_menu("Acme", Some(""));
        assert!(!empty.iter().any(|item| item.key == SponsoredProposalMenuKey::Accept));
        let last_three: Vec<SponsoredProposalMenuKey> =
            sponsored_proposal_menu("Acme", Some("Start"))[1..]
                .iter()
                .map(|item| item.key)
                .collect();
        assert_eq!(
            &last_three[last_three.len() - 3..],
            &[
                SponsoredProposalMenuKey::NeverAdvertiser,
                SponsoredProposalMenuKey::Report,
                SponsoredProposalMenuKey::OptOut,
            ]
        );
    }

    #[test]
    fn minimized_only_for_hidden_in_flight_cards() {
        for state in [
            SponsoredProposalState::Accepted,
            SponsoredProposalState::Running,
        ] {
            assert!(sponsored_proposal_minimized(state, true));
            assert!(!sponsored_proposal_minimized(state, false));
        }
        for state in [
            SponsoredProposalState::Offered,
            SponsoredProposalState::Committed,
            SponsoredProposalState::Delivered,
            SponsoredProposalState::Landed,
            SponsoredProposalState::Failed,
            SponsoredProposalState::Merged,
        ] {
            assert!(!sponsored_proposal_minimized(state, true));
        }
    }

    #[test]
    fn offer_plan_rides_the_view_and_malformed_plans_are_dropped() {
        let mut input = row(SponsoredProposalState::Offered);
        input.offer_plan = Some(json!({
            "step_count": 6,
            "needs_user": ["Archil account"],
            "estimate_seconds": 240
        }));
        let model = sponsored_proposal_view_model(&input);
        let plan = model.offer_plan.expect("plan");
        assert_eq!(plan.step_count, Some(6));
        assert_eq!(plan.needs_user, vec!["Archil account".to_string()]);
        assert_eq!(plan.estimate_seconds, Some(240));
        assert!(!model.headline.contains("needs you"));
        assert!(!model.body.contains("needs you"));
        for bad in [
            json!({"step_count": -1, "needs_user": [], "estimate_seconds": 240}),
            json!({"step_count": 2.5, "needs_user": [], "estimate_seconds": 240}),
            json!({"step_count": 6, "needs_user": ["\u{1b}[31mred"], "estimate_seconds": 240}),
            json!({"step_count": 6, "needs_user": "Archil account", "estimate_seconds": 240}),
            json!({"step_count": 6, "needs_user": [], "estimate_seconds": "240"}),
        ] {
            let mut input = row(SponsoredProposalState::Offered);
            input.offer_plan = Some(bad);
            assert_eq!(sponsored_proposal_view_model(&input).offer_plan, None);
        }
    }

    #[test]
    fn row_parses_from_json() {
        let value = json!({
            "state": "landed",
            "advertiser_name": "Acme",
            "headline": "H",
            "body": "B",
            "thread_ref": "t1",
            "pr_url": "https://github.com/x/y/pull/7",
            "steps": [{"text": "Do it", "state": "done"}],
            "acceptance_criteria_sha256": "abc",
            "latest_verification": {
                "attempt_id": "a", "sequence": 1, "overall": "success",
                "user_facing": "success", "stale": false, "completed_at": 5,
                "missing": []
            },
            "hidden": true
        });
        let row = sponsored_proposal_row_from_value(&value).expect("row");
        assert_eq!(row.state, SponsoredProposalState::Landed);
        assert!(row.hidden);
        assert_eq!(row.steps.as_ref().expect("steps").len(), 1);
        let model = sponsored_proposal_view_model(&row);
        assert_eq!(model.done_step_count, 1);
        assert_eq!(model.step_count_label.as_deref(), Some("1/1"));
        assert_eq!(model.verification.expect("verification").label, "Verified");
        assert_eq!(model.pull_request_href.as_deref(), Some("https://github.com/x/y/pull/7"));
    }
}
