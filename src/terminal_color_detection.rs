//! Terminal color detection with OSC 10/11 escape sequences.
//!
//! Port of `cli/src/utils/terminal-color-detection.ts`.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::theme_config::ThemeName;

pub const OSC_QUERY_TIMEOUT_MS: u64 = 500;
pub const GLOBAL_OSC_TIMEOUT_MS: u64 = 2000;

/// Check if the terminal supports OSC color queries.
pub fn terminal_supports_osc(env: &BTreeMap<String, String>) -> bool {
    let term = env.get("TERM").map(String::as_str).unwrap_or("");
    let term_program = env.get("TERM_PROGRAM").map(String::as_str).unwrap_or("");
    let supported_programs = [
        "iTerm.app",
        "Apple_Terminal",
        "WezTerm",
        "Alacritty",
        "kitty",
        "Ghostty",
        "vscode",
    ];
    if supported_programs
        .iter()
        .any(|program| term_program.contains(program))
    {
        return true;
    }
    let supported_terms = [
        "xterm-256color",
        "xterm-kitty",
        "alacritty",
        "wezterm",
        "ghostty",
    ];
    if supported_terms.iter().any(|value| term.contains(value)) {
        return true;
    }
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
}

pub fn build_osc_query(osc_code: u32) -> String {
    format!("\u{1b}]{osc_code};?\u{7}")
}

fn response_has_rgb(response: &str) -> bool {
    let Ok(regex) = regex::Regex::new(
        r###"rgb:[0-9a-fA-F]{2,4}/[0-9a-fA-F]{2,4}/[0-9a-fA-F]{2,4}"###,
    ) else {
        return false;
    };
    regex.is_match(response)
}

fn is_complete_osc_response(response: &str) -> bool {
    let has_bel = response.contains('\u{7}');
    let has_st = response.contains("\u{1b}\\");
    response_has_rgb(response) && (has_bel || has_st || response.chars().count() > 30)
}

#[cfg(unix)]
fn send_osc_query(tty_path: &str, query: &str) -> Option<String> {
    use std::ffi::CString;
    use std::io::IsTerminal;

    if !std::io::stdin().is_terminal() {
        return None;
    }
    let c_path = CString::new(tty_path).ok()?;
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_WRONLY) };
    if fd < 0 {
        return None;
    }

    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    let mut have_saved = false;
    if unsafe { libc::tcgetattr(0, &mut saved) } == 0 {
        let mut raw = saved;
        unsafe { libc::cfmakeraw(&mut raw) };
        if unsafe { libc::tcsetattr(0, libc::TCSANOW, &raw) } == 0 {
            have_saved = true;
        }
    }

    let bytes = query.as_bytes();
    let written = unsafe {
        libc::write(
            fd,
            bytes.as_ptr().cast::<libc::c_void>(),
            bytes.len(),
        )
    };

    let mut response = String::new();
    let result: Option<String> = if written < 0 {
        None
    } else {
        let start = Instant::now();
        let timeout = Duration::from_millis(OSC_QUERY_TIMEOUT_MS);
        'read: loop {
            let elapsed = start.elapsed();
            if elapsed >= timeout {
                break 'read (!response.is_empty()).then_some(response.clone());
            }
            let remaining = timeout.saturating_sub(elapsed);
            let mut pfd = libc::pollfd {
                fd: 0,
                events: libc::POLLIN,
                revents: 0,
            };
            let millis = remaining.as_millis().min(i32::MAX as u128) as libc::c_int;
            let rc = unsafe { libc::poll(&mut pfd, 1, millis) };
            if rc <= 0 {
                break 'read (!response.is_empty()).then_some(response.clone());
            }
            let mut buf = [0u8; 256];
            let n = unsafe { libc::read(0, buf.as_mut_ptr().cast::<libc::c_void>(), buf.len()) };
            if n <= 0 {
                break 'read (!response.is_empty()).then_some(response.clone());
            }
            response.push_str(&String::from_utf8_lossy(&buf[..n as usize]));
            if is_complete_osc_response(&response) {
                break 'read Some(response.clone());
            }
        }
    };

    if have_saved {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &saved) };
    }
    unsafe { libc::close(fd) };
    result
}

