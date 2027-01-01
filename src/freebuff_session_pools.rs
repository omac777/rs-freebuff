//! Freebuff session pools, model meter, price ordering and price changes.
//!
//! Port of `common/src/util/freebuff-session-pools.ts`,
//! `freebuff-price-order.ts`, `freebuff-price-changes.ts`,
//! `freebuff-peak-hours.ts`, and the multiplier text in `freebuff-hours.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;

pub const FREEBUCKS_PER_HOUR: f64 = 5.0;
pub const HOURS_LABEL: &str = "Hours";
pub const HOURS_RELABEL_NOTE: &str =
    "A 1x model uses one hour of your balance per session hour. A 3x model uses three.";
pub const DEEPSEEK_PEAK_HOUR_RANGES_UTC: [(u32, u32); 2] = [(1, 4), (6, 10)];
pub const DEEPSEEK_EXPENSIVE_WINDOW_LEAD_HOURS: u32 = 1;
pub const DEEPSEEK_EXPENSIVE_WINDOW_UTC: (u32, u32) = (0, 10);
pub const FALLBACK_WINDOW_TIME_ZONE: &str = "UTC";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffPriceChange {
    pub at: String,
    pub model_id: String,
    pub price: f64,
    pub tagline: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffOffPeakPrice {
    pub start_hour_utc: u32,
    pub end_hour_utc: u32,
    #[serde(default)]
    pub weekends_off_peak: Option<bool>,
    pub price: f64,
    pub regular_price: f64,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffFreebucksWindow {
    #[serde(default)]
    pub limit: f64,
    #[serde(default)]
    pub streak_bonus: Option<f64>,
    #[serde(default)]
    pub spent: f64,
    #[serde(default)]
    pub remaining: f64,
    #[serde(default)]
    pub reset_at: String,
    #[serde(default)]
    pub reset_time_zone: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub open_hours: Option<Vec<FreebuffFreebucksOpenHour>>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffFreebucksOpenHour {
    #[serde(default)]
    pub amount: f64,
    #[serde(default)]
    pub starts_at: String,
    #[serde(default)]
    pub ends_at: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffFreebucksMonthlyUsage {
    #[serde(default)]
    pub limit: f64,
    #[serde(default)]
    pub spent: f64,
    #[serde(default)]
    pub remaining: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffFreebucksWallet {
    #[serde(default)]
    pub balance: f64,
    #[serde(default)]
    pub monthly_bonus: f64,
    #[serde(default)]
    pub monthly_usage: Option<FreebuffFreebucksMonthlyUsage>,
    #[serde(default)]
    pub next_bonus_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffFreebucksInfo {
    #[serde(default)]
    pub quota_exempt: Option<bool>,
    pub balance: f64,
    #[serde(default)]
    pub claimable_grant_freebucks: Option<f64>,
    #[serde(default)]
    pub daily: FreebuffFreebucksWindow,
    #[serde(default)]
    pub wallet: FreebuffFreebucksWallet,
    #[serde(default)]
    pub spend_without_asking: Option<bool>,
    #[serde(default)]
    pub untimed_model_ids: Option<Vec<String>>,
    #[serde(default)]
    pub solo_discount: Option<f64>,
    #[serde(default)]
    pub solo_discount_excluded_model_ids: Option<Vec<String>>,
    #[serde(default)]
    pub plan_id: Option<String>,
    #[serde(default)]
    pub prices: BTreeMap<String, f64>,
    #[serde(default)]
    pub list_prices: Option<BTreeMap<String, f64>>,
    #[serde(default)]
    pub price_notices: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub price_changes: Option<Vec<FreebuffPriceChange>>,
    #[serde(default)]
    pub off_peak: Option<BTreeMap<String, FreebuffOffPeakPrice>>,
    #[serde(default)]
    pub plan_required_model_ids: Option<Vec<String>>,
    #[serde(default)]
    pub quiet_daily_meter: Option<bool>,
    #[serde(default)]
    pub upgrade_hidden: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffEntitlementBreakdown {
    #[serde(default)]
    pub subscription: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreebuffSessionRateLimit {
    pub model: String,
    #[serde(default)]
    pub pool: Option<String>,
    #[serde(default)]
    pub pool_label: Option<String>,
    #[serde(default)]
    pub counts_admissions: Option<bool>,
    #[serde(default)]
    pub entitlement_breakdown: Option<FreebuffEntitlementBreakdown>,
    #[serde(default)]
    pub period: Option<String>,
    #[serde(default)]
    pub reset_at: Option<String>,
    pub limit: i64,
    #[serde(default)]
    pub recent_count: i64,
}

fn datetime_from_ms(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

fn parse_instant_ms(value: &str) -> Option<i64> {
    let parsed =
        OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()?;
    Some(parsed.unix_timestamp() * 1000 + i64::from(parsed.millisecond()))
}

pub fn is_beijing_weekend(at_ms: i64) -> bool {
    let Some(shifted) = datetime_from_ms(at_ms + 8 * 60 * 60 * 1000) else {
        return false;
    };
    shifted.weekday().number_days_from_monday() >= 5
}

/// Which rate card applies at `at_ms`.
pub fn deepseek_pricing_window(at_ms: i64) -> &'static str {
    if is_beijing_weekend(at_ms) {
        return "off-peak";
    }
    let hour = (at_ms.div_euclid(3_600_000)).rem_euclid(24) as u32;
    if DEEPSEEK_PEAK_HOUR_RANGES_UTC
        .iter()
        .any(|(start, end)| hour >= *start && hour < *end)
    {
        "peak"
    } else {
        "off-peak"
    }
}

pub fn is_deepseek_expensive_window(at_ms: i64) -> bool {
    if is_beijing_weekend(at_ms) {
        return false;
    }
    let hour = (at_ms.div_euclid(3_600_000)).rem_euclid(24) as u32;
    let (start, end) = DEEPSEEK_EXPENSIVE_WINDOW_UTC;
    hour >= start && hour < end
}

pub fn deepseek_expensive_window_ends_at(at_ms: i64) -> i64 {
    if !is_deepseek_expensive_window(at_ms) {
        return at_ms;
    }
    let day_start = at_ms.div_euclid(86_400_000) * 86_400_000;
    day_start + i64::from(DEEPSEEK_EXPENSIVE_WINDOW_UTC.1) * 3_600_000
}

/// `5` -> `"1x"`, `10` -> `"2x"`, `0` -> `None`. Matches en-US display.
pub fn freebuff_model_multiplier_label(price_freebucks: Option<f64>) -> Option<String> {
    let price = price_freebucks?;
    if !price.is_finite() || price <= 0.0 {
        return None;
    }
    let multiplier = (price / FREEBUCKS_PER_HOUR * 10.0).round() / 10.0;
    Some(format_multiplier(multiplier))
}

fn format_multiplier(value: f64) -> String {
    if (value.fract()).abs() < f64::EPSILON {
        format!("{}x", value as i64)
    } else {
        format!("{value}x")
    }
}

pub fn freebuff_multiplier_text(price_freebucks: f64) -> String {
    freebuff_model_multiplier_label(Some(price_freebucks))
        .unwrap_or_else(|| if price_freebucks > 0.0 { "1x" } else { "free" }.to_string())
}

pub fn freebucks_to_hours(freebucks: f64) -> f64 {
    freebucks / FREEBUCKS_PER_HOUR
}

pub fn format_hours(freebucks: f64) -> String {
    let hours = ((freebucks.max(0.0) / FREEBUCKS_PER_HOUR) + 1e-9).floor();
    group_thousands(hours as i64)
}

fn group_thousands(value: i64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct OffPeakPriceAt {
    pub start_ms: i64,
    pub end_ms: i64,
    pub next_change_at_ms: i64,
    pub price: f64,
    pub tagline: String,
}

fn is_off_peak_at(offer: &FreebuffOffPeakPrice, at_ms: i64) -> bool {
    if offer.weekends_off_peak == Some(true) && is_beijing_weekend(at_ms) {
        return true;
    }
    let hour = (at_ms.div_euclid(3_600_000)).rem_euclid(24) as u32;
    let (start, end) = (offer.start_hour_utc, offer.end_hour_utc);
    if start < end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

fn next_price_change_at(offer: &FreebuffOffPeakPrice, now_ms: i64, active: bool) -> i64 {
    let hour = 3_600_000i64;
    let mut boundary = now_ms.div_euclid(hour) * hour;
    for _ in 0..(24 * 8) {
        boundary += hour;
        if is_off_peak_at(offer, boundary) != active {
            break;
        }
    }
    boundary
}

pub fn off_peak_price_at(offer: &FreebuffOffPeakPrice, now_ms: i64) -> OffPeakPriceAt {
    let day = 86_400_000i64;
    let day_start = now_ms.div_euclid(day) * day;
    let mut start = day_start + i64::from(offer.start_hour_utc) * 3_600_000;
    if start > now_ms {
        start -= day;
    }
    let mut end = (start.div_euclid(day) * day) + i64::from(offer.end_hour_utc) * 3_600_000;
    if end <= start {
        end += day;
    }
    if now_ms >= end {
        start += day;
        end += day;
    }
    let active = is_off_peak_at(offer, now_ms);
    let tagline = if active {
        format!(
            "Off-peak pricing · {} at peak",
            freebuff_multiplier_text(offer.regular_price)
        )
    } else {
        format!(
            "Peak pricing · {} off-peak",
            freebuff_multiplier_text(offer.price)
        )
    };
    OffPeakPriceAt {
        start_ms: start,
        end_ms: end,
        next_change_at_ms: next_price_change_at(offer, now_ms, active),
        price: if active {
            offer.price
        } else {
            offer.regular_price
        },
        tagline,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OffPeakRun {
    pub start_ms: i64,
    pub end_ms: i64,
    pub off_peak: bool,
}

pub fn off_peak_runs(offer: &FreebuffOffPeakPrice, now_ms: i64) -> Vec<OffPeakRun> {
    let hour = 3_600_000i64;
    let from = now_ms.div_euclid(hour) * hour - 24 * hour;
    let mut runs: Vec<OffPeakRun> = Vec::new();
    let mut at = from;
    while at < from + 9 * 24 * hour {
        let off_peak = is_off_peak_at(offer, at);
        if let Some(last) = runs.last_mut()
            && last.off_peak == off_peak
        {
            last.end_ms = at + hour;
        } else {
            runs.push(OffPeakRun {
                start_ms: at,
                end_ms: at + hour,
                off_peak,
            });
        }
        at += hour;
    }
    let len = runs.len();
    runs.into_iter()
        .enumerate()
        .filter(|(index, _)| *index > 0 && *index + 1 < len)
        .map(|(_, run)| run)
        .filter(|run| run.end_ms > now_ms && run.start_ms < now_ms + 7 * 24 * hour)
        .collect()
}

/// Apply the server's dated changes and recurring policies to new-session
/// quotes only.
pub fn apply_freebucks_price_changes(
    info: &FreebuffFreebucksInfo,
    now_ms: i64,
) -> FreebuffFreebucksInfo {
    let mut out = info.clone();
    let mut due: Vec<(i64, FreebuffPriceChange)> = info
        .price_changes
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter_map(|change| parse_instant_ms(&change.at).map(|at| (at, change.clone())))
        .filter(|(at, _)| *at <= now_ms)
        .collect();
    due.sort_by_key(|(at, _)| *at);
    let apply = |out: &mut FreebuffFreebucksInfo, model_id: &str, price: f64, tagline: &str| {
        let Some(current) = out.prices.get(model_id).copied() else {
            return;
        };
        if current != price {
            out.prices.insert(model_id.to_string(), price);
        }
        let notices = out.price_notices.get_or_insert_with(BTreeMap::new);
        if notices.get(model_id).map(String::as_str) != Some(tagline) {
            notices.insert(model_id.to_string(), tagline.to_string());
        }
    };
    for (_, change) in &due {
        apply(&mut out, &change.model_id, change.price, &change.tagline);
    }
    if let Some(off_peak) = &info.off_peak {
        for (model_id, offer) in off_peak {
            let current = off_peak_price_at(offer, now_ms);
            apply(&mut out, model_id, current.price, &current.tagline);
        }
    }
    if let Some(changes) = &out.price_changes {
        let remaining: Vec<FreebuffPriceChange> = changes
            .iter()
            .filter(|change| {
                parse_instant_ms(&change.at).is_some_and(|at| at > now_ms)
            })
            .cloned()
            .collect();
        out.price_changes = Some(remaining);
    }
    out
}

pub fn next_freebucks_price_change(
    info: Option<&FreebuffFreebucksInfo>,
    now_ms: i64,
) -> Option<i64> {
    let info = info?;
    let mut candidates: Vec<i64> = Vec::new();
    for change in info.price_changes.as_deref().unwrap_or(&[]) {
        if let Some(at) = parse_instant_ms(&change.at) {
            candidates.push(at);
        }
    }
    if let Some(off_peak) = &info.off_peak {
        for offer in off_peak.values() {
            candidates.push(off_peak_price_at(offer, now_ms).next_change_at_ms);
        }
    }
    candidates.into_iter().min()
}

// ---------------------------------------------------------------------------
// Price order
// ---------------------------------------------------------------------------

fn price_at(info: &FreebuffFreebucksInfo, model_id: &str) -> f64 {
    info.prices
        .get(model_id)
        .copied()
        .unwrap_or(f64::INFINITY)
}

fn list_price_at(info: &FreebuffFreebucksInfo, model_id: &str) -> f64 {
    info.list_prices
        .as_ref()
        .and_then(|prices| prices.get(model_id).copied())
        .or_else(|| info.prices.get(model_id).copied())
        .unwrap_or(f64::INFINITY)
}

fn order_of(a: f64, b: f64) -> std::cmp::Ordering {
    if a == b {
        std::cmp::Ordering::Equal
    } else if a < b {
        std::cmp::Ordering::Less
    } else {
        std::cmp::Ordering::Greater
    }
}

/// Cheapest first: current price, then regular price, then display name.
pub fn compare_by_freebucks_price(
    info: &FreebuffFreebucksInfo,
    a: (&str, &str),
    b: (&str, &str),
) -> std::cmp::Ordering {
    order_of(price_at(info, a.0), price_at(info, b.0))
        .then_with(|| order_of(list_price_at(info, a.0), list_price_at(info, b.0)))
        .then_with(|| a.1.cmp(b.1))
}

pub fn freebucks_list_price_for(
    info: Option<&FreebuffFreebucksInfo>,
    model_id: &str,
) -> Option<f64> {
    let info = info?;
    let price = info.prices.get(model_id).copied()?;
    let list_price = info
        .list_prices
        .as_ref()
        .and_then(|prices| prices.get(model_id).copied())?;
    (list_price > price).then_some(list_price)
}

pub fn freebucks_solo_discount_for(
    info: Option<&FreebuffFreebucksInfo>,
    model_id: &str,
    section: Option<&str>,
) -> f64 {
    if section == Some("powerful")
        || info
            .and_then(|info| info.solo_discount_excluded_model_ids.as_ref())
            .is_some_and(|ids| ids.iter().any(|id| id == model_id))
    {
        return 0.0;
    }
    info.and_then(|info| info.solo_discount).unwrap_or(0.0)
}

pub fn freebucks_row_price(
    info: Option<&FreebuffFreebucksInfo>,
    model_id: &str,
    quoted: Option<f64>,
    section: Option<&str>,
) -> (Option<f64>, Option<f64>) {
    let Some(quoted) = quoted else {
        return (None, None);
    };
    let price = (quoted - freebucks_solo_discount_for(info, model_id, section)).max(0.0);
    let list_price = freebucks_list_price_for(info, model_id)
        .or_else(|| (price < quoted).then_some(quoted));
    (Some(price), list_price)
}

// ---------------------------------------------------------------------------
// Section quotas and model meter
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct FreebuffSectionQuotas {
    pub header: Option<FreebuffSessionRateLimit>,
    pub per_model: BTreeMap<String, FreebuffSessionRateLimit>,
}

pub fn get_freebuff_section_quotas(
    models: &[String],
    quotas: Option<&BTreeMap<String, FreebuffSessionRateLimit>>,
) -> FreebuffSectionQuotas {
    let Some(quotas) = quotas else {
        return FreebuffSectionQuotas {
            header: None,
            per_model: BTreeMap::new(),
        };
    };
    let rows: Vec<&FreebuffSessionRateLimit> = models
        .iter()
        .filter_map(|model| quotas.get(model))
        .collect();
    if rows.is_empty() {
        return FreebuffSectionQuotas {
            header: None,
            per_model: BTreeMap::new(),
        };
    }
    let is_subscription = |quota: &FreebuffSessionRateLimit| {
        quota
            .entitlement_breakdown
            .as_ref()
            .is_some_and(|breakdown| breakdown.subscription.is_some())
    };
    let candidates: Vec<&FreebuffSessionRateLimit> =
        rows.iter().copied().filter(|quota| !is_subscription(quota)).collect();
    let header_rows: Vec<&FreebuffSessionRateLimit> = if candidates.is_empty() {
        rows.clone()
    } else {
        candidates
    };
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for quota in &header_rows {
        *counts.entry(pool_of_quota(quota)).or_insert(0) += 1;
    }
    let mut header_pool = pool_of_quota(header_rows[0]);
    for quota in &header_rows {
        let pool = pool_of_quota(quota);
        if counts.get(pool).copied().unwrap_or(0)
            > counts.get(header_pool).copied().unwrap_or(0)
        {
            header_pool = pool;
        }
    }
    let header_index = rows
        .iter()
        .position(|quota| is_header_row(quota, &header_rows) && pool_of_quota(quota) == header_pool);
    let header = header_index.map(|index| rows[index].clone());
    let mut per_model = BTreeMap::new();
    for (index, quota) in rows.iter().enumerate() {
        if Some(index) == header_index {
            continue;
        }
        if pool_of_quota(quota) != header_pool || is_subscription(quota) {
            per_model.insert(quota.model.clone(), (*quota).clone());
        }
    }
    FreebuffSectionQuotas { header, per_model }
}

// `header_rows` entries are clones of references from `rows`; first matching
// header row in `rows` is the header. Header rows are the first non-filtered
// row with the winning pool.
fn pool_of_quota(quota: &FreebuffSessionRateLimit) -> &str {
    quota.pool.as_deref().unwrap_or("")
}

fn is_header_row(
    quota: &FreebuffSessionRateLimit,
    header_rows: &[&FreebuffSessionRateLimit],
) -> bool {
    header_rows
        .iter()
        .any(|candidate| std::ptr::eq(*candidate, quota))
}

pub fn get_freebuff_shared_pool_quota(
    quotas: Option<&BTreeMap<String, FreebuffSessionRateLimit>>,
    prefer: Option<&dyn Fn(&str) -> bool>,
) -> Option<FreebuffSessionRateLimit> {
    let quotas = quotas?;
    let all: Vec<String> = quotas.keys().cloned().collect();
    let preferred: Vec<String> = match prefer {
        Some(prefer) => all
            .iter()
            .filter(|id| prefer(id))
            .cloned()
            .collect(),
        None => all.clone(),
    };
    let chosen = if preferred.is_empty() { all } else { preferred };
    get_freebuff_section_quotas(&chosen, Some(quotas)).header
}

pub fn format_freebuff_row_quota(quota: &FreebuffSessionRateLimit) -> String {
    let used = quota.recent_count.min(quota.limit);
    let count = format!(
        "{used} of {} {}",
        quota.limit,
        if quota.counts_admissions == Some(true) {
            "starts"
        } else {
            "used"
        }
    );
    match &quota.pool_label {
        Some(label) if !label.is_empty() => format!("{label}: {count}"),
        _ => count,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FreebuffModelBudget {
    pub price: f64,
    pub balance: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FreebuffModelMeter {
    pub budget: Option<FreebuffModelBudget>,
    pub quota: Option<FreebuffSessionRateLimit>,
    pub can_start: bool,
}

/// What `freebucks` means: `None` = undefined (no meter supplied),
/// `Some(None)` = wire null (refresh unavailable), `Some(Some(info))` = usable.
pub fn get_freebuff_model_meter(
    model: Option<&str>,
    freebucks: Option<Option<&FreebuffFreebucksInfo>>,
    quota: Option<FreebuffSessionRateLimit>,
    legacy_remaining: Option<f64>,
    now_ms: i64,
) -> FreebuffModelMeter {
    if let Some(None) = freebucks {
        return FreebuffModelMeter {
            budget: None,
            quota: None,
            can_start: true,
        };
    }
    let freebucks = freebucks.flatten().map(|info| {
        apply_freebucks_price_changes(info, now_ms)
    });
    let price = model.and_then(|model| {
        freebucks
            .as_ref()
            .and_then(|info| info.prices.get(model).copied())
    });
    if let (Some(price), Some(info)) = (price, freebucks.as_ref()) {
        let solo_discount = freebucks_solo_discount_for(Some(info), model.unwrap_or(""), None);
        let needed = (price - solo_discount).max(0.0);
        let can_start = info.quota_exempt == Some(true)
            || info.balance + info.claimable_grant_freebucks.unwrap_or(0.0) >= needed;
        return FreebuffModelMeter {
            budget: Some(FreebuffModelBudget {
                price,
                balance: info.balance,
            }),
            quota: None,
            can_start,
        };
    }
    let can_start = match &quota {
        Some(quota) => quota.recent_count < quota.limit,
        None => legacy_remaining.is_none_or(|remaining| remaining > 0.0),
    };
    FreebuffModelMeter {
        budget: None,
        quota,
        can_start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offer() -> FreebuffOffPeakPrice {
        FreebuffOffPeakPrice {
            start_hour_utc: 16,
            end_hour_utc: 0,
            weekends_off_peak: Some(true),
            price: 5.0,
            regular_price: 10.0,
            reason: None,
        }
    }

    #[test]
    fn multiplier_text_rounds() {
        assert_eq!(freebuff_model_multiplier_label(Some(5.0)).as_deref(), Some("1x"));
        assert_eq!(freebuff_model_multiplier_label(Some(10.0)).as_deref(), Some("2x"));
        assert_eq!(freebuff_model_multiplier_label(Some(2.5)).as_deref(), Some("0.5x"));
        assert_eq!(freebuff_model_multiplier_label(Some(0.0)), None);
        assert_eq!(freebuff_multiplier_text(0.0), "free");
        assert_eq!(format_hours(12_345.0), "2,469");
    }

    #[test]
    fn off_peak_window_and_runs() {
        // 2026-06-01 17:00 UTC (Monday) is off-peak under a 16-00 window.
        let now = parse_instant_ms("2026-06-01T17:00:00Z").unwrap();
        let state = off_peak_price_at(&offer(), now);
        assert_eq!(state.price, 5.0);
        assert_eq!(state.tagline, "Off-peak pricing · 2x at peak");
        assert!(state.next_change_at_ms > now);
        let runs = off_peak_runs(&offer(), now);
        assert!(!runs.is_empty());
        assert!(runs.iter().any(|run| run.off_peak));
    }

    #[test]
    fn applies_due_price_changes_and_keeps_future() {
        let mut info = FreebuffFreebucksInfo {
            balance: 10.0,
            prices: BTreeMap::from([("m".to_string(), 5.0)]),
            price_changes: Some(vec![
                FreebuffPriceChange {
                    at: "2026-12-01T00:00:00Z".into(),
                    model_id: "m".into(),
                    price: 10.0,
                    tagline: "New price".into(),
                },
                FreebuffPriceChange {
                    at: "2027-01-01T00:00:00Z".into(),
                    model_id: "m".into(),
                    price: 15.0,
                    tagline: "Later".into(),
                },
            ]),
            ..Default::default()
        };
        let now = parse_instant_ms("2026-12-31T00:00:00Z").unwrap();
        info = apply_freebucks_price_changes(&info, now);
        assert_eq!(info.prices["m"], 10.0);
        assert_eq!(info.price_notices.as_ref().unwrap()["m"], "New price");
        assert_eq!(info.price_changes.as_ref().unwrap().len(), 1);
        assert!(next_freebucks_price_change(Some(&info), now).is_some());
    }

    #[test]
    fn row_pricing_and_solo_discount() {
        let info = FreebuffFreebucksInfo {
            balance: 10.0,
            prices: BTreeMap::from([("m".into(), 10.0)]),
            solo_discount: Some(5.0),
            solo_discount_excluded_model_ids: Some(vec!["powerful".into()]),
            ..Default::default()
        };
        assert_eq!(
            freebucks_row_price(Some(&info), "m", Some(10.0), None),
            (Some(5.0), Some(10.0))
        );
        assert_eq!(
            freebucks_row_price(Some(&info), "powerful", Some(10.0), Some("powerful")),
            (Some(10.0), None)
        );
        let meter = get_freebuff_model_meter(
            Some("m"),
            Some(Some(&info)),
            None,
            None,
            parse_instant_ms("2026-12-31T00:00:00Z").unwrap(),
        );
        assert!(meter.can_start);
        assert_eq!(meter.budget.unwrap().price, 10.0);
    }

    #[test]
    fn quotas_split_by_pool() {
        let quotas = BTreeMap::from([
            (
                "a".to_string(),
                FreebuffSessionRateLimit {
                    model: "a".into(),
                    pool: Some("premium".into()),
                    pool_label: Some("Premium".into()),
                    counts_admissions: Some(true),
                    entitlement_breakdown: None,
                    period: None,
                    reset_at: None,
                    limit: 5,
                    recent_count: 1,
                },
            ),
            (
                "b".to_string(),
                FreebuffSessionRateLimit {
                    model: "b".into(),
                    pool: Some("deepseek".into()),
                    pool_label: Some("DeepSeek".into()),
                    counts_admissions: Some(true),
                    entitlement_breakdown: None,
                    period: None,
                    reset_at: None,
                    limit: 1,
                    recent_count: 1,
                },
            ),
        ]);
        let section = get_freebuff_section_quotas(&["a".into(), "b".into()], Some(&quotas));
        assert_eq!(section.header.as_ref().unwrap().model, "a");
        assert!(section.per_model.contains_key("b"));
        assert_eq!(
            format_freebuff_row_quota(section.per_model.get("b").unwrap()),
            "DeepSeek: 1 of 1 starts"
        );
    }
}
