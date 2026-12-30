//! Clipboard copy on Linux and macOS (Unix), ported from
//! `cli/src/utils/clipboard.ts`: platform tools with a 5 s timeout, and OSC 52
//! over the terminal for remote sessions or when no local tool works.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const OSC52_MAX_PAYLOAD: usize = 32_000;
const CLIPBOARD_TOOL_TIMEOUT: Duration = Duration::from_secs(5);

pub const LINUX_OSC52_ONLY_MESSAGE: &str =
    "Copy sent to terminal, not confirmed — if paste is empty, install wl-clipboard or xclip";
pub const OSC52_UNVERIFIED_MESSAGE: &str =
    "Copy sent to terminal, not confirmed — if paste is empty, allow OSC 52 clipboard writes in your terminal";
pub const OSC52_BLOCKED_MESSAGE: &str =
    "Copy is blocked by this terminal — hold Shift and drag to select, then copy normally";
pub const REMOTE_CLIPBOARD_ERROR_MESSAGE: &str =
    "Clipboard unavailable over SSH — allow OSC 52 clipboard writes in your terminal, or hold Shift and drag to select";
pub const LINUX_CLIPBOARD_ERROR_MESSAGE: &str =
    "Clipboard unavailable — install wl-clipboard (Wayland) or xclip (X11)";
pub const CLIPBOARD_ERROR_MESSAGE: &str = "Failed to copy to clipboard";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyResult {
    /// A native platform tool accepted the text.
    Copied,
    /// Only OSC 52 was written; the terminal cannot confirm it.
    Unverified,
    /// No method worked.
    Failed,
}

/// Standard base64 with padding, used by OSC 52.
pub fn base64_standard(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((triple >> 18) & 0x3f) as usize] as char);
        out.push(ALPHABET[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn is_remote_session<E: Fn(&str) -> Option<String>>(get_env: &E) -> bool {
    ["SSH_CLIENT", "SSH_TTY", "SSH_CONNECTION"]
        .iter()
        .any(|name| get_env(name).is_some_and(|value| !value.is_empty()))
}

/// GitHub Codespaces and VS Code remote terminals drop OSC 52 sequences.
pub fn is_osc52_blocked<E: Fn(&str) -> Option<String>>(get_env: &E) -> bool {
    get_env("TERM_PROGRAM").is_some_and(|value| value == "vscode")
        && (get_env("CODESPACES").is_some_and(|value| value == "true") || is_remote_session(get_env))
}

pub fn is_within_osc52_payload_limit(text: &str) -> bool {
    let base64_len = 4 * text.len().div_ceil(3);
    base64_len <= OSC52_MAX_PAYLOAD
}

/// Build the OSC 52 sequence, with tmux/screen passthrough when needed.
/// None for `TERM=dumb` or text over the payload limit.
pub fn build_osc52_sequence<E: Fn(&str) -> Option<String>>(
    text: &str,
    get_env: &E,
) -> Option<String> {
    if get_env("TERM").is_some_and(|value| value == "dumb") {
        return None;
    }
    if !is_within_osc52_payload_limit(text) {
        return None;
    }
    let encoded = base64_standard(text.as_bytes());
    let osc = format!("\x1b]52;c;{encoded}\x07");
    if get_env("TMUX").is_some_and(|value| !value.is_empty()) {
        return Some(format!(
            "\x1bPtmux;{}\x1b\\",
            osc.replace('\x1b', "\x1b\x1b")
        ));
    }
    if get_env("STY").is_some_and(|value| !value.is_empty()) {
        return Some(format!("\x1bP{osc}\x1b\\"));
    }
    Some(osc)
}

fn try_copy_via_tty_osc52<E: Fn(&str) -> Option<String>>(text: &str, get_env: &E) -> bool {
    let Some(sequence) = build_osc52_sequence(text, get_env) else {
        return false;
    };
    match std::fs::OpenOptions::new().write(true).open("/dev/tty") {
        Ok(mut tty) => tty.write_all(sequence.as_bytes()).is_ok(),
        Err(_) => false,
    }
}

/// Unix clipboard commands in the reference's order. On Linux,
/// `WAYLAND_DISPLAY` chooses the order, never whether `wl-copy` is tried.
pub fn platform_clipboard_commands<E: Fn(&str) -> Option<String>>(
    get_env: &E,
) -> Vec<(&'static str, Vec<&'static str>)> {
    if std::env::consts::OS == "macos" {
        return vec![("pbcopy", vec![])];
    }
    let wl_copy = || ("wl-copy", vec!["--type", "text/plain"]);
    let xclip = || ("xclip", vec!["-selection", "clipboard"]);
    let xsel = || ("xsel", vec!["--clipboard", "--input"]);
    if get_env("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty()) {
        vec![wl_copy(), xclip(), xsel()]
    } else {
        vec![xclip(), xsel(), wl_copy()]
    }
}

fn write_to_tool(command: &str, args: &[&str], text: &str) -> bool {
    let mut child = match Command::new(command)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(text.as_bytes()).is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }

    let (tx, rx) = mpsc::channel();
    let pid = child.id();
    thread::spawn(move || {
        let status = child.wait();
        let _ = tx.send(status.map(|status| status.success()).unwrap_or(false));
    });
    match rx.recv_timeout(CLIPBOARD_TOOL_TIMEOUT) {
        Ok(success) => success,
        Err(_) => {
            // A backend waiting on a broken display server must not freeze
            // the app; kill it so it does not hold the clipboard pipe.
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            false
        }
    }
}

fn try_copy_via_platform_tool<E: Fn(&str) -> Option<String>>(text: &str, get_env: &E) -> bool {
    for (command, args) in platform_clipboard_commands(get_env) {
        if write_to_tool(command, &args, text) {
            return true;
        }
    }
    false
}

/// The clipboard error message to show when no method worked.
pub fn failure_message<E: Fn(&str) -> Option<String>>(get_env: &E) -> &'static str {
    if is_remote_session(get_env) {
        REMOTE_CLIPBOARD_ERROR_MESSAGE
    } else if std::env::consts::OS == "linux" {
        LINUX_CLIPBOARD_ERROR_MESSAGE
    } else {
        CLIPBOARD_ERROR_MESSAGE
    }
}

