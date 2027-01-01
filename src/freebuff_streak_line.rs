//! Streak line label, progress dots, slots, and perk note.
//! Ported from `common/src/util/freebuff-streak-line.ts` and
//! `cli/src/utils/freebuff-streak-line.ts`.

pub const FREEBUFF_STREAK_WEEK: i64 = 7;
pub const FREEBUFF_STREAK_BONUS_MIN_HEIGHT: i64 = 30;
pub const FREEBUFF_STREAK_REWARDS_ENABLED: bool = true;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreebuffStreakLine {
    pub label: String,
    pub dots: String,
    pub filled: i64,
    pub total: i64,
    pub beyond: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreebuffStreakSlot {
    Done,
    Today,
    Empty,
}

pub fn get_freebuff_streak_week_slots(streak: i64, today_used: bool) -> Vec<FreebuffStreakSlot> {
    let filled = streak.clamp(0, FREEBUFF_STREAK_WEEK);
    (0..FREEBUFF_STREAK_WEEK)
        .map(|index| {
            if index < filled {
                FreebuffStreakSlot::Done
            } else if index == filled && !today_used {
                FreebuffStreakSlot::Today
            } else {
                FreebuffStreakSlot::Empty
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
    let mut dots = String::new();
    for _ in 0..filled {
        dots.push_str(filled_char);
    }
    for _ in 0..(FREEBUFF_STREAK_WEEK - filled) {
        dots.push_str(empty_char);
    }
    if beyond {
        dots.push('+');
    }
    Some(FreebuffStreakLine {
        label: format!("{streak} day streak"),
        dots,
        filled,
        total: FREEBUFF_STREAK_WEEK,
        beyond,
    })
}

pub fn get_freebuff_streak_line_terminal(streak: i64) -> Option<FreebuffStreakLine> {
    get_freebuff_streak_line(streak, "●", "○")
}

pub fn get_freebuff_streak_bonus_note(streak: i64) -> Option<String> {
    if !FREEBUFF_STREAK_REWARDS_ENABLED || streak <= 0 {
        return None;
    }
    Some("🎁 Every streak day earns XP toward rewards".to_string())
}

pub fn get_freebuff_streak_bonus_note_for_layout(
    streak: i64,
    terminal_height: i64,
    available_width: i64,
) -> Option<String> {
    if terminal_height < FREEBUFF_STREAK_BONUS_MIN_HEIGHT {
        return None;
    }
    let note = get_freebuff_streak_bonus_note(streak)?;
    if note.chars().count() as i64 > available_width {
        return None;
    }
    Some(note)
}
