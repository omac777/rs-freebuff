//! Chat keyboard action resolution.
//!
//! Port of `cli/src/utils/keyboard-actions.ts`.

use crate::chat_input::{ChatInputKey, is_plain_enter_key};
use crate::profile_survey::{ProfileSurveyInput, ProfileSurveyKey, ProfileSurveyKeyContext};

#[derive(Debug, Clone)]
pub struct ChatKeyboardState {
    pub input_mode: String,
    pub input_value: String,
    pub cursor_position: usize,
    pub is_streaming: bool,
    pub is_waiting_for_response: bool,
    pub feedback_mode: bool,
    pub focused_agent_id: Option<String>,
    pub slash_menu_active: bool,
    pub mention_menu_active: bool,
    pub slash_selected_index: usize,
    pub agent_selected_index: usize,
    pub slash_matches_length: usize,
    pub total_mention_matches: usize,
    pub disable_slash_suggestions: bool,
    pub queue_paused: bool,
    pub queued_count: usize,
    pub history_nav_up_enabled: bool,
    pub history_nav_down_enabled: bool,
    pub last_edit_due_to_nav: bool,
    pub next_ctrl_c_will_exit: bool,
    pub dock_expandable: bool,
    pub dock_panel_open: bool,
    pub sponsored_dock_active: bool,
    pub profile_survey: Option<ProfileSurveyKeyContext>,
}

