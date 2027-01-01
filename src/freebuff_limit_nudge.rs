//! Near-limit nudge resolution for plans and free pools.
//! Ported from `common/src/util/freebuff-limit-nudge.ts`.

use serde_json::Value;

pub const FREEBUFF_NEAR_LIMIT_FRACTION: f64 = 0.8;

#[derive(Debug, Clone, PartialEq)]
pub enum FreebuffLimitNudgeState {
    Near {
        label: String,
        used: f64,
        limit: f64,
    },
    Wall {
        label: String,
    },
}

fn json_number(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(0.0)
}

pub fn resolve_freebuff_limit_nudge(
    subscription: Option<&Value>,
    rate_limits: Option<&Value>,
) -> Option<FreebuffLimitNudgeState> {
    if let Some(subscription) = subscription
        && subscription.get("tierId").and_then(Value::as_str).is_some()
        && let Some(usage) = subscription.get("usage")
    {
        if subscription
            .get("blockedBy")
            .and_then(Value::as_str)
            .is_some()
        {
            return Some(FreebuffLimitNudgeState::Wall {
                label: "your plan sessions".to_string(),
            });
        }
        let windows = [
            (
                "daily plan sessions",
                json_number(usage.get("dayUsed")),
                json_number(usage.get("dayLimit")),
            ),
            (
                "weekly plan sessions",
                json_number(usage.get("fiveDayUsed")),
                json_number(usage.get("fiveDayLimit")),
            ),
            (
                "monthly plan sessions",
                json_number(usage.get("monthUsed")),
                json_number(usage.get("monthLimit")),
            ),
        ];
        for (label, used, limit) in windows {
            if limit > 0.0 && used / limit >= FREEBUFF_NEAR_LIMIT_FRACTION && used < limit {
                return Some(FreebuffLimitNudgeState::Near {
                    label: label.to_string(),
                    used,
                    limit,
                });
            }
        }
        return None;
    }
    let rate_limits = rate_limits?;
    let rows = rate_limits.as_object()?;
    let mut best: Option<FreebuffLimitNudgeState> = None;
    for row in rows.values() {
        if !row.is_object() {
            continue;
        }
        let limit = json_number(row.get("limit"));
        let recent = json_number(row.get("recentCount"));
        if limit <= 0.0 {
            continue;
        }
        if recent >= limit {
            return Some(FreebuffLimitNudgeState::Wall {
                label: "your free sessions".to_string(),
            });
        }
        if recent / limit >= FREEBUFF_NEAR_LIMIT_FRACTION && best.is_none() {
            let pool_label = row.get("poolLabel").and_then(Value::as_str);
            best = Some(FreebuffLimitNudgeState::Near {
                label: match pool_label {
                    Some(label) => format!("{} sessions", label.to_lowercase()),
                    None => "your free sessions".to_string(),
                },
                used: recent,
                limit,
            });
        }
    }
    best
}
