//! Freebuff usage summary, lifetime token totals, and activity grid.
//! Ported from `common/src/util/freebuff-usage-summary.ts`.

use serde_json::{Map, Value, json};

use crate::freebuff_streak::{add_days_to_date_key, calculate_freebuff_streak};
use crate::freebuff_streak::FREEBUFF_STREAK_TIME_ZONE;

pub const FREEBUFF_USAGE_MAP_DAYS: i64 = 365;

pub fn calculate_longest_freebuff_streak(date_keys: &[String]) -> i64 {
    let mut sorted: Vec<&str> = date_keys.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted.dedup();
    let mut longest = 0i64;
    let mut run = 0i64;
    let mut previous: Option<&str> = None;
    for date_key in sorted {
        run = match previous {
            Some(prev) if add_days_to_date_key(prev, 1) == date_key => run + 1,
            _ => 1,
        };
        previous = Some(date_key);
        longest = longest.max(run);
    }
    longest
}

#[allow(clippy::too_many_arguments)]
pub fn build_freebuff_usage_summary(
    active_dates: &[String],
    today_date_key: &str,
    recent: Option<Value>,
    sessions_by_model: &[Value],
    session_charges: Option<&[Value]>,
    session_charges_days: Option<i64>,
    window_days: Option<i64>,
    time_zone: Option<&str>,
) -> Value {
    let window_days = window_days.unwrap_or(FREEBUFF_USAGE_MAP_DAYS).max(1);
    let mut all_dates: Vec<String> = active_dates
        .iter()
        .filter(|date| date.as_str() <= today_date_key)
        .cloned()
        .collect();
    all_dates.sort();
    all_dates.dedup();
    let window_start = add_days_to_date_key(today_date_key, -(window_days - 1));
    let streak = calculate_freebuff_streak(&all_dates, today_date_key);
    let window_dates: Vec<String> = all_dates
        .iter()
        .filter(|date| date.as_str() >= window_start.as_str())
        .cloned()
        .collect();
    let mut out = Map::new();
    out.insert(
        "timeZone".to_string(),
        json!(time_zone.unwrap_or(FREEBUFF_STREAK_TIME_ZONE)),
    );
    out.insert("todayDateKey".to_string(), json!(today_date_key));
    out.insert(
        "streak".to_string(),
        json!({
            "current": streak.streak,
            "longest": calculate_longest_freebuff_streak(&all_dates),
            "todayUsed": streak.today_used,
            "lastUsageDate": streak.last_usage_date
        }),
    );
    out.insert("activeDates".to_string(), json!(window_dates));
    out.insert("windowDays".to_string(), json!(window_days));
    out.insert("allTimeActiveDays".to_string(), json!(all_dates.len()));
    out.insert(
        "recent".to_string(),
        recent.unwrap_or(Value::Null),
    );
    out.insert("sessionsByModel".to_string(), json!(sessions_by_model));
    if let Some(charges) = session_charges {
        out.insert("sessionCharges".to_string(), json!(charges));
        if let Some(days) = session_charges_days
            && days != 0
        {
            out.insert("sessionChargesDays".to_string(), json!(days));
        }
    }
    Value::Object(out)
}

