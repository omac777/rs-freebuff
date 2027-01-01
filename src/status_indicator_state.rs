//! Status indicator state selection.
//!
//! Port of `cli/src/utils/status-indicator-state.ts`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusIndicatorState {
    Idle,
    Clipboard(String),
    CtrlC,
    Connecting,
    Retrying,
    CapacityWait,
    Waiting,
    Streaming,
    Reconnected,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamStatus {
    Idle,
    Waiting,
    Streaming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStatus {
    Ok,
    Retrying,
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct StatusIndicatorStateArgs {
    pub status_message: Option<String>,
    pub stream_status: StreamStatus,
    pub next_ctrl_c_will_exit: bool,
    pub is_connected: bool,
    pub auth_status: AuthStatus,
    pub is_retrying: bool,
    pub is_capacity_wait: bool,
    pub show_reconnection_message: bool,
    pub is_ask_user_active: bool,
}

impl Default for StatusIndicatorStateArgs {
    fn default() -> Self {
        Self {
            status_message: None,
            stream_status: StreamStatus::Idle,
            next_ctrl_c_will_exit: false,
            is_connected: true,
            auth_status: AuthStatus::Ok,
            is_retrying: false,
            is_capacity_wait: false,
            show_reconnection_message: false,
            is_ask_user_active: false,
        }
    }
}

pub fn get_status_indicator_state(args: &StatusIndicatorStateArgs) -> StatusIndicatorState {
    if args.next_ctrl_c_will_exit {
        return StatusIndicatorState::CtrlC;
    }
    if let Some(message) = args
        .status_message
        .as_deref()
        .filter(|message| !message.is_empty())
    {
        return StatusIndicatorState::Clipboard(message.to_string());
    }
    if args.show_reconnection_message {
        return StatusIndicatorState::Reconnected;
    }
    if args.auth_status == AuthStatus::Retrying {
        return StatusIndicatorState::Retrying;
    }
    if args.is_retrying {
        return if args.is_capacity_wait {
            StatusIndicatorState::CapacityWait
        } else {
            StatusIndicatorState::Retrying
        };
    }
    if !args.is_connected || args.auth_status == AuthStatus::Unreachable {
        return StatusIndicatorState::Connecting;
    }
    if args.is_ask_user_active {
        return StatusIndicatorState::Paused;
    }
    match args.stream_status {
        StreamStatus::Waiting => StatusIndicatorState::Waiting,
        StreamStatus::Streaming => StatusIndicatorState::Streaming,
        StreamStatus::Idle => StatusIndicatorState::Idle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_indicator_by_priority() {
        let args = StatusIndicatorStateArgs {
            next_ctrl_c_will_exit: true,
            status_message: Some("copied".into()),
            ..Default::default()
        };
        assert_eq!(get_status_indicator_state(&args), StatusIndicatorState::CtrlC);
        let args = StatusIndicatorStateArgs {
            status_message: Some("copied".into()),
            ..Default::default()
        };
        assert_eq!(
            get_status_indicator_state(&args),
            StatusIndicatorState::Clipboard("copied".into())
        );
        let args = StatusIndicatorStateArgs {
            is_connected: false,
            ..Default::default()
        };
        assert_eq!(get_status_indicator_state(&args), StatusIndicatorState::Connecting);
        let args = StatusIndicatorStateArgs {
            stream_status: StreamStatus::Streaming,
            ..Default::default()
        };
        assert_eq!(
            get_status_indicator_state(&args),
            StatusIndicatorState::Streaming
        );
    }
}
