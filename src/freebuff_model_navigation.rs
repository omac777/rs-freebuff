//! Freebuff model picker navigation and hints.
//!
//! Port of `cli/src/utils/freebuff-model-navigation.ts`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreebuffModelNavigationDirection {
    Forward,
    Backward,
}

const FORWARD_KEY_NAMES: &[&str] = &["right", "down"];
const BACKWARD_KEY_NAMES: &[&str] = &["left", "up"];
const FORWARD_TAB_SEQUENCES: &[&str] = &["\t", "\x1b[9u"];
const BACKWARD_TAB_SEQUENCES: &[&str] = &["\x1b[Z", "\x1b[9;2u", "\x1b[27;2;9~"];

pub fn next_freebuff_model_id(
    model_ids: &[String],
    focused_id: &str,
    direction: FreebuffModelNavigationDirection,
) -> Option<String> {
    if model_ids.is_empty() {
        return None;
    }
    let Some(current) = model_ids.iter().position(|id| id == focused_id) else {
        return model_ids.first().cloned();
    };
    let len = model_ids.len();
    let index = match direction {
        FreebuffModelNavigationDirection::Forward => (current + 1) % len,
        FreebuffModelNavigationDirection::Backward => (current + len - 1) % len,
    };
    model_ids.get(index).cloned()
}

pub fn freebuff_chat_picker_hint(model_count: usize, focused_has_reasoning: bool) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if model_count > 1 {
        parts.push("↑↓ choose model");
    }
    if focused_has_reasoning {
        parts.push("Tab reasoning");
    }
    parts.push("Enter select");
    parts.push("Esc cancel");
    parts.join(" · ")
}

#[derive(Debug, Clone, Default)]
pub struct FreebuffKeyInput<'a> {
    pub name: Option<&'a str>,
    pub shift: bool,
    pub sequence: Option<&'a str>,
    pub raw: Option<&'a str>,
}

pub fn freebuff_model_navigation_direction_for_key(
    key: &FreebuffKeyInput<'_>,
) -> Option<FreebuffModelNavigationDirection> {
    let name = key.name.unwrap_or("").to_lowercase();
    let sequence = key.sequence.or(key.raw).unwrap_or("");
    if FORWARD_KEY_NAMES.contains(&name.as_str()) {
        return Some(FreebuffModelNavigationDirection::Forward);
    }
    if BACKWARD_KEY_NAMES.contains(&name.as_str()) {
        return Some(FreebuffModelNavigationDirection::Backward);
    }
    if (name == "tab" && key.shift) || BACKWARD_TAB_SEQUENCES.contains(&sequence) {
        return Some(FreebuffModelNavigationDirection::Backward);
    }
    if name == "tab" || FORWARD_TAB_SEQUENCES.contains(&sequence) {
        return Some(FreebuffModelNavigationDirection::Forward);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_both_directions() {
        let ids = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(
            next_freebuff_model_id(&ids, "c", FreebuffModelNavigationDirection::Forward).as_deref(),
            Some("a")
        );
        assert_eq!(
            next_freebuff_model_id(&ids, "a", FreebuffModelNavigationDirection::Backward).as_deref(),
            Some("c")
        );
        assert_eq!(
            next_freebuff_model_id(&ids, "missing", FreebuffModelNavigationDirection::Backward)
                .as_deref(),
            Some("a")
        );
        assert_eq!(
            next_freebuff_model_id(&[], "a", FreebuffModelNavigationDirection::Forward),
            None
        );
    }

    #[test]
    fn hints_and_keys() {
        assert_eq!(
            freebuff_chat_picker_hint(1, false),
            "Enter select · Esc cancel"
        );
        assert_eq!(
            freebuff_chat_picker_hint(2, true),
            "↑↓ choose model · Tab reasoning · Enter select · Esc cancel"
        );
        let shift_tab = FreebuffKeyInput {
            name: Some("tab"),
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            freebuff_model_navigation_direction_for_key(&shift_tab),
            Some(FreebuffModelNavigationDirection::Backward)
        );
        let sequence = FreebuffKeyInput {
            sequence: Some("\x1b[9u"),
            ..Default::default()
        };
        assert_eq!(
            freebuff_model_navigation_direction_for_key(&sequence),
            Some(FreebuffModelNavigationDirection::Forward)
        );
    }
}
