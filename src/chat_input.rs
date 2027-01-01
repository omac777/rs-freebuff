//! Chat input key interception, enter detection, layout helpers, and
//! activity tracking.
//!
//! Port of `cli/src/utils/terminal-enter-detection.ts`,
//! `chat-input-key-intercept.ts`, `layout-helpers.ts`, and
//! `activity-tracker.ts`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

pub const MIN_COLUMN_WIDTH: i64 = 10;
pub const MAX_AGENT_DEPTH: i64 = 10;
pub const AGENT_CONTENT_HORIZONTAL_PADDING: i64 = 12;
pub const DEFAULT_IDLE_THRESHOLD_MS: i64 = 30_000;

static HAS_SEEN_RETURN_KEY: AtomicBool = AtomicBool::new(cfg!(target_os = "macos"));

pub fn is_plain_enter_key(
    name: Option<&str>,
    sequence: Option<&str>,
    shift: bool,
    ctrl: bool,
    meta: bool,
    option: bool,
) -> bool {
    let keypad = crate::terminal_ui_utils::is_keypad_enter(name, sequence);
    if matches!(name, Some("return" | "enter")) && !keypad {
        HAS_SEEN_RETURN_KEY.store(true, Ordering::SeqCst);
    }
    let is_enter = matches!(name, Some("return" | "enter"))
        || keypad
        || (name == Some("linefeed") && !HAS_SEEN_RETURN_KEY.load(Ordering::SeqCst));
    is_enter && !shift && !ctrl && !meta && !option
}

pub fn mark_return_key_seen() {
    HAS_SEEN_RETURN_KEY.store(true, Ordering::SeqCst);
}

pub fn is_linefeed_acting_as_enter() -> bool {
    !HAS_SEEN_RETURN_KEY.load(Ordering::SeqCst)
}

pub fn reset_return_key_seen_for_tests(has_seen: bool) {
    HAS_SEEN_RETURN_KEY.store(has_seen, Ordering::SeqCst);
}

