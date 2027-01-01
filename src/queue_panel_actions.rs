//! Queue panel keyboard actions.
//!
//! Port of `cli/src/utils/queue-panel-actions.ts`.

use crate::chat_input::{ChatInputKey, is_plain_enter_key};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueuePanelAction {
    Close,
    CancelEdit,
    Select { delta: i64 },
    Move { delta: i64 },
    MoveToTop,
    Edit,
    Delete,
    None,
}

#[derive(Debug, Clone, Default)]
pub struct QueuePanelKeyboardState {
    pub editing: bool,
}

/// Resolve a keypress inside the queue editor.
pub fn resolve_queue_panel_action(
    key: &ChatInputKey,
    state: &QueuePanelKeyboardState,
) -> QueuePanelAction {
    let name = key.name.as_deref();
    let sequence = key.sequence.as_deref();
    let is_escape = name == Some("escape");
    let is_ctrl_c = key.ctrl && name == Some("c");

    if state.editing {
        if is_escape || is_ctrl_c {
            return QueuePanelAction::CancelEdit;
        }
        return QueuePanelAction::None;
    }

    if is_escape || is_ctrl_c || name == Some("q") {
        return QueuePanelAction::Close;
    }

    let reorder = key.shift || key.ctrl;
    if (name == Some("up") && reorder) || sequence == Some("K") {
        return QueuePanelAction::Move { delta: -1 };
    }
    if (name == Some("down") && reorder) || sequence == Some("J") {
        return QueuePanelAction::Move { delta: 1 };
    }

    if name == Some("up") || name == Some("k") {
        return QueuePanelAction::Select { delta: -1 };
    }
    if name == Some("down") || name == Some("j") {
        return QueuePanelAction::Select { delta: 1 };
    }

    if name == Some("t") {
        return QueuePanelAction::MoveToTop;
    }

    let is_enter = is_plain_enter_key(
        name,
        sequence,
        key.shift,
        key.ctrl,
        key.meta,
        key.option,
    );
    if name == Some("e") || is_enter {
        return QueuePanelAction::Edit;
    }

    if name == Some("d")
        || name == Some("delete")
        || (name == Some("backspace") && !key.ctrl && !key.meta && !key.option)
    {
        return QueuePanelAction::Delete;
    }

    QueuePanelAction::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_reorder_and_delete() {
        let state = QueuePanelKeyboardState::default();
        let key = ChatInputKey {
            name: Some("up".to_string()),
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_queue_panel_action(&key, &state),
            QueuePanelAction::Move { delta: -1 }
        );
        let editing = QueuePanelKeyboardState { editing: true };
        let escape = ChatInputKey {
            name: Some("escape".to_string()),
            ..Default::default()
        };
        assert_eq!(
            resolve_queue_panel_action(&escape, &editing),
            QueuePanelAction::CancelEdit
        );
    }
}
