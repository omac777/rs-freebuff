//! Whether the desktop may refresh a sponsored proposal.
//! Ported from `common/src/ads/sponsored-proposal-refresh.ts`.

/// Refresh may poll only while the window and its thread are in front.
pub fn sponsored_proposal_refresh_may_poll(window_visible: bool, thread_is_active: bool) -> bool {
    window_visible && thread_is_active
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_needs_visible_window_and_active_thread() {
        assert!(sponsored_proposal_refresh_may_poll(true, true));
        assert!(!sponsored_proposal_refresh_may_poll(false, true));
        assert!(!sponsored_proposal_refresh_may_poll(true, false));
    }
}
