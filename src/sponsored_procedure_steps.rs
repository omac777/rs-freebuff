//! THE step list of a sponsored procedure, and the step count formatter.
//! Ported from `common/src/ads/sponsored-procedure-steps.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredProcedureStep {
    pub number: usize,
    pub text: String,
    pub needs_user: bool,
}

static NUMBERED_STEP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]{1,2})\s*(?:[.)]|\s-)\s+(\S.*)$").expect("numbered step pattern is valid")
});

static NEEDS_USER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:",
        r"\b(?:log|sign) ?in (?:to|on|at)\b",
        r"|\bsign ?up (?:for|at|on|with)\b",
        r"|\bcreate (?:an? |your )?(?:[A-Za-z0-9_]+ )?account (?:on|at|with)\b",
        r"|\bin (?:the|a|your) browser\b",
        r"|\bopens? (?:a|the) browser\b",
        r"|\boauth consent\b",
        r"|\benter (?:a |your )?(?:payment|credit card|billing)\b",
        r"|\b(?:confirm|verify) your email\b",
        r"|\bconfirmation (?:email|link)\b",
        r"|\bask (?:the )?user\b",
        r"|\bthe user (?:must|should|needs to|will|can|completes?|approves?|enters?|pastes?|signs?|logs?)\b",
        r")"
    ))
    .expect("needs-user pattern is valid")
});

static WHITESPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("whitespace pattern is valid"));

/// Whether a step's own wording says only a human can do it.
pub fn sponsored_step_needs_user(text: &str) -> bool {
    NEEDS_USER.is_match(text)
}

/// The procedure's numbered steps, in order.
pub fn parse_sponsored_procedure_steps(procedure: Option<&str>) -> Vec<SponsoredProcedureStep> {
    let Some(procedure) = procedure.filter(|text| !text.is_empty()) else {
        return Vec::new();
    };
    let normalized = procedure.replace("\r\n", "\n").replace('\r', "\n");
    struct Item {
        indent: usize,
        number: usize,
        text: String,
    }
    let mut items: Vec<Item> = Vec::new();
    for line in normalized.split('\n') {
        let trimmed_start = line.trim_start();
        let indent = line.len() - trimmed_start.len();
        let trimmed = line.trim();
        if let Some(captures) = NUMBERED_STEP.captures(trimmed) {
            let number = captures
                .get(1)
                .and_then(|value| value.as_str().parse::<usize>().ok())
                .unwrap_or(0);
            let text = captures
                .get(2)
                .map_or("", |value| value.as_str())
                .trim()
                .to_string();
            items.push(Item {
                indent,
                number,
                text,
            });
        } else if let Some(last) = items.last_mut()
            && !trimmed.is_empty()
            && indent > last.indent
        {
            last.text.push(' ');
            last.text.push_str(trimmed);
        }
    }
    if items.is_empty() {
        return Vec::new();
    }
    let top = items.iter().map(|item| item.indent).min().unwrap_or(0);
    let mut steps: Vec<SponsoredProcedureStep> = Vec::new();
    for item in items {
        if item.indent != top {
            if let Some(last) = steps.last_mut() {
                last.text.push(' ');
                last.text.push_str(&item.text);
            }
            continue;
        }
        if !steps.is_empty() && item.number == 1 {
            break;
        }
        let text = WHITESPACE.replace_all(&item.text, " ").to_string();
        let needs_user = sponsored_step_needs_user(&text);
        steps.push(SponsoredProcedureStep {
            number: steps.len() + 1,
            text,
            needs_user,
        });
    }
    steps
}

pub struct SponsoredStepState<'a> {
    pub state: &'a str,
}

/// How many of `steps` are done, by the card's per-step state.
pub fn sponsored_done_step_count(steps: Option<&[SponsoredStepState<'_>]>) -> usize {
    steps
        .unwrap_or(&[])
        .iter()
        .filter(|step| step.state == "done")
        .count()
}

/// The one way an N/M step count is printed, or `None` when total is unknown.
pub fn format_sponsored_step_count(
    completed: Option<i64>,
    total: Option<i64>,
) -> Option<String> {
    let total = total.filter(|total| *total > 0)?;
    let done = completed.unwrap_or(0).clamp(0, total);
    Some(format!("{done}/{total}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_numbered_steps_and_restarts() {
        let steps = parse_sponsored_procedure_steps(Some(
            "1. Install dependencies\n2) Log in to the dashboard\n   wrapped line\n3 - Run tests\n\n1. Next list",
        ));
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].number, 1);
        assert!(steps[1].needs_user);
        assert_eq!(steps[2].text, "Run tests");
    }

    #[test]
    fn step_count_clamps_and_hides_unknown_total() {
        assert_eq!(format_sponsored_step_count(Some(3), Some(8)).as_deref(), Some("3/8"));
        assert_eq!(format_sponsored_step_count(Some(12), Some(8)).as_deref(), Some("8/8"));
        assert_eq!(format_sponsored_step_count(None, None), None);
    }
}
