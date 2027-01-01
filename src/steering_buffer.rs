//! Mid-turn steering buffer between the composer and the active run.
//!
//! Port of `cli/src/utils/steering-buffer.ts`.

use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteeringEntry {
    pub message_id: String,
    pub text: String,
}

struct SteeringState {
    active_owner_id: Option<String>,
    buffer: Vec<SteeringEntry>,
}

fn state_slot() -> &'static Mutex<SteeringState> {
    static STATE: OnceLock<Mutex<SteeringState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(SteeringState {
            active_owner_id: None,
            buffer: Vec::new(),
        })
    })
}

pub fn activate_steering(owner_id: &str) {
    if let Ok(mut state) = state_slot().lock() {
        state.active_owner_id = Some(owner_id.to_string());
        state.buffer.clear();
    }
}

pub fn deactivate_steering(owner_id: &str) -> Vec<SteeringEntry> {
    let Ok(mut state) = state_slot().lock() else {
        return Vec::new();
    };
    if state.active_owner_id.as_deref() != Some(owner_id) {
        return Vec::new();
    }
    state.active_owner_id = None;
    std::mem::take(&mut state.buffer)
}

pub fn push_steering_message(entry: SteeringEntry) -> bool {
    let Ok(mut state) = state_slot().lock() else {
        return false;
    };
    if state.active_owner_id.is_none() {
        return false;
    }
    state.buffer.push(entry);
    true
}

pub fn is_steering_active() -> bool {
    state_slot()
        .lock()
        .map(|state| state.active_owner_id.is_some())
        .unwrap_or(false)
}

pub fn drain_steering_messages(owner_id: &str) -> Vec<SteeringEntry> {
    let Ok(mut state) = state_slot().lock() else {
        return Vec::new();
    };
    if state.active_owner_id.as_deref() != Some(owner_id) || state.buffer.is_empty() {
        return Vec::new();
    }
    std::mem::take(&mut state.buffer)
}

pub fn reset_steering_for_tests() {
    if let Ok(mut state) = state_slot().lock() {
        state.active_owner_id = None;
        state.buffer.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drains_and_guards_owner() {
        reset_steering_for_tests();
        assert!(!push_steering_message(SteeringEntry {
            message_id: "m".to_string(),
            text: "x".to_string()
        }));
        activate_steering("run-1");
        assert!(push_steering_message(SteeringEntry {
            message_id: "m".to_string(),
            text: "x".to_string()
        }));
        assert_eq!(drain_steering_messages("run-2").len(), 0);
        assert_eq!(drain_steering_messages("run-1").len(), 1);
        reset_steering_for_tests();
    }
}
