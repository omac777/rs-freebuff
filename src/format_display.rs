//! Small display formatters and streak-line helpers.
//!
//! Port of `format-session-units.ts`, `format-elapsed-time.ts`,
//! `format-timeout.ts`, `format-token-count.ts`,
//! `common/src/util/freebuff-streak-line.ts`, and `cli/src/utils/freebuff-wordmark.ts`.

pub const FREEBUFF_STREAK_WEEK: i64 = 7;
pub const FREEBUFF_STREAK_REWARDS_ENABLED: bool = true;

pub fn format_session_units(units: f64) -> String {
    if units.is_finite() && units.fract() == 0.0 {
        format!("{}", units as i64)
    } else {
        format!("{units:.1}")
    }
}

pub fn format_elapsed_time(elapsed_seconds: f64) -> String {
    if elapsed_seconds < 60.0 {
        return format_session_units(elapsed_seconds) + "s";
    }
    let hours = (elapsed_seconds / 3600.0).floor();
    let minutes = ((elapsed_seconds % 3600.0) / 60.0).floor();
    let seconds = elapsed_seconds % 60.0;
    if hours > 0.0 {
        return if minutes > 0.0 {
            format!("{}h {}m", format_session_units(hours), format_session_units(minutes))
        } else {
            format!("{}h", format_session_units(hours))
        };
    }
    if seconds > 0.0 {
        format!(
            "{}m {}s",
            format_session_units(minutes),
            format_session_units(seconds)
        )
    } else {
        format!("{}m", format_session_units(minutes))
    }
}

pub fn format_timeout(timeout_seconds: f64) -> String {
    if !timeout_seconds.is_finite() || timeout_seconds < 0.0 {
        return "no timeout".to_string();
    }
    let rounded = (timeout_seconds + 0.5).floor() as i64;
    if rounded >= 3600 && rounded % 3600 == 0 {
        return format!("{}h timeout", rounded / 3600);
    }
    if rounded >= 60 && rounded % 60 == 0 {
        return format!("{}m timeout", rounded / 60);
    }
    format!("{rounded}s timeout")
}

pub fn format_token_count(tokens: f64) -> String {
    if !tokens.is_finite() || tokens < 0.0 {
        return "0".to_string();
    }
    if tokens < 1000.0 {
        return format!("{}", (tokens + 0.5).floor() as i64);
    }
    let format = |value: f64, suffix: &str| {
        let rounded = (value * 10.0).round() / 10.0;
        let text = if rounded.fract() == 0.0 {
            format!("{}", rounded as i64)
        } else {
            format!("{rounded:.1}")
        };
        format!("{text}{suffix}")
    };
    if ((tokens / 100.0).round() / 10.0) < 1000.0 {
        format(tokens / 1000.0, "K")
    } else {
        format(tokens / 1_000_000.0, "M")
    }
}

