//! Active agent-run ownership, stop reasons, queue policy, and chat epoch.
//! Ported from `cli/src/utils/active-run.ts`.

use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveRunStopReason {
    UserInterrupt,
    Logout,
    NewChat,
    HistoryResume,
    SessionTransition,
    ProcessExit,
}

impl ActiveRunStopReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserInterrupt => "user-interrupt",
            Self::Logout => "logout",
            Self::NewChat => "new-chat",
            Self::HistoryResume => "history-resume",
            Self::SessionTransition => "session-transition",
            Self::ProcessExit => "process-exit",
        }
    }

    pub fn queue_policy(self) -> &'static str {
        match self {
            Self::UserInterrupt => "pause-if-pending",
            Self::Logout | Self::NewChat | Self::HistoryResume | Self::SessionTransition => {
                "clear-and-block"
            }
            Self::ProcessExit => "preserve-and-block",
        }
    }
}

pub struct ActiveRunQueueControls<'a> {
    pub pause_queue_if_pending: &'a dyn Fn(),
    pub discard_queue: &'a dyn Fn(),
    pub set_can_process_queue: &'a dyn Fn(bool),
}

pub fn apply_active_run_queue_policy(
    reason: ActiveRunStopReason,
    controls: &ActiveRunQueueControls<'_>,
) {
    match reason.queue_policy() {
        "pause-if-pending" => (controls.pause_queue_if_pending)(),
        "clear-and-block" => (controls.discard_queue)(),
        "preserve-and-block" => (controls.set_can_process_queue)(false),
        _ => {}
    }
}

type StopCallback = Arc<dyn Fn(ActiveRunStopReason) + Send + Sync>;

struct ActiveRun {
    owner_id: String,
    stop: StopCallback,
}

struct State {
    active_run: Option<ActiveRun>,
    chat_epoch: u64,
    runtime_stop_handler: Option<(u64, StopCallback)>,
    next_handler_id: u64,
}

static STATE: Mutex<State> = Mutex::new(State {
    active_run: None,
    chat_epoch: 0,
    runtime_stop_handler: None,
    next_handler_id: 1,
});

pub fn get_chat_epoch() -> u64 {
    STATE.lock().map(|state| state.chat_epoch).unwrap_or(0)
}

/// Install cleanup owned by the persistent chat runtime. Returns a token for
/// [`unregister_active_run_stop_handler`]. A token of 0 means registration failed.
pub fn register_active_run_stop_handler(handler: StopCallback) -> u64 {
    let Ok(mut state) = STATE.lock() else {
        return 0;
    };
    let id = state.next_handler_id;
    state.next_handler_id += 1;
    state.runtime_stop_handler = Some((id, handler));
    id
}

pub fn unregister_active_run_stop_handler(token: u64) {
    if let Ok(mut state) = STATE.lock()
        && state
            .runtime_stop_handler
            .as_ref()
            .is_some_and(|(id, _)| *id == token)
    {
        state.runtime_stop_handler = None;
    }
}

/// Register the sole run that may currently mutate the active chat.
pub fn register_active_run(owner_id: &str, stop: StopCallback) {
    let previous = match STATE.lock() {
        Ok(mut state) => state.active_run.replace(ActiveRun {
            owner_id: owner_id.to_string(),
            stop,
        }),
        Err(_) => None,
    };
    if let Some(previous) = previous
        && previous.owner_id != owner_id
    {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (previous.stop)(ActiveRunStopReason::UserInterrupt);
        }));
    }
}

/// Owner-guarded clear so a stale run settling cannot release a newer run.
pub fn clear_active_run(owner_id: &str) {
    if let Ok(mut state) = STATE.lock()
        && state
            .active_run
            .as_ref()
            .is_some_and(|run| run.owner_id == owner_id)
    {
        state.active_run = None;
    }
}

/// Stop the in-flight run, if any. Returns true when a run was stopped.
pub fn stop_active_run(reason: ActiveRunStopReason) -> bool {
    let (run, handler, should_bump_epoch) = match STATE.lock() {
        Ok(mut state) => {
            let run = state.active_run.take();
            let handler = state.runtime_stop_handler.as_ref().map(|(_, h)| h.clone());
            let bump = reason.queue_policy() == "clear-and-block";
            if bump {
                state.chat_epoch += 1;
            }
            (run, handler, bump)
        }
        Err(_) => (None, None, false),
    };
    let _ = should_bump_epoch;
    let had_run = run.is_some();
    if let Some(run) = run {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (run.stop)(reason);
        }));
    }
    if let Some(handler) = handler {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            handler(reason);
        }));
    }
    had_run
}