impl Default for ChatKeyboardState {
    fn default() -> Self {
        Self {
            input_mode: "default".to_string(),
            input_value: String::new(),
            cursor_position: 0,
            is_streaming: false,
            is_waiting_for_response: false,
            feedback_mode: false,
            focused_agent_id: None,
            slash_menu_active: false,
            mention_menu_active: false,
            slash_selected_index: 0,
            agent_selected_index: 0,
            slash_matches_length: 0,
            total_mention_matches: 0,
            disable_slash_suggestions: false,
            queue_paused: false,
            queued_count: 0,
            history_nav_up_enabled: false,
            history_nav_down_enabled: false,
            last_edit_due_to_nav: false,
            next_ctrl_c_will_exit: false,
            dock_expandable: false,
            dock_panel_open: false,
            sponsored_dock_active: false,
            profile_survey: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatKeyboardAction {
    ExitInputMode,
    ExitFeedbackMode,
    ClearFeedbackInput,
    ClearInput,
    BackspaceExitMode,
    InterruptStream,
    SlashMenuDown,
    SlashMenuUp,
    SlashMenuSelect,
    SlashMenuComplete,
    MentionMenuDown,
    MentionMenuUp,
    MentionMenuTab,
    MentionMenuShiftTab,
    MentionMenuSelect,
    MentionMenuComplete,
    OpenFileMenuWithTab,
    HistoryUp,
    HistoryDown,
    SwallowKey,
    UnfocusAgent,
    ToggleAll,
    ClearQueue,
    OpenQueuePanel,
    ExitAppWarning,
    ExitApp,
    BashHistoryUp,
    BashHistoryDown,
    ScrollUp,
    ScrollDown,
    Paste,
    ToggleDockPanel,
    CloseDockPanel,
    ToggleSponsoredDock,
    ProfileSurvey {
        input: ProfileSurveyInput,
    },
    ShowHelp,
    OpenChatHistory,
    None,
}

pub fn create_default_chat_keyboard_state() -> ChatKeyboardState {
    ChatKeyboardState::default()
}

fn has_modifier(key: &ChatInputKey) -> bool {
    key.ctrl || key.meta || key.option
}

/// Resolve a keyboard action from a key event and current chat state.
pub fn resolve_chat_keyboard_action(
    key: &ChatInputKey,
    state: &ChatKeyboardState,
    now: i64,
) -> ChatKeyboardAction {
    let name = key.name.as_deref();
    let sequence = key.sequence.as_deref();
    let is_escape = name == Some("escape");
    let is_ctrl_c = key.ctrl && name == Some("c");
    let is_ctrl_v = key.ctrl && name == Some("v");
    let is_backspace = name == Some("backspace");
    let modified = has_modifier(key);
    let is_up = name == Some("up") && !modified;
    let is_down = name == Some("down") && !modified;
    let is_tab = name == Some("tab") && !modified;
    let is_shift_tab =
        name == Some("tab") && key.shift && !key.ctrl && !key.meta && !key.option;
    let is_enter = is_plain_enter_key(
        name,
        sequence,
        key.shift,
        key.ctrl,
        key.meta,
        key.option,
    );
    let is_page_up = name == Some("pageup") && !modified;
    let is_page_down = name == Some("pagedown") && !modified;
    let in_history_draft = state.input_value.is_empty() || state.last_edit_due_to_nav;

    if state.feedback_mode {
        if is_escape {
            return ChatKeyboardAction::ExitFeedbackMode;
        }
        if is_ctrl_c {
            return if state.input_value.is_empty() {
                ChatKeyboardAction::ExitFeedbackMode
            } else {
                ChatKeyboardAction::ClearFeedbackInput
            };
        }
        if is_ctrl_v {
            return ChatKeyboardAction::Paste;
        }
        return ChatKeyboardAction::None;
    }

    let is_dock_chord =
        key.ctrl && name == Some("o") && !key.meta && !key.option && !key.shift;
    if state.sponsored_dock_active && is_dock_chord {
        return ChatKeyboardAction::ToggleSponsoredDock;
    }
    if state.dock_expandable {
        if is_escape && state.dock_panel_open {
            return ChatKeyboardAction::CloseDockPanel;
        }
        if is_dock_chord {
            return ChatKeyboardAction::ToggleDockPanel;
        }
    }

    if let Some(survey) = &state.profile_survey
        && state.input_mode == "default"
        && state.input_value.is_empty()
    {
        let survey_key = ProfileSurveyKey {
            name: key.name.clone(),
            sequence: key.sequence.clone(),
            shift: key.shift,
            ctrl: key.ctrl,
            meta: key.meta,
            option: key.option,
        };
        if let Some(input) =
            crate::profile_survey::profile_survey_input_for_key(&survey_key, Some(survey), now)
        {
            return ChatKeyboardAction::ProfileSurvey { input };
        }
    }

    if is_escape && state.input_mode != "default" {
        return ChatKeyboardAction::ExitInputMode;
    }

    if (state.input_mode == "default" || state.input_mode == "help")
        && state.input_value.is_empty()
        && !modified
    {
        if sequence == Some("?") || name == Some("?") {
            return ChatKeyboardAction::ShowHelp;
        }
        if name == Some("left") && !key.shift {
            return ChatKeyboardAction::OpenChatHistory;
        }
    }

    if key.ctrl && name == Some("q") && !key.meta && !key.option {
        return if state.queued_count > 0 {
            ChatKeyboardAction::OpenQueuePanel
        } else {
            ChatKeyboardAction::None
        };
    }

    if is_ctrl_c && !state.input_value.trim().is_empty() {
        return ChatKeyboardAction::ClearInput;
    }

    if (is_escape || is_ctrl_c) && (state.is_streaming || state.is_waiting_for_response) {
        return ChatKeyboardAction::InterruptStream;
    }

    if is_backspace
        && state.cursor_position == 0
        && state.input_mode != "default"
        && state.input_value.is_empty()
    {
        return ChatKeyboardAction::BackspaceExitMode;
    }

    if state.slash_menu_active
        && state.slash_matches_length > 0
        && !state.disable_slash_suggestions
    {
        if is_down && !state.history_nav_down_enabled {
            return if state.slash_selected_index < state.slash_matches_length - 1 {
                ChatKeyboardAction::SlashMenuDown
            } else {
                ChatKeyboardAction::None
            };
        }
        if is_up && !state.history_nav_up_enabled {
            return if state.slash_selected_index > 0 {
                ChatKeyboardAction::SlashMenuUp
            } else {
                ChatKeyboardAction::None
            };
        }
        if is_tab || is_shift_tab {
            return ChatKeyboardAction::SlashMenuComplete;
        }
        if is_enter {
            return ChatKeyboardAction::SlashMenuSelect;
        }
    }

    if state.mention_menu_active && state.total_mention_matches > 0 {
        if is_down && !state.history_nav_down_enabled {
            return if state.agent_selected_index < state.total_mention_matches - 1 {
                ChatKeyboardAction::MentionMenuDown
            } else {
                ChatKeyboardAction::None
            };
        }
        if is_up && !state.history_nav_up_enabled {
            return if state.agent_selected_index > 0 {
                ChatKeyboardAction::MentionMenuUp
            } else {
                ChatKeyboardAction::None
            };
        }
        if is_shift_tab {
            return ChatKeyboardAction::MentionMenuShiftTab;
        }
        if is_tab {
            return if state.total_mention_matches > 1 {
                ChatKeyboardAction::MentionMenuTab
            } else {
                ChatKeyboardAction::MentionMenuComplete
            };
        }
        if is_enter {
            return ChatKeyboardAction::MentionMenuSelect;
        }
    }

    if !state.input_value.is_empty()
        && matches!(name, Some("left" | "right" | "up" | "down"))
        && !modified
        && !(state.last_edit_due_to_nav && (is_up || is_down))
    {
        return ChatKeyboardAction::None;
    }

    if is_tab
        && !key.shift
        && !state.mention_menu_active
        && !state.slash_menu_active
        && !state.disable_slash_suggestions
    {
        return ChatKeyboardAction::OpenFileMenuWithTab;
    }

    if is_ctrl_c && state.queue_paused && state.queued_count > 0 {
        return ChatKeyboardAction::ClearQueue;
    }

    if state.input_mode == "bash" {
        if is_up && in_history_draft && state.history_nav_up_enabled {
            return ChatKeyboardAction::BashHistoryUp;
        }
        if is_down && in_history_draft && state.history_nav_down_enabled {
            return ChatKeyboardAction::BashHistoryDown;
        }
    }

    if is_up && in_history_draft && state.history_nav_up_enabled {
        return ChatKeyboardAction::HistoryUp;
    }
    if is_down && in_history_draft && state.history_nav_down_enabled {
        return ChatKeyboardAction::HistoryDown;
    }

    let is_ctrl_t = key.ctrl && name == Some("t") && !key.meta && !key.option;
    if is_ctrl_t {
        return ChatKeyboardAction::ToggleAll;
    }

    if (is_shift_tab || is_tab)
        && !state.slash_menu_active
        && !state.mention_menu_active
    {
        return ChatKeyboardAction::SwallowKey;
    }

    if is_escape && state.focused_agent_id.is_some() {
        return ChatKeyboardAction::UnfocusAgent;
    }

    if is_page_up {
        return ChatKeyboardAction::ScrollUp;
    }
    if is_page_down {
        return ChatKeyboardAction::ScrollDown;
    }

    if is_ctrl_v {
        return ChatKeyboardAction::Paste;
    }

    if is_ctrl_c {
        return if state.next_ctrl_c_will_exit {
            ChatKeyboardAction::ExitApp
        } else {
            ChatKeyboardAction::ExitAppWarning
        };
    }

    ChatKeyboardAction::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_default_keys() {
        let state = ChatKeyboardState::default();
        let key = ChatInputKey {
            name: Some("escape".to_string()),
            ..Default::default()
        };
        assert_eq!(
            resolve_chat_keyboard_action(&key, &state, 0),
            ChatKeyboardAction::None
        );
        let ctrl_c = ChatInputKey {
            name: Some("c".to_string()),
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_chat_keyboard_action(&ctrl_c, &state, 0),
            ChatKeyboardAction::ExitAppWarning
        );
        let mut exiting = state;
        exiting.next_ctrl_c_will_exit = true;
        assert_eq!(
            resolve_chat_keyboard_action(&ctrl_c, &exiting, 0),
            ChatKeyboardAction::ExitApp
        );
    }
}
