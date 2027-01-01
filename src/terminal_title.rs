//! Terminal window title helpers using OSC escape sequences.
//!
//! Port of `cli/src/utils/terminal-title.ts`.

use std::collections::BTreeMap;

use crate::terminal_io::write_terminal_control_sync;

const MAX_TITLE_LENGTH: usize = 60;
const TITLE_PREFIX: &str = "Freebuff: ";
const OSC_TERMINATOR: &str = "\u{7}";

fn is_in_tmux(env: &BTreeMap<String, String>) -> bool {
    env.get("TMUX").is_some_and(|value| !value.is_empty())
}

fn is_in_screen(env: &BTreeMap<String, String>) -> bool {
    if env.get("STY").is_some_and(|value| !value.is_empty()) {
        return true;
    }
    let term = env.get("TERM").map(String::as_str).unwrap_or("");
    term.starts_with("screen") && !is_in_tmux(env)
}

/// Build the OSC title sequence with tmux or screen passthrough.
pub fn build_title_sequence(title: &str, env: &BTreeMap<String, String>) -> String {
    let osc = format!("\u{1b}]0;{title}{OSC_TERMINATOR}");
    if is_in_tmux(env) {
        let escaped = osc.replace('\u{1b}', "\u{1b}\u{1b}");
        return format!("\u{1b}Ptmux;{escaped}\u{1b}\\");
    }
    if is_in_screen(env) {
        return format!("\u{1b}P{osc}\u{1b}\\");
    }
    osc
}

fn env_map() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

/// Set the terminal window title.
pub fn set_terminal_title(title: &str) {
    let sanitized = title
        .chars()
        .map(|ch| {
            let code = ch as u32;
            if code <= 0x1f || code == 0x7f {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>()
        .trim()
        .to_string();
    if sanitized.is_empty() {
        return;
    }
    let max_input_length = MAX_TITLE_LENGTH - TITLE_PREFIX.len();
    let count = sanitized.chars().count();
    let truncated = if count > max_input_length {
        sanitized
            .chars()
            .take(max_input_length - 1)
            .collect::<String>()
            + "…"
    } else {
        sanitized
    };
    let full_title = format!("{TITLE_PREFIX}{truncated}");
    let env = env_map();
    let sequence = build_title_sequence(&full_title, &env);
    let _ = write_terminal_control_sync(&sequence, "/dev/tty");
}

/// Reset the terminal title to the default.
pub fn reset_terminal_title() {
    let env = env_map();
    let sequence = build_title_sequence("", &env);
    let _ = write_terminal_control_sync(&sequence, "/dev/tty");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_osc_and_passthrough_titles() {
        let env = BTreeMap::new();
        assert_eq!(
            build_title_sequence("Freebuff: x", &env),
            "\u{1b}]0;Freebuff: x\u{7}"
        );
        let tmux = BTreeMap::from([("TMUX".to_string(), "1".to_string())]);
        assert!(build_title_sequence("x", &tmux).starts_with("\u{1b}Ptmux;"));
    }
}
