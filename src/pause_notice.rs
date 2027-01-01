//! Pause-notice email decision.
//! Ported from `common/src/util/pause-notice.ts`.

pub const PAUSE_NOTICE_COOLDOWN_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PauseNoticeDecision {
    pub notify: bool,
    pub last_notice_at: Option<i64>,
}

pub fn decide_pause_notice(
    already_paused: bool,
    last_notice_at: Option<i64>,
    now: i64,
) -> PauseNoticeDecision {
    if already_paused {
        return PauseNoticeDecision {
            notify: false,
            last_notice_at,
        };
    }
    if let Some(last) = last_notice_at
        && now - last < PAUSE_NOTICE_COOLDOWN_MS
    {
        return PauseNoticeDecision {
            notify: false,
            last_notice_at,
        };
    }
    PauseNoticeDecision {
        notify: true,
        last_notice_at: Some(now),
    }
}
