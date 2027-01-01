//! Freebuff usage dates, streak calculation, and daily reward pool.
//! Ported from `common/src/util/freebuff-streak.ts`.

use time::OffsetDateTime;

use crate::freebuff_premium_reset::pacific_day_bounds;

pub const FREEBUFF_STREAK_TIME_ZONE: &str = "America/Los_Angeles";
pub const FREEBUFF_REWARD_REFERRAL_ENABLED: bool = true;
pub const FREEBUFF_STREAK_REWARD_BONUS_ENABLED: bool = true;
pub const FREEBUFF_STREAK_REWARDS_ENABLED: bool = true;
pub const FREEBUFF_STREAK_REWARD_INTERVAL_DAYS: i64 = 7;
pub const FREEBUFF_STREAK_REWARD_BONUS_MAX_MULTIPLIER: i64 = 4;
pub const FREEBUFF_STREAK_BONUS_SESSION_UNITS: i64 = 1;

fn day_from_key(date_key: &str) -> Option<String> {
    // Validate by parsing YYYY-MM-DD; shift using calendar math.
    let mut parts = date_key.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    let month = time::Month::try_from(month).ok()?;
    let date = time::Date::from_calendar_date(year, month, day).ok()?;
    Some(format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    ))
}

pub fn get_freebuff_usage_date_key(now_ms: i64) -> String {
    if let Some((start_ms, _)) = pacific_day_bounds(now_ms)
        && let Ok(datetime) = OffsetDateTime::from_unix_timestamp(start_ms / 1000)
    {
        return format!(
            "{:04}-{:02}-{:02}",
            datetime.year(),
            u8::from(datetime.month()),
            datetime.day()
        );
    }
    let fallback = OffsetDateTime::from_unix_timestamp(now_ms / 1000)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}-{:02}-{:02}",
        fallback.year(),
        u8::from(fallback.month()),
        fallback.day()
    )
}

pub fn add_days_to_date_key(date_key: &str, days: i64) -> String {
    let Some(normalized) = day_from_key(date_key) else {
        return date_key.to_string();
    };
    let mut parts = normalized.split('-');
    let year: i32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(1970);
    let month: u8 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(1);
    let day: u8 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(1);
    let Ok(month) = time::Month::try_from(month) else {
        return date_key.to_string();
    };
    let Ok(date) = time::Date::from_calendar_date(year, month, day) else {
        return date_key.to_string();
    };
    match date.checked_add(time::Duration::days(days)) {
        Some(shifted) => format!(
            "{:04}-{:02}-{:02}",
            shifted.year(),
            u8::from(shifted.month()),
            shifted.day()
        ),
        None => date_key.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffStreakResult {
    pub streak: i64,
    pub today_used: bool,
    pub last_usage_date: Option<String>,
}

pub fn calculate_freebuff_streak(
    usage_dates: &[String],
    today_date_key: &str,
) -> FreebuffStreakResult {
    let usable: std::collections::HashSet<&String> = usage_dates
        .iter()
        .filter(|date| date.as_str() <= today_date_key)
        .collect();
    let last_usage_date = usage_dates
        .iter()
        .filter(|date| date.as_str() <= today_date_key)
        .max()
        .cloned();
    let today_used = usable.contains(&today_date_key.to_string());
    let mut anchor = today_date_key.to_string();
    if !today_used {
        let yesterday = add_days_to_date_key(today_date_key, -1);
        if !usable.contains(&yesterday) {
            return FreebuffStreakResult {
                streak: 0,
                today_used,
                last_usage_date,
            };
        }
        anchor = yesterday;
    }
    let mut streak = 0i64;
    let mut cursor = anchor;
    while usable.contains(&cursor) {
        streak += 1;
        cursor = add_days_to_date_key(&cursor, -1);
    }
    FreebuffStreakResult {
        streak,
        today_used,
        last_usage_date,
    }
}

pub fn is_freebuff_streak_glm_bonus_active() -> bool {
    FREEBUFF_STREAK_REWARDS_ENABLED
        && FREEBUFF_STREAK_REWARD_BONUS_ENABLED
        && FREEBUFF_REWARD_REFERRAL_ENABLED
}

pub fn get_freebuff_streak_glm_weekly_units(streak: i64) -> i64 {
    let tiers = (streak / FREEBUFF_STREAK_REWARD_INTERVAL_DAYS)
        .min(FREEBUFF_STREAK_REWARD_BONUS_MAX_MULTIPLIER);
    tiers * FREEBUFF_STREAK_BONUS_SESSION_UNITS
}

pub fn get_freebuff_streak_glm_bonus_units(usage_dates: &[String], today_date_key: &str) -> i64 {
    if !is_freebuff_streak_glm_bonus_active() {
        return 0;
    }
    let result = calculate_freebuff_streak(usage_dates, today_date_key);
    get_freebuff_streak_glm_weekly_units(result.streak)
}

pub fn get_freebuff_daily_streak_reward_pool(
    streak: i64,
    today_used: bool,
    access_tier: &str,
) -> Option<&'static str> {
    if !FREEBUFF_STREAK_REWARDS_ENABLED || !today_used {
        return None;
    }
    if streak < FREEBUFF_STREAK_REWARD_INTERVAL_DAYS {
        return None;
    }
    Some(if access_tier == "limited" {
        "limited"
    } else {
        "premium"
    })
}
