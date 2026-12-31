//! Session countdown display helpers.
//!
//! Port of `cli/src/utils/freebuff-session-display.ts`.

pub const FREEBUFF_COUNTDOWN_VISIBLE_MS: i64 = 5 * 60_000;

pub fn format_freebuff_session_countdown(ms: i64) -> String {
    if ms <= 0 {
        return "expiring…".to_string();
    }
    let total_seconds = (ms + 999) / 1000;
    let minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    format!("{minutes}:{seconds:02}")
}

pub fn format_freebuff_session_remaining(ms: i64) -> String {
    if ms <= 0 {
        return "expiring…".to_string();
    }
    if ms < FREEBUFF_COUNTDOWN_VISIBLE_MS {
        return format!("{} left", format_freebuff_session_countdown(ms));
    }
    let total_minutes = (ms + 59_999) / 60_000;
    if total_minutes < 60 {
        return format!("{total_minutes}m left");
    }
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    if minutes == 0 {
        format!("{hours}h left")
    } else {
        format!("{hours}h {minutes}m left")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_formats() {
        assert_eq!(format_freebuff_session_countdown(0), "expiring…");
        assert_eq!(format_freebuff_session_countdown(61_000), "1:01");
        assert_eq!(format_freebuff_session_remaining(61_000), "1:01 left");
        assert_eq!(format_freebuff_session_remaining(10 * 60_000), "10m left");
        assert_eq!(format_freebuff_session_remaining(60 * 60_000), "1h left");
        assert_eq!(format_freebuff_session_remaining(75 * 60_000), "1h 15m left");
    }
}