#[cfg(not(unix))]
fn send_osc_query(_tty_path: &str, _query: &str) -> Option<String> {
    None
}

/// Query terminal for an OSC color code.
pub async fn query_terminal_osc(osc_code: u32) -> Option<String> {
    let query = build_osc_query(osc_code);
    let tty_path = "/dev/tty";
    tokio::task::spawn_blocking(move || send_osc_query(tty_path, &query))
        .await
        .ok()
        .flatten()
}

/// Parse RGB values from an OSC response into 0-255 channels.
pub fn parse_osc_response(response: &str) -> Option<[u8; 3]> {
    let regex = regex::Regex::new(
        r###"rgb:([0-9a-fA-F]{2,4})/([0-9a-fA-F]{2,4})/([0-9a-fA-F]{2,4})"###,
    )
    .ok()?;
    let captures = regex.captures(response)?;
    let r_hex = captures.get(1)?.as_str();
    let g_hex = captures.get(2)?.as_str();
    let b_hex = captures.get(3)?.as_str();
    let mut r = u32::from_str_radix(r_hex, 16).ok()?;
    let mut g = u32::from_str_radix(g_hex, 16).ok()?;
    let mut b = u32::from_str_radix(b_hex, 16).ok()?;
    if r_hex.len() == 4 {
        r = (r / 257).min(255);
        g = (g / 257).min(255);
        b = (b / 257).min(255);
    }
    Some([r as u8, g as u8, b as u8])
}

const XTERM_COLOR_STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
const ANSI_16_COLORS: [[u8; 3]; 16] = [
    [0, 0, 0],
    [205, 0, 0],
    [0, 205, 0],
    [205, 205, 0],
    [0, 0, 238],
    [205, 0, 205],
    [0, 205, 205],
    [229, 229, 229],
    [127, 127, 127],
    [255, 0, 0],
    [0, 255, 0],
    [255, 255, 0],
    [92, 92, 255],
    [255, 0, 255],
    [0, 255, 255],
    [255, 255, 255],
];

fn xterm_color_to_rgb(index: i64) -> Option<[u8; 3]> {
    if index < 0 {
        return None;
    }
    if (index as usize) < ANSI_16_COLORS.len() {
        return Some(ANSI_16_COLORS[index as usize]);
    }
    if (16..=231).contains(&index) {
        let base = index - 16;
        let r = base / 36;
        let g = (base % 36) / 6;
        let b = base % 6;
        let step = |value: i64| XTERM_COLOR_STEPS[value as usize];
        return Some([step(r), step(g), step(b)]);
    }
    if (232..=255).contains(&index) {
        let level = (8 + (index - 232) * 10) as u8;
        return Some([level, level, level]);
    }
    None
}

/// Detect background RGB from environment signals.
pub fn detect_bg_color_from_env(env: &BTreeMap<String, String>) -> Option<[u8; 3]> {
    if let Some(term_background) = env.get("TERM_BACKGROUND").map(|v| v.to_lowercase()) {
        if term_background == "dark" {
            return Some([0, 0, 0]);
        }
        if term_background == "light" {
            return Some([255, 255, 255]);
        }
    }
    let color_fg_bg = env.get("COLORFGBG")?;
    let parts: Vec<i64> = color_fg_bg
        .split(';')
        .filter_map(|part| part.trim().parse::<i64>().ok())
        .collect();
    let bg_index = *parts.last()?;
    xterm_color_to_rgb(bg_index)
}

/// Calculate brightness with the ITU-R BT.709 luminance formula.
pub fn calculate_brightness(rgb: [u8; 3]) -> u32 {
    let [r, g, b] = rgb;
    let value = 0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b);
    value.floor() as u32
}

pub fn theme_from_bg_color(rgb: [u8; 3]) -> ThemeName {
    if calculate_brightness(rgb) > 128 {
        ThemeName::Light
    } else {
        ThemeName::Dark
    }
}

