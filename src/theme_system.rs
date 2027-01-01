//! Theme system: defaults, terminal capability checks, IDE theme detection,
//! markdown palette, reactive theme store, and theme hooks.
//!
//! Port of `cli/src/utils/theme-system.ts` and `cli/src/hooks/use-theme.tsx`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use crate::terminal_color_detection::{
    detect_bg_color_evidence, theme_from_bg_color,
};
use crate::theme_config::{
    ChatTheme, ChatThemeOverrides, MarkdownThemeOverrides, ThemeConfig, ThemeName, ThemePlugin,
    build_theme,
};

/// Check if the terminal supports truecolor (24-bit color).
pub fn supports_truecolor(env: &BTreeMap<String, String>) -> bool {
    let term_program = env
        .get("TERM_PROGRAM")
        .map(|value| value.to_lowercase())
        .unwrap_or_default();
    if term_program == "apple_terminal" {
        return false;
    }
    if let Some(colorterm) = env.get("COLORTERM").map(|value| value.to_lowercase())
        && (colorterm == "truecolor" || colorterm == "24bit")
    {
        return true;
    }
    let truecolor_terminals = [
        "iterm.app",
        "hyper",
        "wezterm",
        "alacritty",
        "kitty",
        "ghostty",
        "vscode",
    ];
    if truecolor_terminals
        .iter()
        .any(|name| term_program.contains(name))
    {
        return true;
    }
    let term = env
        .get("TERM")
        .map(|value| value.to_lowercase())
        .unwrap_or_default();
    if term.contains("truecolor") || term.contains("24bit") {
        return true;
    }
    term == "xterm-kitty" || term == "alacritty" || term.contains("ghostty")
}

pub fn get_logo_block_color(theme_name: ThemeName, env: &BTreeMap<String, String>) -> String {
    let truecolor = supports_truecolor(env);
    match theme_name {
        ThemeName::Dark => {
            if truecolor {
                "#ffffff"
            } else {
                "white"
            }
        }
        ThemeName::Light => {
            if truecolor {
                "#000000"
            } else {
                "black"
            }
        }
    }
    .to_string()
}

pub fn get_logo_accent_color(theme_name: ThemeName, env: &BTreeMap<String, String>) -> String {
    let truecolor = supports_truecolor(env);
    match theme_name {
        ThemeName::Dark => {
            if truecolor {
                "#9EFC62"
            } else {
                "lime"
            }
        }
        ThemeName::Light => {
            if truecolor {
                "#65A83E"
            } else {
                "green"
            }
        }
    }
    .to_string()
}

const IDE_THEME_DARK_HINTS: [&str; 22] = [
    "dark",
    "midnight",
    "night",
    "noir",
    "black",
    "charcoal",
    "dim",
    "dracula",
    "darcula",
    "moon",
    "nebula",
    "obsidian",
    "shadow",
    "storm",
    "monokai",
    "ayu mirage",
    "material darker",
    "tokyo",
    "abyss",
    "zed dark",
    "vs dark",
    "",
];

const IDE_THEME_LIGHT_HINTS: [&str; 14] = [
    "light",
    "day",
    "dawn",
    "bright",
    "paper",
    "sun",
    "snow",
    "cloud",
    "white",
    "solarized light",
    "pastel",
    "cream",
    "zed light",
    "vs light",
];

const VS_CODE_PRODUCT_DIRS: [&str; 6] = [
    "Code",
    "Code - Insiders",
    "Code - OSS",
    "VSCodium",
    "VSCodium - Insiders",
    "Cursor",
];

fn normalize_theme_name(theme_name: &str) -> String {
    theme_name.trim().to_lowercase()
}

fn infer_theme_from_name(theme_name: &str) -> Option<ThemeName> {
    let normalized = normalize_theme_name(theme_name);
    if IDE_THEME_DARK_HINTS
        .iter()
        .filter(|hint| !hint.is_empty())
        .any(|hint| normalized.contains(hint))
    {
        return Some(ThemeName::Dark);
    }
    if IDE_THEME_LIGHT_HINTS
        .iter()
        .any(|hint| normalized.contains(hint))
    {
        return Some(ThemeName::Light);
    }
    None
}

