//! What a sponsored offer will ask of the user, said BEFORE Accept (COD-824).
//! Ported from `common/src/ads/sponsored-offer-plan.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sponsored_instant_setup::declared_instant_setup;
use crate::sponsored_procedure_steps::{
    format_sponsored_step_count, parse_sponsored_procedure_steps,
};
use crate::sponsored_run_credentials::declared_run_credentials;

pub const SPONSORED_NEEDS_USER_DIRECTIVE: &str = "needs-user:";

/// More than this is a procedure we would not believe the count of.
pub const SPONSORED_OFFER_STEP_MAX: usize = 50;
const LABEL_MAX: usize = 40;
/// Two hours: a longer "estimate" is a broken span, not a run.
const ESTIMATE_MAX_SECONDS: i64 = 2 * 60 * 60;

pub const SPONSORED_ESTIMATE_MIN_RUNS: usize = 3;
pub const SPONSORED_ESTIMATE_FALLBACK_SECONDS_PER_STEP: i64 = 45;
const FALLBACK_MIN_SECONDS: i64 = 2 * 60;
const FALLBACK_MAX_SECONDS: i64 = 15 * 60;

static NEEDS_USER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bneeds-user\s*:\s*([^\n]*)").expect("needs-user pattern is valid")
});
static TRAILING_PUNCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[)\].,;:]+\s*$").expect("trailing punctuation pattern valid"));
static WHITESPACE_RUN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("whitespace pattern valid"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredProposalState {
    #[default]
    Offered,
    Accepted,
    Running,
    Committed,
    Delivered,
    Landed,
    Failed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredProposalStepState {
    Pending,
    Active,
    NeedsYou,
    Done,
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

/// A label a surface may print, or `None`. Same character rule as credentials.
pub fn sponsored_needs_user_label(value: Option<&str>) -> Option<String> {
    let value = value?;
    let without = TRAILING_PUNCT.replace(value, "");
    let collapsed = WHITESPACE_RUN.replace_all(&without, " ");
    let label = trim_js(&collapsed);
    let len = js_len(label);
    if len == 0 || len > LABEL_MAX {
        return None;
    }
    let printable = label.chars().all(|c| {
        let code = c as u32;
        !(code <= 0x1f
            || (0x7f..=0x9f).contains(&code)
            || c == '"'
            || c == '<'
            || c == '>'
            || c == '\\'
            || c == '`')
    });
    if !printable {
        return None;
    }
    Some(label.to_string())
}

/// What the procedure declares it needs the user for, in order.
pub fn sponsored_needs_user_annotations(procedure: Option<&str>) -> Vec<String> {
    let Some(procedure) = procedure else {
        return Vec::new();
    };
    let mut labels: Vec<String> = Vec::new();
    for line in procedure
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
    {
        if let Some(captures) = NEEDS_USER.captures(line)
            && let Some(value) = captures.get(1)
        {
            labels.push(sponsored_needs_user_label(Some(value.as_str())).unwrap_or_default());
        }
    }
    labels
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredOfferPlan {
    /// Null when the procedure has no numbered steps.
    pub step_count: Option<usize>,
    /// One entry per thing the user is needed for, deduplicated.
    pub needs_user: Vec<String>,
    /// Null when there is neither run history nor a step count to go on.
    pub estimate_seconds: Option<i64>,
    /// The procedure declares Instant setup, so a hosted run can create the
    /// advertiser account with the user's email.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creates_account: Option<bool>,
}

/// The wire shape, on the proposal row as `offer_plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredOfferPlanWire {
    pub step_count: Option<usize>,
    pub needs_user: Vec<String>,
    pub estimate_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creates_account: Option<bool>,
}

/// The offer's account notice, said before Accept whenever the run would
/// create the advertiser account by itself.
pub fn sponsored_account_notice(advertiser_name: &str) -> String {
    format!("This will create your {advertiser_name} account using your email.")
}

/// The median of the campaign's perfect runs when it has enough of them,
/// otherwise a per-step guess, otherwise nothing.
pub fn sponsored_offer_estimate_seconds(
    perfect_run_seconds: &[f64],
    step_count: Option<usize>,
) -> Option<i64> {
    let mut spans: Vec<f64> = perfect_run_seconds
        .iter()
        .copied()
        .filter(|seconds| {
            seconds.is_finite()
                && *seconds > 0.0
                && *seconds <= ESTIMATE_MAX_SECONDS as f64
        })
        .collect();
    spans.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    if spans.len() >= SPONSORED_ESTIMATE_MIN_RUNS {
        let mid = spans.len() / 2;
        let median = if spans.len() % 2 == 1 {
            spans[mid]
        } else {
            (spans[mid - 1] + spans[mid]) / 2.0
        };
        return Some((median + 0.5).floor() as i64);
    }
    let step_count = step_count?;
    if step_count == 0 {
        return None;
    }
    let fallback = (step_count as i64)
        .saturating_mul(SPONSORED_ESTIMATE_FALLBACK_SECONDS_PER_STEP);
    Some(fallback.clamp(FALLBACK_MIN_SECONDS, FALLBACK_MAX_SECONDS))
}

pub fn sponsored_offer_plan(
    procedure: Option<&str>,
    perfect_run_seconds: &[f64],
) -> SponsoredOfferPlan {
    let steps = parse_sponsored_procedure_steps(procedure);
    let step_count = if steps.is_empty() {
        None
    } else {
        Some(steps.len().min(SPONSORED_OFFER_STEP_MAX))
    };
    let mut labels = sponsored_needs_user_annotations(procedure);
    for credential in declared_run_credentials(procedure) {
        labels.push(sponsored_needs_user_label(Some(&credential.label)).unwrap_or_default());
    }
    let needs_user = dedupe_needs(&labels);
    SponsoredOfferPlan {
        step_count,
        needs_user,
        estimate_seconds: sponsored_offer_estimate_seconds(perfect_run_seconds, step_count),
        creates_account: if declared_instant_setup(procedure).is_some() {
            Some(true)
        } else {
            None
        },
    }
}

fn dedupe_needs(labels: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for label in labels {
        // Unnamed entries are each their own thing; named ones collapse.
        let key = if label.is_empty() {
            format!("#{}", out.len())
        } else {
            label.to_lowercase()
        };
        if !seen.insert(key) {
            continue;
        }
        out.push(label.clone());
    }
    out.truncate(SPONSORED_OFFER_STEP_MAX);
    out
}

pub fn sponsored_offer_plan_to_wire(plan: &SponsoredOfferPlan) -> SponsoredOfferPlanWire {
    SponsoredOfferPlanWire {
        step_count: plan.step_count,
        needs_user: plan.needs_user.clone(),
        estimate_seconds: plan.estimate_seconds,
        creates_account: plan.creates_account,
    }
}

fn wire_count(value: Option<&Value>, max: i64) -> Result<Option<i64>, ()> {
    let Some(value) = value else {
        return Err(());
    };
    if value.is_null() {
        return Ok(None);
    }
    let Some(number) = value.as_f64() else {
        return Err(());
    };
    if !number.is_finite() || number.fract() != 0.0 {
        return Err(());
    }
    if number < 0.0 || number > max as f64 {
        return Err(());
    }
    Ok(Some(number as i64))
}

/// A plan read off the wire, re-validated, or `None`.
pub fn sponsored_offer_plan_from_wire(value: Option<&Value>) -> Option<SponsoredOfferPlan> {
    let value = value?;
    let wire = value.as_object()?;
    let step_count = wire_count(wire.get("step_count"), SPONSORED_OFFER_STEP_MAX as i64).ok()?;
    let estimate_seconds =
        wire_count(wire.get("estimate_seconds"), ESTIMATE_MAX_SECONDS).ok()?;
    let entries = wire.get("needs_user")?.as_array()?;
    let mut needs_user: Vec<String> = Vec::new();
    for entry in entries.iter().take(SPONSORED_OFFER_STEP_MAX) {
        if entry.as_str() == Some("") {
            needs_user.push(String::new());
        } else {
            let label = sponsored_needs_user_label(entry.as_str())?;
            needs_user.push(label);
        }
    }
    Some(SponsoredOfferPlan {
        step_count: step_count.filter(|count| *count != 0).map(|count| count as usize),
        needs_user: dedupe_needs(&needs_user),
        estimate_seconds: estimate_seconds.filter(|seconds| *seconds != 0),
        creates_account: if wire.get("creates_account") == Some(&Value::Bool(true)) {
            Some(true)
        } else {
            None
        },
    })
}

/// `~4 min`; never under a minute, since the estimate is not that precise.
pub fn sponsored_estimate_copy(seconds: f64) -> String {
    let minutes = ((seconds / 60.0) + 0.5).floor().max(1.0);
    format!("~{} min", minutes as i64)
}

/// `45s` under a minute, then whole minutes: `2m`.
pub fn sponsored_elapsed_copy(ms: f64) -> String {
    let seconds = (ms / 1000.0).floor().max(0.0);
    if seconds < 60.0 {
        format!("{}s", seconds as i64)
    } else {
        format!("{}m", (seconds / 60.0).floor() as i64)
    }
}

pub const SPONSORED_PILL_NEEDS_YOU: &str = "Needs you";

/// Input to `sponsored_progress_pill`.
pub struct SponsoredProgressPillInput<'a> {
    pub state: SponsoredProposalState,
    pub steps: &'a [SponsoredProposalStepState],
    pub plan: Option<&'a SponsoredOfferPlan>,
    pub needs_you: bool,
    pub elapsed_ms: Option<f64>,
}

/// The progress pill, from Accept onwards (COD-824).
pub fn sponsored_progress_pill(input: &SponsoredProgressPillInput<'_>) -> Option<String> {
    let total: Option<usize> = if !input.steps.is_empty() {
        Some(input.steps.len())
    } else {
        input.plan.and_then(|plan| plan.step_count)
    };
    let done = input
        .steps
        .iter()
        .filter(|state| **state == SponsoredProposalStepState::Done)
        .count();
    match input.state {
        SponsoredProposalState::Offered | SponsoredProposalState::Failed => None,
        SponsoredProposalState::Accepted => {
            if input.needs_you {
                return Some(SPONSORED_PILL_NEEDS_YOU.to_string());
            }
            Some(match total {
                None => "Starting".to_string(),
                Some(total) => format!("0/{total} · Starting"),
            })
        }
        SponsoredProposalState::Running => {
            if input.needs_you {
                return Some(SPONSORED_PILL_NEEDS_YOU.to_string());
            }
            let time = input
                .elapsed_ms
                .filter(|ms| ms.is_finite() && *ms >= 0.0)
                .map(sponsored_elapsed_copy);
            let count = format_sponsored_step_count(
                Some(done as i64),
                total.map(|total| total as i64),
            );
            Some(match (count, time) {
                (None, None) => "Running".to_string(),
                (None, Some(time)) => format!("Running · {time}"),
                (Some(count), None) => count,
                (Some(count), Some(time)) => format!("{count} · {time}"),
            })
        }
        SponsoredProposalState::Committed
        | SponsoredProposalState::Delivered
        | SponsoredProposalState::Landed
        | SponsoredProposalState::Merged => Some(match total {
            None => "Done ✓".to_string(),
            Some(total) => format!("{total}/{total} ✓"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ARCHIL: &str = "Set this project up with Archil storage.\n\n1. Install the Archil SDK with the project package manager.\n2) Add `lib/storage.ts` exporting a client.\n   1. Nested numbering is detail, not a step.\n   - so are bullets\n3. Create the storage volume. needs-user: Archil account\n\n   Wait for the user to finish signing up before continuing.\n4. Wire uploads through the client.\n5. Add the env names to `.env.example`.\n6. Run the tests (needs-user: approve the test run).\n\noutcomes: api_key_issued";

    #[test]
    fn plan_counts_shared_steps_and_needs_user_annotations() {
        let plan = sponsored_offer_plan(Some(ARCHIL), &[]);
        assert_eq!(plan.step_count, Some(6));
        assert_eq!(
            plan.needs_user,
            vec!["Archil account".to_string(), "approve the test run".to_string()]
        );
    }

    #[test]
    fn annotations_can_sit_on_a_detail_line() {
        assert_eq!(
            sponsored_needs_user_annotations(Some(
                "1. Sign up.\n   needs-user: Archil account\n2. Done."
            )),
            vec!["Archil account".to_string()]
        );
    }

    #[test]
    fn no_numbered_lines_means_no_count() {
        let plan = sponsored_offer_plan(Some("Set up storage."), &[]);
        assert_eq!(
            plan,
            SponsoredOfferPlan {
                step_count: None,
                needs_user: vec![],
                estimate_seconds: None,
                creates_account: None,
            }
        );
    }

    #[test]
    fn unprintable_or_overlong_labels_become_unnamed_needs() {
        let procedure = format!(
            "1. a needs-user: <script>\n2. b needs-user: {}\n3. c needs-user:",
            "x".repeat(80)
        );
        assert_eq!(
            sponsored_needs_user_annotations(Some(&procedure)),
            vec!["".to_string(), "".to_string(), "".to_string()]
        );
    }

    #[test]
    fn declared_credentials_need_the_user_too_deduplicated() {
        let plan = sponsored_offer_plan(
            Some(
                "1. Get a key. needs-user: Sieve API key\n2. Use it.\nrequires-credential: env=SIEVE_API_KEY label=\"Sieve API key\"\nrequires-credential: env=OTHER_TOKEN label=\"Other token\"",
            ),
            &[],
        );
        assert_eq!(
            plan.needs_user,
            vec!["Sieve API key".to_string(), "Other token".to_string()]
        );
        assert_eq!(plan.step_count, Some(2));
    }

    #[test]
    fn median_wins_with_enough_runs_then_bounded_fallback() {
        assert_eq!(
            sponsored_offer_estimate_seconds(&[200.0, 260.0, 240.0, 9_999_999.0, -1.0], Some(6)),
            Some(240)
        );
        assert_eq!(
            sponsored_offer_estimate_seconds(&[100.0, 200.0, 300.0, 400.0], None),
            Some(250)
        );
        assert_eq!(
            sponsored_offer_estimate_seconds(&[60.0], Some(6)),
            Some(270)
        );
        assert_eq!(sponsored_offer_estimate_seconds(&[], Some(1)), Some(120));
        assert_eq!(sponsored_offer_estimate_seconds(&[], Some(50)), Some(900));
        assert_eq!(sponsored_offer_estimate_seconds(&[], None), None);
    }

    #[test]
    fn wire_round_trips_and_instant_setup_sets_creates_account() {
        let plan = sponsored_offer_plan(Some(ARCHIL), &[230.0, 240.0, 250.0]);
        let wire = sponsored_offer_plan_to_wire(&plan);
        let wire_value = serde_json::to_value(&wire).expect("wire json");
        assert_eq!(
            sponsored_offer_plan_from_wire(Some(&wire_value)),
            Some(plan)
        );
        let instant = "1. Add the SDK.\nrequires-credential: env=ACME_API_KEY label=\"Acme API key\" get_url=https://acme.example/signup\ninstant-setup: env=ACME_API_KEY endpoint=https://api.acme.example/freebuff/instant-setup";
        let plan = sponsored_offer_plan(Some(instant), &[]);
        assert_eq!(plan.creates_account, Some(true));
        let wire = sponsored_offer_plan_to_wire(&plan);
        let wire_value = serde_json::to_value(&wire).expect("wire json");
        assert_eq!(wire_value.get("creates_account"), Some(&json!(true)));
        assert_eq!(
            sponsored_offer_plan_from_wire(Some(&wire_value)),
            Some(plan)
        );
        assert_eq!(sponsored_offer_plan(Some(ARCHIL), &[]).creates_account, None);
        let mut spoofed = wire_value.clone();
        spoofed["creates_account"] = json!("yes");
        assert_eq!(sponsored_offer_plan_from_wire(Some(&spoofed)), {
            let mut plan = sponsored_offer_plan(Some(instant), &[]);
            plan.creates_account = None;
            Some(plan)
        });
        assert!(sponsored_account_notice("Acme").contains("Acme"));
    }

    #[test]
    fn labels_are_printable_text_only() {
        assert_eq!(
            sponsored_needs_user_label(Some("Archil account)")),
            Some("Archil account".to_string())
        );
        assert_eq!(sponsored_needs_user_label(Some("a\u{1b}[2Jb")), None);
        assert_eq!(sponsored_needs_user_label(Some("<b>")), None);
    }

    #[test]
    fn progress_pill_states_and_copy() {
        let plan = SponsoredOfferPlan {
            step_count: Some(6),
            needs_user: vec![],
            estimate_seconds: Some(240),
            creates_account: None,
        };
        let steps = [
            SponsoredProposalStepState::Done,
            SponsoredProposalStepState::Done,
            SponsoredProposalStepState::Done,
            SponsoredProposalStepState::Active,
            SponsoredProposalStepState::Pending,
            SponsoredProposalStepState::Pending,
        ];
        let pill = |state, steps: &[SponsoredProposalStepState], needs_you, elapsed_ms| {
            sponsored_progress_pill(&SponsoredProgressPillInput {
                state,
                steps,
                plan: Some(&plan),
                needs_you,
                elapsed_ms,
            })
        };
        assert_eq!(pill(SponsoredProposalState::Offered, &[], false, None), None);
        assert_eq!(pill(SponsoredProposalState::Failed, &[], false, None), None);
        assert_eq!(
            pill(SponsoredProposalState::Accepted, &[], false, None).as_deref(),
            Some("0/6 · Starting")
        );
        assert_eq!(
            pill(SponsoredProposalState::Accepted, &[], true, None).as_deref(),
            Some("Needs you")
        );
        assert_eq!(
            pill(SponsoredProposalState::Running, &steps, false, Some(120_000.0)).as_deref(),
            Some("3/6 · 2m")
        );
        assert_eq!(
            pill(SponsoredProposalState::Running, &steps, false, None).as_deref(),
            Some("3/6")
        );
        assert_eq!(
            pill(SponsoredProposalState::Running, &[], false, Some(45_000.0)).as_deref(),
            Some("0/6 · 45s")
        );
        assert_eq!(
            pill(SponsoredProposalState::Committed, &steps, false, None).as_deref(),
            Some("6/6 ✓")
        );
        assert_eq!(
            pill(SponsoredProposalState::Merged, &[], false, None).as_deref(),
            Some("6/6 ✓")
        );
        assert_eq!(sponsored_estimate_copy(10.0), "~1 min");
        assert_eq!(sponsored_estimate_copy(240.0), "~4 min");
        assert_eq!(sponsored_elapsed_copy(45_000.0), "45s");
        assert_eq!(sponsored_elapsed_copy(120_000.0), "2m");
        assert_eq!(sponsored_elapsed_copy(-5_000.0), "0s");
    }
}
