//! UTC day-string helpers.
//! Ported from `common/src/util/utc-days.ts`.

use time::{Date, Duration, Month, OffsetDateTime};

fn parse_day(day: &str) -> Option<Date> {
    let mut parts = day.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    let month = Month::try_from(month).ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

fn format_day(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

pub fn shift_utc_day(day: &str, delta: i64) -> String {
    match parse_day(day) {
        Some(date) => match date.checked_add(Duration::days(delta)) {
            Some(shifted) => format_day(shifted),
            None => day.to_string(),
        },
        None => day.to_string(),
    }
}

pub fn today_utc() -> String {
    format_day(OffsetDateTime::now_utc().date())
}

pub fn day_window_bounds(day: &str) -> (String, String) {
    (
        format!("{day}T00:00:00.000Z"),
        format!("{}T00:00:00.000Z", shift_utc_day(day, 1)),
    )
}

pub fn trailing_utc_days(today: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|i| shift_utc_day(today, -(count as i64 - i as i64)))
        .collect()
}