fn strip_json_style_comments(raw: &str) -> String {
    let block = regex::Regex::new(r###"(?s)/\*.*?\*/"###)
        .map(|regex| regex.replace_all(raw, "").to_string())
        .unwrap_or_else(|_| raw.to_string());
    match regex::Regex::new(r###"(?m)^\s*//.*$"###) {
        Ok(regex) => regex.replace_all(&block, "").to_string(),
        Err(_) => block,
    }
}

fn safe_read_file(file_path: &Path) -> Option<String> {
    std::fs::read_to_string(file_path).ok()
}

fn home_dir(env: &BTreeMap<String, String>) -> PathBuf {
    env.get("HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn collect_existing_paths(candidates: &[PathBuf]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for candidate in candidates {
        if candidate.as_os_str().is_empty() {
            continue;
        }
        if candidate.exists() && seen.insert(candidate.clone()) {
            result.push(candidate.clone());
        }
    }
    result
}

fn platform_dir(env: &BTreeMap<String, String>, macos: &[&str], linux: &[&str]) -> Option<PathBuf> {
    let home = home_dir(env);
    match std::env::consts::OS {
        "macos" => {
            let mut path = home.join("Library").join("Application Support");
            for part in macos {
                path = path.join(part);
            }
            Some(path)
        }
        "windows" => env.get("APPDATA").map(|app_data| {
            let mut path = PathBuf::from(app_data);
            for part in linux {
                path = path.join(part);
            }
            path
        }),
        _ => {
            let config = env
                .get("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"));
            let mut path = config;
            for part in linux {
                path = path.join(part);
            }
            Some(path)
        }
    }
}

pub fn resolve_vscode_settings_paths(env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let mut settings = Vec::new();
    for product in VS_CODE_PRODUCT_DIRS {
        if let Some(base) = platform_dir(env, &[product, "User"], &[product, "User"]) {
            settings.push(base.join("settings.json"));
        }
    }
    settings
}

fn resolve_jetbrains_laf_paths(env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for key in ["IDE_CONFIG_DIR", "JB_IDE_CONFIG_DIR"] {
        if let Some(dir) = env.get(key) {
            candidates.push(PathBuf::from(dir).join("options").join("laf.xml"));
        }
    }
    let home = home_dir(env);
    let mut base_dirs = Vec::new();
    match std::env::consts::OS {
        "macos" => base_dirs.push(home.join("Library/Application Support/JetBrains")),
        "windows" => {
            if let Some(app_data) = env.get("APPDATA") {
                base_dirs.push(PathBuf::from(app_data).join("JetBrains"));
            }
        }
        _ => {
            base_dirs.push(home.join(".config/JetBrains"));
            base_dirs.push(home.join(".local/share/JetBrains"));
        }
    }
    for base in base_dirs {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir_path = entry.path();
            if !dir_path.is_dir() {
                continue;
            }
            candidates.push(dir_path.join("options").join("laf.xml"));
        }
    }
    candidates
}

