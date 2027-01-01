//! Terminal inline image rendering protocols.
//! Ported from `cli/src/utils/terminal-images.ts`.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalImageProtocol {
    Iterm2,
    Kitty,
    Sixel,
    None,
}

impl TerminalImageProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Iterm2 => "iterm2",
            Self::Kitty => "kitty",
            Self::Sixel => "sixel",
            Self::None => "none",
        }
    }
}

static CACHED_PROTOCOL: Mutex<Option<TerminalImageProtocol>> = Mutex::new(None);

#[derive(Debug, Clone, Default)]
pub struct TerminalImageOptions {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub filename: Option<String>,
}

pub fn detect_terminal_image_support(env: &HashMap<String, String>) -> TerminalImageProtocol {
    if let Ok(cache) = CACHED_PROTOCOL.lock()
        && let Some(protocol) = *cache
    {
        return protocol;
    }
    let protocol = detect_uncached(env);
    if let Ok(mut cache) = CACHED_PROTOCOL.lock() {
        *cache = Some(protocol);
    }
    protocol
}

fn detect_uncached(env: &HashMap<String, String>) -> TerminalImageProtocol {
    if env.get("TERM_PROGRAM").map(String::as_str) == Some("iTerm.app") {
        return TerminalImageProtocol::Iterm2;
    }
    if env.get("TERM").map(String::as_str) == Some("xterm-kitty")
        || env.contains_key("KITTY_WINDOW_ID")
    {
        return TerminalImageProtocol::Kitty;
    }
    if env
        .get("TERM")
        .is_some_and(|term| term.contains("sixel"))
        || env.get("SIXEL_SUPPORT").map(String::as_str) == Some("true")
    {
        return TerminalImageProtocol::Sixel;
    }
    TerminalImageProtocol::None
}

/// Clear the cached protocol. Used by tests and terminal re-detection.
pub fn reset_cached_terminal_image_protocol() {
    if let Ok(mut cache) = CACHED_PROTOCOL.lock() {
        *cache = None;
    }
}

pub fn supports_inline_images(env: &HashMap<String, String>) -> bool {
    detect_terminal_image_support(env) != TerminalImageProtocol::None
}

pub fn generate_iterm2_image_sequence(
    base64_data: &str,
    options: &TerminalImageOptions,
) -> String {
    let mut params: Vec<String> = Vec::new();
    params.push("inline=1".to_string());
    if let Some(width) = options.width {
        params.push(format!("width={width}"));
    }
    if let Some(height) = options.height {
        params.push(format!("height={height}"));
    }
    if let Some(name) = &options.filename {
        let encoded = base64::engine::general_purpose::STANDARD.encode(name.as_bytes());
        params.push(format!("name={encoded}"));
    }
    params.push(format!("size={}", base64_data.len()));
    format!(
        "\x1b]1337;File={}:{}\x07",
        params.join(";"),
        base64_data
    )
}

pub fn generate_kitty_image_sequence(
    base64_data: &str,
    width: Option<u32>,
    height: Option<u32>,
    id: Option<u32>,
) -> String {
    let mut pairs = vec!["a=T", "f=100", "t=d"];
    let width_text;
    let height_text;
    let id_text;
    if let Some(width) = width {
        width_text = format!("c={width}");
        pairs.push(&width_text);
    }
    if let Some(height) = height {
        height_text = format!("r={height}");
        pairs.push(&height_text);
    }
    if let Some(id) = id {
        id_text = format!("i={id}");
        pairs.push(&id_text);
    }
    let control = pairs.join(",");
    const CHUNK_SIZE: usize = 4096;
    if base64_data.len() <= CHUNK_SIZE {
        return format!("\x1b_G{control};{base64_data}\x1b\\");
    }
    let mut chunks = String::new();
    let mut start = 0;
    while start < base64_data.len() {
        let end = (start + CHUNK_SIZE).min(base64_data.len());
        let chunk = &base64_data[start..end];
        let is_last = end >= base64_data.len();
        if is_last {
            chunks.push_str(&format!("\x1b_G{control};{chunk}\x1b\\"));
        } else {
            chunks.push_str(&format!("\x1b_G{control},m=1;{chunk}\x1b\\"));
        }
        start = end;
    }
    chunks
}

pub fn render_inline_image(
    base64_data: &str,
    options: &TerminalImageOptions,
    env: &HashMap<String, String>,
) -> Option<String> {
    match detect_terminal_image_support(env) {
        TerminalImageProtocol::Iterm2 => Some(generate_iterm2_image_sequence(
            base64_data,
            options,
        )),
        TerminalImageProtocol::Kitty => Some(generate_kitty_image_sequence(
            base64_data,
            options.width,
            options.height,
            None,
        )),
        TerminalImageProtocol::Sixel | TerminalImageProtocol::None => None,
    }
}

pub fn get_image_support_description(env: &HashMap<String, String>) -> &'static str {
    match detect_terminal_image_support(env) {
        TerminalImageProtocol::Iterm2 => "iTerm2 inline images",
        TerminalImageProtocol::Kitty => "Kitty graphics protocol",
        TerminalImageProtocol::Sixel => "Sixel graphics",
        TerminalImageProtocol::None => "No inline image support",
    }
}
