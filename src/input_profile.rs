//! Input profile counting for submitted prompts.
//!
//! Port of `cli/src/utils/input-profile.ts`.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

pub const FREEBUFF_CLIENT_DESCRIPTOR_VERSION: &str = "v1";
pub const FREEBUFF_INPUT_PROFILE_METADATA_KEY: &str = "freebuff_input_profile";

const WINDOW_MS: i64 = 1_000;
const MAX_COUNT: i64 = 10_000_000;
const MAX_SEALED: usize = 8;

fn cap(value: i64) -> i64 {
    value.clamp(0, MAX_COUNT)
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputProfile {
    pub typed_chars: i64,
    pub keypress_events: i64,
    pub multi_char_keypress_events: i64,
    pub pasted_chars: i64,
    pub paste_events: i64,
    pub compose_ms: Option<i64>,
    pub max_typed_chars_per_second: i64,
}

#[derive(Debug, Default)]
pub struct InputProfileCounter {
    typed_chars: i64,
    keypress_events: i64,
    multi_char_keypress_events: i64,
    pasted_chars: i64,
    paste_events: i64,
    first_input_at: Option<i64>,
    max_window_chars: i64,
    window: VecDeque<(i64, i64)>,
    window_chars: i64,
}

impl InputProfileCounter {
    pub fn record_typed(&mut self, text: &str, now: i64) {
        let count = text.chars().count() as i64;
        if count <= 0 {
            return;
        }
        self.first_input_at.get_or_insert(now);
        self.typed_chars += count;
        self.keypress_events += 1;
        if count > 1 {
            self.multi_char_keypress_events += 1;
        }
        self.window.push_back((now, count));
        self.window_chars += count;
        while let Some((time, size)) = self.window.front().copied() {
            if now - time < WINDOW_MS {
                break;
            }
            self.window.pop_front();
            self.window_chars -= size;
        }
        if self.window_chars > self.max_window_chars {
            self.max_window_chars = self.window_chars;
        }
    }

    pub fn record_paste(&mut self, length: i64, now: i64) {
        self.first_input_at.get_or_insert(now);
        self.paste_events += 1;
        self.pasted_chars += length.max(0);
    }

    pub fn snapshot(&self, now: i64) -> InputProfile {
        InputProfile {
            typed_chars: cap(self.typed_chars),
            keypress_events: cap(self.keypress_events),
            multi_char_keypress_events: cap(self.multi_char_keypress_events),
            pasted_chars: cap(self.pasted_chars),
            paste_events: cap(self.paste_events),
            compose_ms: self.first_input_at.map(|first| cap(now - first)),
            max_typed_chars_per_second: cap(self.max_window_chars),
        }
    }
}

pub fn encode_input_profile(profile: &InputProfile) -> String {
    let fields: [(&str, Option<i64>); 7] = [
        ("tc", Some(profile.typed_chars)),
        ("ke", Some(profile.keypress_events)),
        ("mc", Some(profile.multi_char_keypress_events)),
        ("pc", Some(profile.pasted_chars)),
        ("pe", Some(profile.paste_events)),
        ("ms", profile.compose_ms),
        ("cps", Some(profile.max_typed_chars_per_second)),
    ];
    let mut parts = vec![FREEBUFF_CLIENT_DESCRIPTOR_VERSION.to_string()];
    for (key, value) in fields {
        if let Some(value) = value {
            parts.push(format!("{key}={value}"));
        }
    }
    parts.join(";")
}

struct ProfileState {
    current: InputProfileCounter,
    sealed: Vec<(String, InputProfile)>,
}

static STATE: LazyLock<Mutex<ProfileState>> = LazyLock::new(|| {
    Mutex::new(ProfileState {
        current: InputProfileCounter::default(),
        sealed: Vec::new(),
    })
});

pub fn record_typed_input(text: &str, now: i64) {
    if let Ok(mut state) = STATE.lock() {
        state.current.record_typed(text, now);
    }
}

pub fn record_pasted_input(text: Option<&str>, now: i64) {
    if let Ok(mut state) = STATE.lock() {
        state
            .current
            .record_paste(text.map(|t| t.chars().count() as i64).unwrap_or(0), now);
    }
}

pub fn seal_input_profile(text: &str, now: i64) {
    if let Ok(mut state) = STATE.lock() {
        let key = text.trim().to_string();
        let profile = state.current.snapshot(now);
        state.current = InputProfileCounter::default();
        if key.is_empty() {
            return;
        }
        state.sealed.retain(|(existing, _)| existing != &key);
        state.sealed.push((key, profile));
        while state.sealed.len() > MAX_SEALED {
            state.sealed.remove(0);
        }
    }
}

pub fn take_input_profile(text: &str) -> Option<String> {
    let mut state = STATE.lock().ok()?;
    let key = text.trim();
    let index = state.sealed.iter().position(|(existing, _)| existing == key)?;
    let (_, profile) = state.sealed.remove(index);
    Some(encode_input_profile(&profile))
}

pub fn reset_input_profile_for_test() {
    if let Ok(mut state) = STATE.lock() {
        state.current = InputProfileCounter::default();
        state.sealed.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_encodes_profile() {
        let mut counter = InputProfileCounter::default();
        counter.record_typed("ab", 1000);
        counter.record_typed("c", 1500);
        counter.record_paste(100, 1600);
        let profile = counter.snapshot(2500);
        assert_eq!(profile.typed_chars, 3);
        assert_eq!(profile.keypress_events, 2);
        assert_eq!(profile.multi_char_keypress_events, 1);
        assert_eq!(profile.pasted_chars, 100);
        assert_eq!(profile.paste_events, 1);
        assert_eq!(profile.compose_ms, Some(1500));
        assert_eq!(profile.max_typed_chars_per_second, 3);
        let encoded = encode_input_profile(&profile);
        assert_eq!(encoded, "v1;tc=3;ke=2;mc=1;pc=100;pe=1;ms=1500;cps=3");
        // A past the window lowers the current window but not the peak.
        counter.record_typed("x", 2001);
        assert_eq!(counter.snapshot(3000).max_typed_chars_per_second, 3);
    }

    #[test]
    fn seals_and_takes_once() {
        reset_input_profile_for_test();
        record_typed_input("hello", 10);
        seal_input_profile("  hello ", 110);
        let encoded = take_input_profile("hello").expect("sealed profile");
        assert!(encoded.starts_with("v1;tc=5;ke=1"));
        assert_eq!(take_input_profile("hello"), None);
    }
}