fn resolve_zed_settings_paths(env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let home = home_dir(env);
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |path: PathBuf| {
        if seen.insert(path.clone()) {
            dirs.push(path);
        }
    };
    let xdg_config = env
        .get("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    push(xdg_config.join("zed"));
    push(xdg_config.join("dev.zed.Zed"));
    match std::env::consts::OS {
        "macos" => {
            push(home.join("Library/Application Support/Zed"));
            push(home.join("Library/Application Support/dev.zed.Zed"));
        }
        "windows" => {
            if let Some(app_data) = env.get("APPDATA") {
                let app_data = PathBuf::from(app_data);
                push(app_data.join("Zed"));
                push(app_data.join("dev.zed.Zed"));
            }
        }
        _ => {
            push(home.join(".config/zed"));
            push(home.join(".config/dev.zed.Zed"));
            push(home.join(".local/share/zed"));
            push(home.join(".local/share/dev.zed.Zed"));
        }
    }
    push(home.join(".zed"));
    dirs.into_iter()
        .map(|dir| dir.join("settings.json"))
        .collect()
}

fn extract_vscode_theme(content: &str) -> Option<ThemeName> {
    if let Ok(regex) = regex::Regex::new(
        r###"(?i)"workbench\.colorTheme"\s*:\s*"([^"]+)""###,
    ) && let Some(captures) = regex.captures(content)
        && let Some(value) = captures.get(1)
        && let Some(theme) = infer_theme_from_name(value.as_str())
    {
        return Some(theme);
    }
    let auto_detect = regex::Regex::new(
        r###"(?i)"window\.autoDetectColorScheme"\s*:\s*(true|false)"###,
    )
    .ok()
    .and_then(|regex| regex.captures(content))
    .and_then(|captures| captures.get(1).map(|m| m.as_str().eq_ignore_ascii_case("true")))
    .unwrap_or(false);
    if auto_detect {
        for key in [
            r###"(?i)"workbench\.preferredDarkColorTheme"\s*:\s*"([^"]+)""###,
            r###"(?i)"workbench\.preferredLightColorTheme"\s*:\s*"([^"]+)""###,
        ] {
            if let Ok(regex) = regex::Regex::new(key)
                && let Some(captures) = regex.captures(content)
                && let Some(value) = captures.get(1)
                && let Some(theme) = infer_theme_from_name(value.as_str())
            {
                return Some(theme);
            }
        }
    }
    None
}

fn jetbrains_autodetect(content: &str) -> bool {
    regex::Regex::new(
        r###"(?i)<component[^>]+name="LafManager"[^>]+autodetect="(true|false)""###,
    )
    .ok()
    .and_then(|regex| regex.captures(content))
    .and_then(|captures| captures.get(1).map(|m| m.as_str().eq_ignore_ascii_case("true")))
    .unwrap_or(false)
}

fn extract_jetbrains_theme(content: &str) -> Option<ThemeName> {
    if jetbrains_autodetect(content) {
        return None;
    }
    let normalized = content.to_lowercase();
    if normalized.contains("darcula") || normalized.contains("dark") {
        return Some(ThemeName::Dark);
    }
    if normalized.contains("light") {
        return Some(ThemeName::Light);
    }
    None
}

fn is_vscode_family_terminal(env: &BTreeMap<String, String>) -> bool {
    if env
        .get("TERM_PROGRAM")
        .map(|value| value.eq_ignore_ascii_case("vscode"))
        .unwrap_or(false)
    {
        return true;
    }
    [
        "VSCODE_GIT_IPC_HANDLE",
        "VSCODE_PID",
        "VSCODE_CWD",
        "VSCODE_NLS_CONFIG",
        "CURSOR_PORT",
        "CURSOR",
    ]
    .iter()
    .any(|key| env.contains_key(*key))
}

fn is_jetbrains_terminal(env: &BTreeMap<String, String>) -> bool {
    if env
        .get("TERMINAL_EMULATOR")
        .map(|value| value.to_lowercase().contains("jetbrains"))
        .unwrap_or(false)
    {
        return true;
    }
    [
        "JETBRAINS_REMOTE_RUN",
        "IDEA_INITIAL_DIRECTORY",
        "IDE_CONFIG_DIR",
        "JB_IDE_CONFIG_DIR",
    ]
    .iter()
    .any(|key| env.contains_key(*key))
}

fn is_zed_terminal(env: &BTreeMap<String, String>) -> bool {
    env.get("TERM_PROGRAM")
        .map(|value| value.eq_ignore_ascii_case("zed"))
        .unwrap_or(false)
}

fn detect_vscode_theme(env: &BTreeMap<String, String>) -> Option<ThemeName> {
    if !is_vscode_family_terminal(env) {
        return None;
    }
    let auto_detect_regex =
        regex::Regex::new(r###"(?i)"window\.autoDetectColorScheme"\s*:\s*(true|false)"###)
            .ok();
    for settings_path in collect_existing_paths(&resolve_vscode_settings_paths(env)) {
        let Some(content) = safe_read_file(&settings_path) else {
            continue;
        };
        if let Some(theme) = extract_vscode_theme(&content) {
            return Some(theme);
        }
        let auto_detect = auto_detect_regex
            .as_ref()
            .and_then(|regex| regex.captures(&content))
            .and_then(|captures| {
                captures
                    .get(1)
                    .map(|m| m.as_str().eq_ignore_ascii_case("true"))
            })
            .unwrap_or(false);
        if auto_detect {
            return Some(detect_platform_theme());
        }
    }
    let theme_kind = env
        .get("VSCODE_THEME_KIND")
        .or_else(|| env.get("VSCODE_COLOR_THEME_KIND"));
    if let Some(value) = theme_kind {
        let normalized = value.trim().to_lowercase();
        if normalized == "dark" || normalized == "hc" {
            return Some(ThemeName::Dark);
        }
        if normalized == "light" {
            return Some(ThemeName::Light);
        }
    }
    None
}

fn detect_jetbrains_theme(env: &BTreeMap<String, String>) -> Option<ThemeName> {
    if !is_jetbrains_terminal(env) {
        return None;
    }
    for laf_path in collect_existing_paths(&resolve_jetbrains_laf_paths(env)) {
        let Some(content) = safe_read_file(&laf_path) else {
            continue;
        };
        if let Some(theme) = extract_jetbrains_theme(&content) {
            return Some(theme);
        }
        if jetbrains_autodetect(&content) {
            return Some(detect_platform_theme());
        }
    }
    None
}

fn extract_zed_theme(content: &str) -> Option<ThemeName> {
    let sanitized = strip_json_style_comments(content);
    let parsed: serde_json::Value = serde_json::from_str(&sanitized).ok()?;
    let mut candidates: Vec<String> = Vec::new();
    if let Some(theme_setting) = parsed.get("theme") {
        if let Some(value) = theme_setting.as_str() {
            candidates.push(value.to_string());
        } else if let Some(theme_config) = theme_setting.as_object() {
            if let Some(mode_raw) = theme_config.get("mode").and_then(|v| v.as_str()) {
                let mode = mode_raw.to_lowercase();
                if mode == "system" {
                    return None;
                }
                if mode == "dark" || mode == "light" {
                    candidates.push(mode.clone());
                    if let Some(mode_theme) = theme_config.get(&mode).and_then(|v| v.as_str()) {
                        candidates.push(mode_theme.to_string());
                    }
                }
            }
            for key in ["dark", "light"] {
                if let Some(value) = theme_config.get(key).and_then(|v| v.as_str()) {
                    candidates.push(value.to_string());
                }
            }
        }
    }
    if let Some(appearance) = parsed.get("appearance").and_then(|v| v.as_object()) {
        for key in ["theme", "theme_preference"] {
            if let Some(value) = appearance.get(key).and_then(|v| v.as_str()) {
                candidates.push(value.to_string());
            }
        }
    }
    if let Some(ui) = parsed.get("ui").and_then(|v| v.as_object())
        && let Some(value) = ui.get("theme").and_then(|v| v.as_str())
    {
        candidates.push(value.to_string());
    }
    for candidate in candidates {
        if let Some(theme) = infer_theme_from_name(&candidate) {
            return Some(theme);
        }
    }
    None
}

fn zed_theme_is_system(content: &str) -> bool {
    let sanitized = strip_json_style_comments(content);
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&sanitized) else {
        return false;
    };
    parsed
        .get("theme")
        .and_then(|v| v.as_object())
        .and_then(|config| config.get("mode"))
        .and_then(|v| v.as_str())
        .is_some_and(|mode| mode.eq_ignore_ascii_case("system"))
}

fn detect_zed_theme(env: &BTreeMap<String, String>) -> Option<ThemeName> {
    if !is_zed_terminal(env) {
        return None;
    }
    for settings_path in collect_existing_paths(&resolve_zed_settings_paths(env)) {
        let Some(content) = safe_read_file(&settings_path) else {
            continue;
        };
        if let Some(theme) = extract_zed_theme(&content) {
            return Some(theme);
        }
        if zed_theme_is_system(&content) {
            return Some(detect_platform_theme());
        }
    }
    None
}

pub fn detect_ide_theme(env: &BTreeMap<String, String>) -> Option<ThemeName> {
    if let Some(theme) = detect_vscode_theme(env) {
        return Some(theme);
    }
    if let Some(theme) = detect_jetbrains_theme(env) {
        return Some(theme);
    }
    detect_zed_theme(env)
}

pub fn detect_terminal_overrides() -> Option<ThemeName> {
    None
}

fn run_system_command(command: &[&str]) -> Option<String> {
    let (binary, args) = command.split_first()?;
    let output = Command::new(binary).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

/// Detect the operating system theme.
pub fn detect_platform_theme() -> ThemeName {
    match std::env::consts::OS {
        "macos" => {
            let value = run_system_command(&[
                "defaults",
                "read",
                "-g",
                "AppleInterfaceStyle",
            ]);
            if value
                .map(|v| v.eq_ignore_ascii_case("dark"))
                .unwrap_or(false)
            {
                return ThemeName::Dark;
            }
            ThemeName::Light
        }
        "linux" => {
            let value = run_system_command(&[
                "gsettings",
                "get",
                "org.gnome.desktop.interface",
                "color-scheme",
            ]);
            if let Some(value) = value {
                let lower = value.to_lowercase();
                if lower.contains("dark") {
                    return ThemeName::Dark;
                }
                if lower.contains("light") {
                    return ThemeName::Light;
                }
            }
            ThemeName::Dark
        }
        _ => ThemeName::Dark,
    }
}

/// Default theme for the given name.
pub fn chat_theme(name: ThemeName) -> ChatTheme {
    let heading_fg = |color: &str| {
        let mut map = BTreeMap::new();
        for level in 1..=6u8 {
            map.insert(level, color.to_string());
        }
        map
    };
    match name {
        ThemeName::Dark => ChatTheme {
            name: ThemeName::Dark,
            primary: "#9EFC62".to_string(),
            secondary: "#a3aed0".to_string(),
            success: "#22c55e".to_string(),
            error: "#ef4444".to_string(),
            warning: "#FFA500".to_string(),
            info: "#9EFC62".to_string(),
            link: "#3B82F6".to_string(),
            directory: "#9CA3AF".to_string(),
            foreground: "#f1f5f9".to_string(),
            background: "transparent".to_string(),
            muted: "#acb3bf".to_string(),
            border: "#536175".to_string(),
            surface: "#202327".to_string(),
            surface_hover: "#334155".to_string(),
            ai_line: "#6b7280".to_string(),
            user_line: "#9EFC62".to_string(),
            agent_toggle_header_bg: "#f97316".to_string(),
            agent_toggle_expanded_bg: "#1d4ed8".to_string(),
            agent_focused_bg: "#334155".to_string(),
            agent_content_bg: "#000000".to_string(),
            input_fg: "#f5f5f5".to_string(),
            input_focused_fg: "#ffffff".to_string(),
            mode_fast_bg: "#f97316".to_string(),
            mode_fast_text: "#f97316".to_string(),
            mode_max_bg: "#dc2626".to_string(),
            mode_max_text: "#dc2626".to_string(),
            mode_plan_bg: "#1e40af".to_string(),
            mode_plan_text: "#1e40af".to_string(),
            image_card_border: "#6B7280".to_string(),
            markdown: Some(MarkdownThemeOverrides {
                code_background: Some("#374151".to_string()),
                code_header_fg: Some("#5b647a".to_string()),
                inline_code_fg: Some("#FF8534".to_string()),
                code_text_fg: Some("#f1f5f9".to_string()),
                heading_fg: heading_fg("#facc15"),
                list_bullet_fg: Some("#a3aed0".to_string()),
                blockquote_border_fg: Some("#334155".to_string()),
                blockquote_text_fg: Some("#e2e8f0".to_string()),
                divider_fg: Some("#283042".to_string()),
                code_monochrome: Some(false),
                link_fg: None,
            }),
            message_text_attributes: None,
        },
        ThemeName::Light => ChatTheme {
            name: ThemeName::Light,
            primary: "#65A83E".to_string(),
            secondary: "#6b7280".to_string(),
            success: "#059669".to_string(),
            error: "#ef4444".to_string(),
            warning: "#F59E0B".to_string(),
            info: "#65A83E".to_string(),
            link: "#2563EB".to_string(),
            directory: "#6B7280".to_string(),
            foreground: "#111827".to_string(),
            background: "transparent".to_string(),
            muted: "#6b7280".to_string(),
            border: "#d1d5db".to_string(),
            surface: "#f3f4f6".to_string(),
            surface_hover: "#e5e7eb".to_string(),
            ai_line: "#6b7280".to_string(),
            user_line: "#65A83E".to_string(),
            agent_toggle_header_bg: "#ea580c".to_string(),
            agent_toggle_expanded_bg: "#1d4ed8".to_string(),
            agent_focused_bg: "#f3f4f6".to_string(),
            agent_content_bg: "#ffffff".to_string(),
            input_fg: "#111827".to_string(),
            input_focused_fg: "#000000".to_string(),
            mode_fast_bg: "#f97316".to_string(),
            mode_fast_text: "#f97316".to_string(),
            mode_max_bg: "#dc2626".to_string(),
            mode_max_text: "#dc2626".to_string(),
            mode_plan_bg: "#1e40af".to_string(),
            mode_plan_text: "#1e40af".to_string(),
            image_card_border: "#6B7280".to_string(),
            markdown: Some(MarkdownThemeOverrides {
                code_background: Some("#f3f4f6".to_string()),
                code_header_fg: Some("#6b7280".to_string()),
                inline_code_fg: Some("#C45A00".to_string()),
                code_text_fg: Some("#111827".to_string()),
                heading_fg: heading_fg("#dc2626"),
                list_bullet_fg: Some("#6b7280".to_string()),
                blockquote_border_fg: Some("#d1d5db".to_string()),
                blockquote_text_fg: Some("#374151".to_string()),
                divider_fg: Some("#e5e7eb".to_string()),
                code_monochrome: Some(false),
                link_fg: None,
            }),
            message_text_attributes: None,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownPalette {
    pub inline_code_fg: String,
    pub code_background: String,
    pub code_header_fg: String,
    pub heading_fg: BTreeMap<u8, String>,
    pub list_bullet_fg: String,
    pub blockquote_border_fg: String,
    pub blockquote_text_fg: String,
    pub divider_fg: String,
    pub code_text_fg: String,
    pub code_monochrome: bool,
    pub link_fg: String,
}

pub fn create_markdown_palette(theme: &ChatTheme) -> MarkdownPalette {
    let mut heading_fg = BTreeMap::new();
    for level in 1..=6u8 {
        heading_fg.insert(level, theme.primary.clone());
    }
    if let Some(markdown) = &theme.markdown {
        for (level, color) in &markdown.heading_fg {
            heading_fg.insert(*level, color.clone());
        }
    }
    let markdown = theme.markdown.as_ref();
    MarkdownPalette {
        inline_code_fg: markdown
            .and_then(|m| m.inline_code_fg.clone())
            .unwrap_or_else(|| theme.foreground.clone()),
        code_background: markdown
            .and_then(|m| m.code_background.clone())
            .unwrap_or_else(|| theme.background.clone()),
        code_header_fg: markdown
            .and_then(|m| m.code_header_fg.clone())
            .unwrap_or_else(|| theme.secondary.clone()),
        heading_fg,
        list_bullet_fg: markdown
            .and_then(|m| m.list_bullet_fg.clone())
            .unwrap_or_else(|| theme.secondary.clone()),
        blockquote_border_fg: markdown
            .and_then(|m| m.blockquote_border_fg.clone())
            .unwrap_or_else(|| theme.secondary.clone()),
        blockquote_text_fg: markdown
            .and_then(|m| m.blockquote_text_fg.clone())
            .unwrap_or_else(|| theme.foreground.clone()),
        divider_fg: markdown
            .and_then(|m| m.divider_fg.clone())
            .unwrap_or_else(|| theme.secondary.clone()),
        code_text_fg: markdown
            .and_then(|m| m.code_text_fg.clone())
            .unwrap_or_else(|| theme.foreground.clone()),
        code_monochrome: markdown.and_then(|m| m.code_monochrome).unwrap_or(true),
        link_fg: markdown
            .and_then(|m| m.link_fg.clone())
            .unwrap_or_else(|| theme.link.clone()),
    }
}

pub fn clone_chat_theme(input: &ChatTheme) -> ChatTheme {
    input.clone()
}

/// Resolve a theme color value with an optional fallback.
pub fn resolve_theme_color(color: Option<&str>, fallback: Option<&str>) -> Option<String> {
    if let Some(value) = color {
        let normalized = value.trim().to_lowercase();
        if !normalized.is_empty() && normalized != "default" {
            return Some(value.to_string());
        }
    }
    fallback.and_then(|value| resolve_theme_color(Some(value), None))
}

type ThemeResolver = Box<dyn Fn() -> ThemeName + Send + Sync>;
type ThemeUpdater = Box<dyn Fn(ThemeName) + Send + Sync>;

struct ThemeGlobalState {
    osc_detected_theme: Option<ThemeName>,
    theme_resolver: Option<ThemeResolver>,
    theme_store_updater: Option<ThemeUpdater>,
    config: ThemeConfig,
}

fn global_state() -> &'static Mutex<ThemeGlobalState> {
    static STATE: OnceLock<Mutex<ThemeGlobalState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(ThemeGlobalState {
            osc_detected_theme: None,
            theme_resolver: None,
            theme_store_updater: None,
            config: ThemeConfig::default(),
        })
    })
}

pub fn get_osc_detected_theme() -> Option<ThemeName> {
    global_state()
        .lock()
        .ok()
        .and_then(|state| state.osc_detected_theme)
}

pub fn set_osc_detected_theme(theme: Option<ThemeName>) {
    if let Ok(mut state) = global_state().lock() {
        state.osc_detected_theme = theme;
    }
}

pub fn apply_osc_detected_theme(theme: Option<ThemeName>) {
    set_osc_detected_theme(theme);
    if theme.is_none() {
        return;
    }
    let has_callbacks = global_state()
        .lock()
        .map(|state| state.theme_resolver.is_some() && state.theme_store_updater.is_some())
        .unwrap_or(false);
    if has_callbacks {
        recompute_system_theme();
    }
}

pub fn set_theme_resolver(resolver: ThemeResolver) {
    if let Ok(mut state) = global_state().lock() {
        state.theme_resolver = Some(resolver);
    }
}

pub fn initialize_theme_watcher(setter: ThemeUpdater) {
    if let Ok(mut state) = global_state().lock() {
        state.theme_store_updater = Some(setter);
    }
}

pub fn set_theme_config(config: ThemeConfig) {
    if let Ok(mut state) = global_state().lock() {
        state.config = config;
    }
}

pub fn theme_config_custom_colors() -> Option<ChatThemeOverrides> {
    global_state()
        .lock()
        .ok()
        .and_then(|state| state.config.custom_colors.clone())
}

pub fn theme_config_plugins() -> Vec<Arc<dyn ThemePlugin>> {
    global_state()
        .lock()
        .map(|state| state.config.plugins.clone())
        .unwrap_or_default()
}

fn env_map() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

/// Recompute the system theme and notify the store when it changed.
pub fn recompute_system_theme() {
    let env = env_map();
    let preference = env
        .get("OPEN_TUI_THEME")
        .or_else(|| env.get("OPENTUI_THEME"))
        .map(|value| value.to_lowercase());
    if let Some(pref) = preference
        && pref != "opposite"
    {
        return;
    }
    let resolved = {
        let state = match global_state().lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        match &state.theme_resolver {
            Some(resolver) => resolver(),
            None => return,
        }
    };
    let updater = global_state()
        .lock()
        .ok()
        .and_then(|state| state.theme_store_updater.as_ref().map(|updater| updater(resolved)));
    let _ = updater;
}

pub fn setup_file_watchers() {
    // File watching needs a platform watcher service; the watch target list is
    // available through `theme_watch_targets`.
}

/// Paths whose changes can alter the system or IDE theme.
pub fn theme_watch_targets(env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let home = home_dir(env);
    let mut targets = Vec::new();
    if std::env::consts::OS == "macos" {
        targets.push(home.join("Library/Preferences/.GlobalPreferences.plist"));
        targets.push(home.join("Library/Preferences/com.apple.Terminal.plist"));
    }
    if is_vscode_family_terminal(env) {
        targets.extend(resolve_vscode_settings_paths(env));
    }
    if is_jetbrains_terminal(env) {
        targets.extend(resolve_jetbrains_laf_paths(env));
    }
    if is_zed_terminal(env) {
        targets.extend(resolve_zed_settings_paths(env));
    }
    targets
}

pub fn enable_manual_theme_refresh() {
    // SIGUSR2 handling is wired by the terminal host process.
}

/// Detect the system theme using the full priority chain.
pub fn detect_system_theme() -> ThemeName {
    let env = env_map();
    let preference = env
        .get("OPEN_TUI_THEME")
        .or_else(|| env.get("OPENTUI_THEME"))
        .map(|value| value.to_lowercase());
    if let Some(pref) = &preference
        && (pref == "dark" || pref == "light")
    {
        return if pref == "dark" {
            ThemeName::Dark
        } else {
            ThemeName::Light
        };
    }
    let prefer = |env: &BTreeMap<String, String>| -> ThemeName {
        if let Some(theme) = detect_terminal_overrides() {
            return theme;
        }
        if let Some(theme) = detect_ide_theme(env) {
            return theme;
        }
        if let Some(theme) = get_osc_detected_theme() {
            return theme;
        }
        if let Some(rgb) = detect_bg_color_evidence(env, None) {
            return theme_from_bg_color(rgb);
        }
        detect_platform_theme()
    };
    let resolved = prefer(&env);
    if preference.as_deref() == Some("opposite") {
        resolved.opposite()
    } else {
        resolved
    }
}

/// Reactive theme store.
#[derive(Debug, Clone)]
pub struct ThemeStore {
    theme: ChatTheme,
}

impl ThemeStore {
    pub fn new(initial_name: ThemeName) -> Self {
        let base = clone_chat_theme(&chat_theme(initial_name));
        let theme = build_theme(
            &base,
            initial_name,
            theme_config_custom_colors().as_ref(),
            &theme_config_plugins(),
        );
        Self { theme }
    }

    pub fn theme(&self) -> &ChatTheme {
        &self.theme
    }

    pub fn set_theme_name(&mut self, name: ThemeName) {
        if self.theme.name == name {
            return;
        }
        let base = clone_chat_theme(&chat_theme(name));
        let theme = build_theme(
            &base,
            name,
            theme_config_custom_colors().as_ref(),
            &theme_config_plugins(),
        );
        self.theme = theme;
    }
}

/// Initialize the theme store with resolver and watcher wiring.
pub fn initialize_theme_store() -> ThemeStore {
    set_theme_resolver(Box::new(detect_system_theme));
    setup_file_watchers();
    let initial_name = detect_system_theme();
    ThemeStore::new(initial_name)
}

/// Return the current theme from a store.
pub fn use_theme(store: &ThemeStore) -> &ChatTheme {
    store.theme()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_defaults_and_palette() {
        let dark = chat_theme(ThemeName::Dark);
        assert_eq!(dark.primary, "#9EFC62");
        let light = chat_theme(ThemeName::Light);
        assert_eq!(light.primary, "#65A83E");
        let palette = create_markdown_palette(&dark);
        assert_eq!(palette.heading_fg.get(&1).map(String::as_str), Some("#facc15"));
        assert!(!palette.code_monochrome);
    }

    #[test]
    fn truecolor_and_ide_detection() {
        let env = BTreeMap::from([("TERM_PROGRAM".to_string(), "Apple_Terminal".to_string())]);
        assert!(!supports_truecolor(&env));
        let vscode = BTreeMap::from([(
            "VSCODE_THEME_KIND".to_string(),
            "dark".to_string(),
        )]);
        assert_eq!(detect_vscode_theme(&vscode), Some(ThemeName::Dark));
        assert_eq!(
            extract_zed_theme(r###"{"theme":{"mode":"light"}}"###),
            Some(ThemeName::Light)
        );
    }

    #[test]
    fn theme_store_and_override() {
        let mut store = ThemeStore::new(ThemeName::Dark);
        assert_eq!(store.theme().name, ThemeName::Dark);
        store.set_theme_name(ThemeName::Light);
        assert_eq!(store.theme().name, ThemeName::Light);
        let overrides = crate::theme_config::ChatThemeOverrides {
            primary: Some("\u{23}000000".to_string()),
            ..Default::default()
        };
        let built = build_theme(&chat_theme(ThemeName::Dark), ThemeName::Dark, Some(&overrides), &[]);
        assert_eq!(built.primary, "#000000");
    }
}