#[derive(Debug, Clone, Default)]
pub struct ChatInputKey {
    pub name: Option<String>,
    pub sequence: Option<String>,
    pub shift: bool,
    pub ctrl: bool,
    pub meta: bool,
    pub option: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ChatInputInterceptState {
    pub input_mode: Option<String>,
    pub has_slash_suggestions: bool,
    pub has_mention_suggestions: bool,
    pub last_edit_due_to_nav: bool,
    pub cursor_position: usize,
    pub input_length: usize,
    pub profile_survey: Option<crate::profile_survey::ProfileSurveyKeyContext>,
}

pub fn should_intercept_chat_input_key(
    key: &ChatInputKey,
    state: &ChatInputInterceptState,
    now: i64,
) -> bool {
    let name = key.name.as_deref();
    let sequence = key.sequence.as_deref();
    if let Some(survey) = &state.profile_survey
        && state.input_length == 0
        && state
            .input_mode
            .as_deref()
            .is_none_or(|mode| mode == "default")
    {
        let survey_key = crate::profile_survey::ProfileSurveyKey {
            name: key.name.clone(),
            sequence: key.sequence.clone(),
            shift: key.shift,
            ctrl: key.ctrl,
            meta: key.meta,
            option: key.option,
        };
        if crate::profile_survey::profile_survey_input_for_key(
            &survey_key,
            Some(survey),
            now,
        )
        .is_some()
        {
            return true;
        }
    }
    if state.input_length == 0
        && state.input_mode.as_deref().is_none_or(|mode| {
            mode == "default" || mode == "help"
        })
        && !key.ctrl
        && !key.meta
        && !key.option
        && (sequence == Some("?")
            || name == Some("?")
            || (name == Some("left") && !key.shift))
    {
        return true;
    }
    let is_plain_enter =
        is_plain_enter_key(name, sequence, key.shift, key.ctrl, key.meta, key.option);
    let is_tab = name == Some("tab") && !key.ctrl && !key.meta && !key.option;
    let is_up = name == Some("up") && !key.ctrl && !key.meta && !key.option;
    let is_down = name == Some("down") && !key.ctrl && !key.meta && !key.option;
    let is_up_down = is_up || is_down;
    let has_suggestions = state.has_slash_suggestions || state.has_mention_suggestions;
    if has_suggestions {
        if is_up_down && state.last_edit_due_to_nav {
            return true;
        }
        if is_plain_enter || is_tab || is_up_down {
            return true;
        }
    }
    let history_up_enabled = state.last_edit_due_to_nav || state.cursor_position == 0;
    let history_down_enabled =
        state.last_edit_due_to_nav || state.cursor_position == state.input_length;
    let in_history_draft = state.input_length == 0 || state.last_edit_due_to_nav;
    if is_up && in_history_draft && history_up_enabled {
        return true;
    }
    if is_down && in_history_draft && history_down_enabled {
        return true;
    }
    false
}

/// Ideal number of grid columns, balancing rows.
pub fn compute_smart_columns(item_count: i64, max_columns: i64) -> i64 {
    if item_count == 0 {
        return 1;
    }
    if item_count <= max_columns {
        return item_count;
    }
    if item_count % max_columns == 0 {
        return max_columns;
    }
    if item_count == 4 && max_columns == 3 {
        return 2;
    }
    let mut columns = max_columns;
    while columns >= 2 {
        if item_count % columns == 0 {
            return columns;
        }
        columns -= 1;
    }
    max_columns
}

struct ActivityState {
    last_activity_time: i64,
    listeners: Vec<usize>,
}

static ACTIVITY: Mutex<Option<ActivityState>> = Mutex::new(None);

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn with_activity<T>(f: impl FnOnce(&mut ActivityState) -> T) -> T {
    let mut guard = ACTIVITY.lock().unwrap_or_else(|error| error.into_inner());
    let state = guard.get_or_insert_with(|| ActivityState {
        last_activity_time: now_ms(),
        listeners: Vec::new(),
    });
    f(state)
}

pub fn report_activity(now: i64) {
    with_activity(|state| state.last_activity_time = now);
}

pub fn get_last_activity_time() -> i64 {
    with_activity(|state| state.last_activity_time)
}

pub fn is_user_active(now: i64, idle_threshold_ms: i64) -> bool {
    now - get_last_activity_time() < idle_threshold_ms
}

pub fn get_idle_time(now: i64) -> i64 {
    now - get_last_activity_time()
}

pub fn subscribe_to_activity(listener_id: usize) {
    with_activity(|state| {
        if !state.listeners.contains(&listener_id) {
            state.listeners.push(listener_id);
        }
    });
}

pub fn unsubscribe_from_activity(listener_id: usize) {
    with_activity(|state| state.listeners.retain(|id| *id != listener_id));
}

pub fn reset_activity_tracker(now: i64) {
    with_activity(|state| {
        state.last_activity_time = now;
        state.listeners.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_detection_and_interception() {
        reset_return_key_seen_for_tests(false);
        let key = ChatInputKey {
            name: Some("linefeed".into()),
            ..Default::default()
        };
        assert!(is_plain_enter_key(
            key.name.as_deref(),
            None,
            false,
            false,
            false,
            false
        ));
        mark_return_key_seen();
        assert!(!is_plain_enter_key(
            key.name.as_deref(),
            None,
            false,
            false,
            false,
            false
        ));
        let state = ChatInputInterceptState {
            has_slash_suggestions: true,
            input_length: 3,
            ..Default::default()
        };
        let enter = ChatInputKey {
            name: Some("return".into()),
            ..Default::default()
        };
        assert!(should_intercept_chat_input_key(&enter, &state, 0));
    }

    #[test]
    fn columns_and_activity() {
        assert_eq!(compute_smart_columns(0, 3), 1);
        assert_eq!(compute_smart_columns(4, 3), 2);
        assert_eq!(compute_smart_columns(6, 3), 3);
        reset_activity_tracker(1000);
        assert_eq!(get_idle_time(5000), 4000);
        assert!(is_user_active(5000, DEFAULT_IDLE_THRESHOLD_MS));
        report_activity(9000);
        assert_eq!(get_last_activity_time(), 9000);
    }
}
