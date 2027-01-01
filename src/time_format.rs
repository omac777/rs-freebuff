//! Reset-time formatting helper.
//! Ported from `cli/src/utils/time-format.ts` and `common/src/util/dates.ts`.

use time::OffsetDateTime;

pub fn format_time_until(
    reset_ms: i64,
    now_ms: i64,
    fallback: &str,
    include_sub_unit: bool,
) -> String {
    let diff_ms = reset_ms - now_ms;
    if diff_ms <= 0 {
        return fallback.to_string();
    }
    let diff_mins = diff_ms / (1000 * 60);
    let diff_hours = diff_mins / 60;
    let diff_days = diff_hours / 24;
    let remaining_hours = diff_hours % 24;
    let remaining_mins = diff_mins % 60;
    if diff_days > 0 {
        if include_sub_unit && remaining_hours > 0 {
            return format!("{diff_days}d {remaining_hours}h");
        }
        return format!("{diff_days}d");
    }
    if diff_hours > 0 {
        if include_sub_unit && remaining_mins > 0 {
            return format!("{diff_hours}h {remaining_mins}m");
        }
        return format!("{diff_hours}h");
    }
    format!("{diff_mins}m")
}

pub fn format_reset_time_long(reset_date: Option<&str>, now_ms: i64) -> String {
    let Some(reset_date) = reset_date else {
        return String::new();
    };
    let Ok(parsed) = OffsetDateTime::parse(
        reset_date,
        &time::format_description::well_known::Rfc3339,
    ) else {
        return "now".to_string();
    };
    let reset_ms = parsed.unix_timestamp_nanos() / 1_000_000;
    let reset_ms = i64::try_from(reset_ms).unwrap_or(0);
    format_time_until(reset_ms, now_ms, "now", true)
}

pub fn format_reset_time_long_epoch_ms(reset_ms: i64, now_ms: i64) -> String {
    format_time_until(reset_ms, now_ms, "now", true)
}
