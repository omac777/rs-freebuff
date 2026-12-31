//! Premium session reset time and countdown.
//!
//! Port of `cli/src/utils/freebuff-premium-reset.ts` with native
//! `America/Los_Angeles` day bounds (no timezone database needed).

use time::{Date, Month, OffsetDateTime, Time};

pub const FREEBUFF_PREMIUM_SESSION_RESET_TIMEZONE: &str = "America/Los_Angeles";
use crate::freebuff_session_pools::FreebuffSessionRateLimit;

fn pacific_is_dst(instant_utc_ms: i64) -> bool {
    // DST starts second Sunday in March at 02:00 PST (10:00 UTC) and ends
    // first Sunday in November at 02:00 PDT (09:00 UTC).
    let year = OffsetDateTime::from_unix_timestamp(instant_utc_ms / 1000)
        .map(|dt| dt.year())
        .unwrap_or(1970);
    let Some(start) = nth_sunday_utc(year, Month::March, 2, 10) else {
        return false;
    };
    let Some(end) = nth_sunday_utc(year, Month::November, 1, 9) else {
        return false;
    };
    instant_utc_ms >= start && instant_utc_ms < end
}

fn nth_sunday_utc(year: i32, month: Month, nth: u8, hour: u8) -> Option<i64> {
    let first = Date::from_calendar_date(year, month, 1).ok()?;
    // Sunday = 0 in `weekday.number_from_sunday`.
    let first_sunday_day =
        1 + (7 - first.weekday().number_from_sunday()) % 7;
    let day = first_sunday_day + 7 * (nth - 1);
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let datetime = date.with_time(Time::from_hms(hour, 0, 0).ok()?).assume_utc();
    Some(datetime.unix_timestamp() * 1000)
}

fn timestamp_ms(datetime: OffsetDateTime) -> i64 {
    datetime.unix_timestamp() * 1000 + i64::from(datetime.millisecond())
}

/// UTC instants for the start of `local_date` in America/Los_Angeles.
fn pacific_midnight_utc_ms(year: i32, month: Month, day: u8) -> Option<i64> {
    let date = Date::from_calendar_date(year, month, day).ok()?;
    // Midnight is never inside a DST transition. Guess PST, then correct.
    let mut guess = date.with_time(Time::MIDNIGHT).assume_utc().unix_timestamp() * 1000 + 8 * 3_600_000;
    for _ in 0..3 {
        let offset_hours = if pacific_is_dst(guess) { 7 } else { 8 };
        guess = date.with_time(Time::MIDNIGHT).assume_utc().unix_timestamp() * 1000
            + offset_hours * 3_600_000;
    }
    Some(guess)
}

pub fn pacific_day_bounds(now_ms: i64) -> Option<(i64, i64)> {
    let local = now_ms + if pacific_is_dst(now_ms) { 7 } else { 8 } * 3_600_000;
    let date = OffsetDateTime::from_unix_timestamp(local.div_euclid(1000)).ok()?.date();
    let next = date.next_day()?;
    let starts = pacific_midnight_utc_ms(date.year(), date.month(), date.day())?;
    let resets = pacific_midnight_utc_ms(next.year(), next.month(), next.day())?;
    Some((starts, resets))
}

fn parse_instant_ms(value: &str) -> Option<i64> {
    OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(timestamp_ms)
}

/// Preferred reset instant from `quota.resetAt`, else next Pacific midnight.
pub fn get_freebuff_premium_reset_at(
    quota: Option<&FreebuffSessionRateLimit>,
    now_ms: i64,
) -> i64 {
    if let Some(server_reset) = quota.and_then(|quota| quota.reset_at.as_deref())
        && let Some(parsed) = parse_instant_ms(server_reset)
    {
        return parsed;
    }
    pacific_day_bounds(now_ms).map(|(_, resets)| resets).unwrap_or(now_ms)
}

pub fn format_freebuff_premium_reset_countdown(
    reset_at_ms: i64,
    now_ms: i64,
    with_days: bool,
) -> String {
    let diff_ms = reset_at_ms - now_ms;
    if diff_ms <= 0 {
        return "now".to_string();
    }
    let total_minutes = (diff_ms / 60_000).max(1);
    if with_days {
        let days = total_minutes / (60 * 24);
        if days > 0 {
            let hours = (total_minutes % (60 * 24)) / 60;
            return if hours == 0 {
                format!("{days}d")
            } else {
                format!("{days}d {hours}h")
            };
        }
    }
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    if hours == 0 {
        format!("{minutes}m")
    } else if minutes == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {minutes}m")
    }
}

/// The zone constant the reset fallback uses.
pub fn premium_reset_timezone() -> &'static str {
    FREEBUFF_PREMIUM_SESSION_RESET_TIMEZONE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(iso: &str) -> i64 {
        parse_instant_ms(iso).expect("valid instant")
    }

    #[test]
    fn pacific_day_bounds_handle_standard_and_daylight_time() {
        // 2026-01-15 12:00 UTC = 04:00 PST.
        let (start, reset) = pacific_day_bounds(ms("2026-01-15T12:00:00Z")).unwrap();
        assert_eq!(start, ms("2026-01-15T08:00:00Z"));
        assert_eq!(reset, ms("2026-01-16T08:00:00Z"));
        // 2026-07-15 12:00 UTC = 05:00 PDT.
        let (start, reset) = pacific_day_bounds(ms("2026-07-15T12:00:00Z")).unwrap();
        assert_eq!(start, ms("2026-07-15T07:00:00Z"));
        assert_eq!(reset, ms("2026-07-16T07:00:00Z"));
    }

    #[test]
    fn reset_prefers_server_time_and_formats_countdown() {
        let quota = FreebuffSessionRateLimit {
            model: "m".into(),
            pool: None,
            pool_label: None,
            counts_admissions: None,
            entitlement_breakdown: None,
            period: None,
            reset_at: Some("2026-01-15T08:00:00Z".into()),
            limit: 5,
            recent_count: 1,
        };
        let now = ms("2026-01-15T06:00:00Z");
        assert_eq!(
            get_freebuff_premium_reset_at(Some(&quota), now),
            ms("2026-01-15T08:00:00Z")
        );
        assert_eq!(
            format_freebuff_premium_reset_countdown(ms("2026-01-15T08:00:00Z"), now, false),
            "2h"
        );
        assert_eq!(
            format_freebuff_premium_reset_countdown(now + 2 * 86_400_000 + 5 * 3_600_000, now, true),
            "2d 5h"
        );
        assert_eq!(format_freebuff_premium_reset_countdown(now, now, false), "now");
        assert_eq!(premium_reset_timezone(), "America/Los_Angeles");
    }
}