pub fn format_context_usage(tokens: f64, context_window: f64) -> Option<String> {
    if !tokens.is_finite() || tokens <= 0.0 {
        return None;
    }
    if !context_window.is_finite() || context_window <= 0.0 {
        return Some(format_token_count(tokens));
    }
    let percent = (((tokens / context_window) * 100.0).round() as i64).clamp(1, 100);
    Some(format!("{} ({percent}%)", format_token_count(tokens)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffStreakLine {
    pub label: String,
    pub dots: String,
    pub progress_filled: i64,
    pub progress_total: i64,
    pub progress_beyond: bool,
}

pub fn get_freebuff_streak_week_slots(streak: i64, today_used: bool) -> Vec<&'static str> {
    let filled = streak.clamp(0, FREEBUFF_STREAK_WEEK);
    (0..FREEBUFF_STREAK_WEEK)
        .map(|index| {
            if index < filled {
                "done"
            } else if index == filled && !today_used {
                "today"
            } else {
                "empty"
            }
        })
        .collect()
}

pub fn get_freebuff_streak_line(
    streak: i64,
    filled_char: &str,
    empty_char: &str,
) -> Option<FreebuffStreakLine> {
    if streak <= 0 {
        return None;
    }
    let filled = streak.min(FREEBUFF_STREAK_WEEK);
    let beyond = streak > FREEBUFF_STREAK_WEEK;
    let dots = format!(
        "{}{}{}",
        filled_char.repeat(filled as usize),
        empty_char.repeat((FREEBUFF_STREAK_WEEK - filled) as usize),
        if beyond { "+" } else { "" }
    );
    Some(FreebuffStreakLine {
        label: format!("{streak} day streak"),
        dots,
        progress_filled: filled,
        progress_total: FREEBUFF_STREAK_WEEK,
        progress_beyond: beyond,
    })
}

pub fn get_freebuff_streak_bonus_note(streak: i64) -> Option<String> {
    if !FREEBUFF_STREAK_REWARDS_ENABLED || streak <= 0 {
        return None;
    }
    Some("🎁 Every streak day earns XP toward rewards".to_string())
}

pub const TERMINAL_DOT_FILLED: &str = "●";
pub const TERMINAL_DOT_EMPTY: &str = "○";

pub fn get_terminal_streak_line(streak: i64) -> Option<FreebuffStreakLine> {
    get_freebuff_streak_line(streak, TERMINAL_DOT_FILLED, TERMINAL_DOT_EMPTY)
}

pub const FREEBUFF_STREAK_BONUS_MIN_HEIGHT: i64 = 30;

pub fn get_freebuff_streak_bonus_note_for_layout(
    streak: i64,
    terminal_height: i64,
    available_width: usize,
) -> Option<String> {
    if terminal_height < FREEBUFF_STREAK_BONUS_MIN_HEIGHT {
        return None;
    }
    let note = get_freebuff_streak_bonus_note(streak)?;
    (note.chars().count() <= available_width).then_some(note)
}

pub const FREEBUFF_WORDMARK: &str = r###"███████████                        ██                 ▄████  ▄██
███▀▀▀▀▀▀▀▀                        ██                 ██    ██▀
███ █████  ██████ ▄█████   ▄████▄  ██████▄  ██   ██ ████████████
███ ███▀▀  ██▀   ███▄▄▄██ ██▄▄▄███ ██   ▀██ ██   ██   ██    ██
███ ███    ███   ███▀▀▀▀▀ ██▀▀▀▀▀  ██▄  ▄██ ██▄  ██   ██    ██
███ ██▀    ██▀    ▀█████   ▀████▀  ██████▀   ▀████▀   ██    ██"###;

pub const FREEBUFF_WORDMARK_COMPACT: &str = r###"███████               █           ███ ██
██▀███▀▄▄▄  ▄▄    ▄▄  █▄▄▄  ▄  ▄ ██▄▄▄█▄
██████ ██▀ █▀▀█▄▄█▀██ █▀▀█▄▀█ ██▀██▀▀▀█▀
████   ██  █▀▀▀▀██▀▀▀ █  ██▀█ ██ ██   █
████   █▀  ▀███  ███  ████  ███▀ ██   █"###;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatters_match_examples() {
        assert_eq!(format_session_units(2.0), "2");
        assert_eq!(format_session_units(1.32), "1.3");
        assert_eq!(format_elapsed_time(30.0), "30s");
        assert_eq!(format_elapsed_time(90.0), "1m 30s");
        assert_eq!(format_elapsed_time(3700.0), "1h 1m");
        assert_eq!(format_timeout(-1.0), "no timeout");
        assert_eq!(format_timeout(120.0), "2m timeout");
        assert_eq!(format_timeout(90.0), "90s timeout");
        assert_eq!(format_token_count(982.0), "982");
        assert_eq!(format_token_count(14231.0), "14.2K");
        assert_eq!(format_token_count(999_960.0), "1M");
        assert_eq!(format_token_count(1_250_000.0), "1.3M");
        assert_eq!(
            format_context_usage(14231.0, 200_000.0).as_deref(),
            Some("14.2K (7%)")
        );
    }

    #[test]
    fn streak_line_and_slots() {
        let line = get_terminal_streak_line(2).unwrap();
        assert_eq!(line.label, "2 day streak");
        assert_eq!(line.dots, "●●○○○○○");
        let beyond = get_terminal_streak_line(9).unwrap();
        assert!(beyond.progress_beyond);
        assert_eq!(beyond.dots, "●●●●●●●+");
        assert!(get_terminal_streak_line(0).is_none());
        let slots = get_freebuff_streak_week_slots(2, false);
        assert_eq!(&slots[..3], &["done", "done", "today"]);
    }
}