pub fn summarize_freebuff_lifetime_tokens(
    stored: &[Value],
    live: &[Value],
    live_from: &str,
    today_date_key: &str,
    window_days: Option<i64>,
) -> Value {
    use std::collections::BTreeMap;
    let mut by_date: BTreeMap<String, (f64, f64, f64)> = BTreeMap::new();
    let mut add = |row: &Value| {
        let Some(date) = row.get("date").and_then(Value::as_str) else {
            return;
        };
        let input = row.get("inputTokens").and_then(Value::as_f64).unwrap_or(0.0);
        let output = row
            .get("outputTokens")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let cost = row.get("costUsd").and_then(Value::as_f64).unwrap_or(0.0);
        let entry = by_date.entry(date.to_string()).or_insert((0.0, 0.0, 0.0));
        entry.0 += input;
        entry.1 += output;
        entry.2 += cost;
    };
    for row in stored {
        if row
            .get("date")
            .and_then(Value::as_str)
            .is_some_and(|date| date < live_from)
        {
            add(row);
        }
    }
    for row in live {
        if row
            .get("date")
            .and_then(Value::as_str)
            .is_some_and(|date| date >= live_from)
        {
            add(row);
        }
    }
    let window_days = window_days.unwrap_or(FREEBUFF_USAGE_MAP_DAYS).max(1);
    let window_start = add_days_to_date_key(today_date_key, -window_days);
    let mut input_tokens = 0.0;
    let mut output_tokens = 0.0;
    let mut cost_usd = 0.0;
    let mut peak_day: Option<Value> = None;
    let mut first_date: Option<String> = None;
    let mut days: Vec<Value> = Vec::new();
    for (date, (input, output, cost)) in &by_date {
        let tokens = input + output;
        if tokens <= 0.0 {
            continue;
        }
        input_tokens += input;
        output_tokens += output;
        cost_usd += cost;
        if first_date.is_none() {
            first_date = Some(date.clone());
        }
        let is_peak = peak_day
            .as_ref()
            .and_then(|value| value.get("tokens").and_then(Value::as_f64))
            .is_none_or(|current| tokens > current);
        if is_peak {
            peak_day = Some(json!({ "date": date, "tokens": tokens }));
        }
        if date.as_str() >= window_start.as_str() {
            days.push(json!({ "date": date, "tokens": tokens }));
        }
    }
    json!({
        "totalTokens": input_tokens + output_tokens,
        "inputTokens": input_tokens,
        "outputTokens": output_tokens,
        "costUsd": cost_usd,
        "peakDay": peak_day,
        "firstDate": first_date,
        "days": days
    })
}

pub fn freebuff_token_level(tokens: f64, quartiles: Option<[f64; 3]>) -> u8 {
    if tokens <= 0.0 {
        return 0;
    }
    let Some([q25, q50, q75]) = quartiles else {
        return 4;
    };
    if tokens <= q25 {
        1
    } else if tokens <= q50 {
        2
    } else if tokens <= q75 {
        3
    } else {
        4
    }
}

pub fn freebuff_token_quartiles(values: &[f64]) -> Option<[f64; 3]> {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|value| *value > 0.0).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let at = |p: f64| -> f64 {
        let index = (p * (sorted.len() - 1) as f64).floor() as usize;
        sorted[index]
    };
    Some([at(0.25), at(0.5), at(0.75)])
}

pub fn build_freebuff_usage_grid(
    active_dates: &[String],
    today_date_key: &str,
    window_days: i64,
    today_weekday: i64,
    token_days: Option<&[Value]>,
) -> Vec<Value> {
    use std::collections::{HashMap, HashSet};
    let active: HashSet<&str> = active_dates.iter().map(String::as_str).collect();
    let tokens: Option<HashMap<String, f64>> = token_days.map(|days| {
        days.iter()
            .filter_map(|day| {
                Some((
                    day.get("date")?.as_str()?.to_string(),
                    day.get("tokens")?.as_f64()?,
                ))
            })
            .collect()
    });
    let trailing_pad = 6 - today_weekday;
    let start = add_days_to_date_key(today_date_key, -(window_days - 1));
    let leading_pad = (7 - ((window_days + trailing_pad).rem_euclid(7))).rem_euclid(7);
    let mut cells: Vec<Value> = vec![Value::Null; leading_pad as usize];
    let dates: Vec<String> = (0..window_days)
        .map(|index| add_days_to_date_key(&start, index))
        .collect();
    let quartiles = tokens.as_ref().map(|tokens| {
        let values: Vec<f64> = dates
            .iter()
            .filter(|date| active.contains(date.as_str()))
            .map(|date| tokens.get(date).copied().unwrap_or(0.0))
            .collect();
        freebuff_token_quartiles(&values)
    });
    for date in &dates {
        let is_active = active.contains(date.as_str());
        if let Some(tokens) = &tokens {
            let day_tokens = if is_active {
                tokens.get(date).copied().unwrap_or(0.0)
            } else {
                0.0
            };
            let level = if is_active {
                freebuff_token_level(day_tokens, quartiles.flatten()).max(1)
            } else {
                0
            };
            cells.push(json!({
                "date": date,
                "active": is_active,
                "level": level,
                "tokens": day_tokens
            }));
        } else {
            cells.push(json!({
                "date": date,
                "active": is_active,
                "level": if is_active { 4 } else { 0 }
            }));
        }
    }
    cells.extend(std::iter::repeat_n(Value::Null, trailing_pad.max(0) as usize));
    cells
}
