//! Paid plan and free-window summaries.
//! Ported from `common/src/util/freebuff-plan-summary.ts`.

use serde_json::Value;

fn json_number(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(0.0)
}

fn json_string(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn format_plan_units(units: f64) -> String {
    let rounded = (units * 10.0).round() / 10.0;
    if (rounded.fract()).abs() < f64::EPSILON {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded:.1}")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FreebuffPlanWindow {
    pub label: String,
    pub used: f64,
    pub limit: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FreebuffPlanSummary {
    pub tier_name: String,
    pub windows: Vec<FreebuffPlanWindow>,
    pub blocked_label: Option<String>,
    pub blocked_resets_at: Option<String>,
    pub day_reset_at: String,
    pub period_ends_at: String,
}

pub fn format_plan_windows(summary: &FreebuffPlanSummary) -> String {
    summary
        .windows
        .iter()
        .map(|window| {
            format!(
                "{} {} of {}",
                window.label,
                format_plan_units(window.used),
                window.limit
            )
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn blocked_label(blocked_by: &str) -> Option<&'static str> {
    match blocked_by {
        "daily" => Some("today's plan sessions are used"),
        "five_day" => Some("weekly limit reached"),
        "monthly" => Some("this period's sessions are used"),
        "premium_daily" => Some("today's premium sessions are used"),
        _ => None,
    }
}

pub fn freebuff_plan_summary(info: Option<&Value>) -> Option<FreebuffPlanSummary> {
    let info = info?;
    let tier_id = info.get("tierId").and_then(Value::as_str)?;
    let usage = info.get("usage")?;
    let tier_name = info
        .get("tiers")
        .and_then(Value::as_array)
        .and_then(|tiers| {
            tiers
                .iter()
                .find(|tier| tier.get("current") == Some(&Value::Bool(true)))
                .and_then(|tier| tier.get("displayName"))
                .and_then(Value::as_str)
        })
        .unwrap_or(tier_id)
        .to_string();
    let day_reset_at = json_string(usage.get("dayResetAt"));
    let period_ends_at = json_string(usage.get("periodEndsAt"));
    let blocked_by = info.get("blockedBy").and_then(Value::as_str);
    let mut blocked_label_text = None;
    let mut blocked_resets_at = None;
    if let Some(blocked_by) = blocked_by
        && let Some(label) = blocked_label(blocked_by)
    {
        blocked_label_text = Some(label.to_string());
        if matches!(blocked_by, "daily" | "premium_daily") {
            blocked_resets_at = Some(day_reset_at.clone());
        } else if blocked_by == "monthly" {
            blocked_resets_at = Some(period_ends_at.clone());
        }
    }
    Some(FreebuffPlanSummary {
        tier_name,
        windows: vec![
            FreebuffPlanWindow {
                label: "today".to_string(),
                used: json_number(usage.get("dayUsed")),
                limit: json_number(usage.get("dayLimit")),
            },
            FreebuffPlanWindow {
                label: "week".to_string(),
                used: json_number(usage.get("fiveDayUsed")),
                limit: json_number(usage.get("fiveDayLimit")),
            },
            FreebuffPlanWindow {
                label: "month".to_string(),
                used: json_number(usage.get("monthUsed")),
                limit: json_number(usage.get("monthLimit")),
            },
        ],
        blocked_label: blocked_label_text,
        blocked_resets_at,
        day_reset_at,
        period_ends_at,
    })
}

pub fn freebuff_free_windows_summary(
    info: Option<&Value>,
) -> Option<(Vec<FreebuffPlanWindow>, String)> {
    let info = info?;
    Some((
        vec![
            FreebuffPlanWindow {
                label: "today".to_string(),
                used: json_number(info.get("dayUsed")),
                limit: json_number(info.get("dayLimit")),
            },
            FreebuffPlanWindow {
                label: "week".to_string(),
                used: json_number(info.get("weekUsed")),
                limit: json_number(info.get("weekLimit")),
            },
            FreebuffPlanWindow {
                label: "month".to_string(),
                used: json_number(info.get("monthUsed")),
                limit: json_number(info.get("monthLimit")),
            },
        ],
        json_string(info.get("dayResetAt")),
    ))
}