pub fn theme_from_fg_color(rgb: [u8; 3]) -> ThemeName {
    if calculate_brightness(rgb) > 128 {
        ThemeName::Dark
    } else {
        ThemeName::Light
    }
}

fn detect_terminal_fallback_theme(env: &BTreeMap<String, String>) -> Option<ThemeName> {
    if env.get("TERM_PROGRAM").map(String::as_str) == Some("Apple_Terminal")
        && let Some(version_text) = env.get("TERM_PROGRAM_VERSION")
        && let Ok(version) = version_text.trim().parse::<i64>()
    {
        return Some(if version >= 400 {
            ThemeName::Dark
        } else {
            ThemeName::Light
        });
    }
    if env.contains_key("XTERM_VERSION")
        && matches!(
            env.get("TERM").map(String::as_str),
            Some("xterm") | Some("xterm-color")
        )
    {
        return Some(ThemeName::Light);
    }
    None
}

/// Synchronous background-color evidence usable before the OSC reply lands.
pub fn detect_bg_color_evidence(
    env: &BTreeMap<String, String>,
    supports_osc: Option<bool>,
) -> Option<[u8; 3]> {
    if let Some(rgb) = detect_bg_color_from_env(env) {
        return Some(rgb);
    }
    let supports = supports_osc.unwrap_or_else(|| terminal_supports_osc(env));
    if !supports {
        let fallback = detect_terminal_fallback_theme(env)?;
        return Some(match fallback {
            ThemeName::Dark => [0, 0, 0],
            ThemeName::Light => [255, 255, 255],
        });
    }
    None
}

fn detect_terminal_evidence_theme(env: &BTreeMap<String, String>) -> Option<ThemeName> {
    if let Some(rgb) = detect_bg_color_from_env(env) {
        return Some(theme_from_bg_color(rgb));
    }
    detect_terminal_fallback_theme(env)
}

/// Core OSC detection logic.
pub async fn detect_terminal_theme_core<F, Fut>(
    env: &BTreeMap<String, String>,
    query: F,
) -> Option<ThemeName>
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    if let Some(response) = query(11).await
        && let Some(rgb) = parse_osc_response(&response)
    {
        return Some(theme_from_bg_color(rgb));
    }
    if let Some(response) = query(10).await
        && let Some(rgb) = parse_osc_response(&response)
    {
        return Some(theme_from_fg_color(rgb));
    }
    detect_terminal_evidence_theme(env)
}

/// OSC theme detection with an injectable support gate and query function.
pub async fn detect_terminal_theme_with_support_hook<F, Fut>(
    env: &BTreeMap<String, String>,
    supports_osc: Option<bool>,
    query: F,
) -> Option<ThemeName>
where
    F: Fn(u32) -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    let supports = supports_osc.unwrap_or_else(|| terminal_supports_osc(env));
    if !supports {
        return detect_terminal_evidence_theme(env);
    }
    let future = detect_terminal_theme_core(env, query);
    tokio::time::timeout(Duration::from_millis(GLOBAL_OSC_TIMEOUT_MS), future)
        .await
        .unwrap_or_default()
}

/// Detect terminal theme by querying OSC 10/11.
pub async fn detect_terminal_theme(env: &BTreeMap<String, String>) -> Option<ThemeName> {
    detect_terminal_theme_with_support_hook(env, None, query_terminal_osc).await
}

pub fn get_global_osc_timeout() -> u64 {
    GLOBAL_OSC_TIMEOUT_MS
}

pub fn get_query_osc_timeout() -> u64 {
    OSC_QUERY_TIMEOUT_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_and_brightness() {
        let rgb = parse_osc_response("\u{1b}]11;rgb:ffff/0000/8080\u{7}").unwrap();
        assert_eq!(rgb, [255, 0, 128]);
        assert_eq!(theme_from_bg_color([0, 0, 0]), ThemeName::Dark);
        assert_eq!(theme_from_bg_color([255, 255, 255]), ThemeName::Light);
        let env = BTreeMap::from([("COLORFGBG".to_string(), "15;0".to_string())]);
        assert_eq!(detect_bg_color_from_env(&env), Some([0, 0, 0]));
    }
}
