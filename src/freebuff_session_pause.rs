//! Pausing a paid session hour.
//! Ported from `common/src/util/freebuff-session-pause.ts`.

pub const FREEBUFF_SESSION_PAUSE_PATH: &str = "/api/v1/freebuff/session/pause";
pub const FREEBUFF_SESSION_PAUSE_COST_MS: i64 = 15 * 60_000;
pub const FREEBUFF_SESSION_PAUSE_MIN_KEEP_MS: i64 = 60_000;
pub const FREEBUFF_PAUSED_HOUR_HOLD_MS: i64 = 24 * 60 * 60_000;

pub fn freebuff_session_pause_keeps_ms(expires_at_ms: i64, now_ms: i64) -> i64 {
    let kept = expires_at_ms - now_ms - FREEBUFF_SESSION_PAUSE_COST_MS;
    if kept >= FREEBUFF_SESSION_PAUSE_MIN_KEEP_MS {
        kept
    } else {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreebuffSessionPauseRefusal {
    NotFound,
    Busy,
    TooShort,
    Unused,
}

impl FreebuffSessionPauseRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Busy => "busy",
            Self::TooShort => "too_short",
            Self::Unused => "unused",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::NotFound => "This chat has no running session to pause.",
            Self::Busy => "Stop or finish the running turn before pausing.",
            Self::TooShort => "Less than 16 minutes are left, so a pause would keep nothing.",
            Self::Unused => {
                "Nothing has run in this session yet. End it instead to get the hour back."
            }
        }
    }
}

pub fn freebuff_session_pause_refusal_message(refusal: FreebuffSessionPauseRefusal) -> &'static str {
    refusal.message()
}