/// The guidance message for an unverified OSC 52 copy.
pub fn unverified_message<E: Fn(&str) -> Option<String>>(get_env: &E) -> &'static str {
    if !is_remote_session(get_env) {
        LINUX_OSC52_ONLY_MESSAGE
    } else {
        OSC52_UNVERIFIED_MESSAGE
    }
}

/// Copy text using the reference's order: OSC 52 first in remote sessions,
/// otherwise native tools first, then OSC 52 as a fallback.
pub fn copy_text_to_clipboard<E: Fn(&str) -> Option<String>>(
    text: &str,
    get_env: &E,
) -> CopyResult {
    if text.trim().is_empty() {
        return CopyResult::Copied;
    }
    let blocked = is_osc52_blocked(get_env);
    let remote = is_remote_session(get_env);
    let try_osc52 = |candidate: &str| -> bool {
        !blocked && is_within_osc52_payload_limit(candidate) && try_copy_via_tty_osc52(candidate, get_env)
    };

    if remote && try_osc52(text) {
        return CopyResult::Unverified;
    }
    if try_copy_via_platform_tool(text, get_env) {
        return CopyResult::Copied;
    }
    if !remote && !blocked && try_osc52(text) {
        return CopyResult::Unverified;
    }
    CopyResult::Failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_base64_matches_known_values() {
        assert_eq!(base64_standard(b"hello"), "aGVsbG8=");
        assert_eq!(base64_standard(b"f"), "Zg==");
        assert_eq!(base64_standard(b"fo"), "Zm8=");
        assert_eq!(base64_standard(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn osc52_sequence_has_expected_wrapping() {
        let none = |_name: &str| None;
        assert_eq!(
            build_osc52_sequence("hi", &none).as_deref(),
            Some("\x1b]52;c;aGk=\x07")
        );
        let dumb = |name: &str| (name == "TERM").then(|| "dumb".to_string());
        assert!(build_osc52_sequence("hi", &dumb).is_none());
        let tmux = |name: &str| (name == "TMUX").then(|| "1".to_string());
        let wrapped = build_osc52_sequence("hi", &tmux).expect("tmux sequence");
        assert!(wrapped.starts_with("\x1bPtmux;\x1b\x1b]52;c;"));
        assert!(wrapped.ends_with("\x1b\\"));
        let screen = |name: &str| (name == "STY").then(|| "1".to_string());
        assert_eq!(
            build_osc52_sequence("hi", &screen).as_deref(),
            Some("\x1bP\x1b]52;c;aGk=\x07\x1b\\")
        );
    }

    #[test]
    fn payload_limit_and_session_flags() {
        assert!(is_within_osc52_payload_limit("hello"));
        assert!(!is_within_osc52_payload_limit(&"x".repeat(24_001)));
        let none = |_name: &str| None;
        assert!(!is_remote_session(&none));
        let ssh = |name: &str| (name == "SSH_TTY").then(|| "/dev/pts/1".to_string());
        assert!(is_remote_session(&ssh));
        let vscode_remote = |name: &str| match name {
            "TERM_PROGRAM" => Some("vscode".to_string()),
            "SSH_CONNECTION" => Some("1 2 3 4".to_string()),
            _ => None,
        };
        assert!(is_osc52_blocked(&vscode_remote));
        let vscode_local = |name: &str| (name == "TERM_PROGRAM").then(|| "vscode".to_string());
        assert!(!is_osc52_blocked(&vscode_local));
    }

    #[test]
    fn linux_tool_order_follows_wayland_display() {
        let none = |_name: &str| None;
        let commands = platform_clipboard_commands(&none);
        let names: Vec<&str> = commands.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, vec!["xclip", "xsel", "wl-copy"]);
        let wayland = |name: &str| (name == "WAYLAND_DISPLAY").then(|| "wayland-0".to_string());
        let commands = platform_clipboard_commands(&wayland);
        let names: Vec<&str> = commands.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, vec!["wl-copy", "xclip", "xsel"]);
    }
}
