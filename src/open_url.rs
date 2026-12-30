//! Safe browser open on Linux and macOS (Unix), ported from
//! `cli/src/utils/open-url.ts`. Windows and WSL/PowerShell are not supported.

use std::process::{Command, Stdio};

/// True for an absolute http(s) URL with no control characters or whitespace.
pub fn is_openable_web_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 8192 {
        return false;
    }
    if url.chars().any(|c| {
        c.is_whitespace() || c == '\0' || ('\u{7f}'..='\u{9f}').contains(&c)
    }) {
        return false;
    }
    match url::Url::parse(url) {
        Ok(parsed) => matches!(parsed.scheme(), "http" | "https"),
        Err(_) => false,
    }
}

/// Open a web URL with `open` on macOS or `xdg-open` on Linux when a display
/// server is present. Returns false when skipped or the spawn failed.
pub fn safe_open<E: Fn(&str) -> Option<String>>(url: &str, get_env: &E) -> bool {
    if !is_openable_web_url(url) {
        return false;
    }
    let platform = std::env::consts::OS;
    if platform == "macos" {
        return Command::new("open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok();
    }
    if platform != "linux" {
        return false;
    }
    let has_display = get_env("DISPLAY").is_some_and(|v| !v.is_empty())
        || get_env("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if !has_display {
        return false;
    }
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_clean_web_urls_are_openable() {
        assert!(is_openable_web_url("https://freebuff.com/auth/login?code=abc"));
        assert!(is_openable_web_url("http://127.0.0.1:1234/auth/login/launch/token"));
        assert!(!is_openable_web_url("file:///etc/passwd"));
        assert!(!is_openable_web_url("javascript:alert(1)"));
        assert!(!is_openable_web_url("https://freebuff.com/a b"));
        assert!(!is_openable_web_url("https://freebuff.com/\n"));
        assert!(!is_openable_web_url(""));
        assert!(!is_openable_web_url("not a url"));
    }

    #[test]
    fn unsafe_urls_and_missing_display_are_not_opened() {
        let env = |_name: &str| None;
        assert!(!safe_open("file:///tmp/x", &env));
        assert!(!safe_open("https://freebuff.com/login", &env));
    }

    #[test]
    fn display_env_allows_attempt_without_panicking() {
        let display = |name: &str| (name == "DISPLAY").then(|| ":0".to_string());
        let _ = safe_open("https://freebuff.com/login", &display);
        let wayland = |name: &str| (name == "WAYLAND_DISPLAY").then(|| "wayland-0".to_string());
        let _ = safe_open("https://freebuff.com/login", &wayland);
    }
}
