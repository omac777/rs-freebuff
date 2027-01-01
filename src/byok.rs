//! BYOK selection state and display helpers.
//!
//! Port of the selection and formatting part of `cli/src/utils/byok.ts`.
//! Resolving credentials needs the SDK connection store and is not wired here.

use std::sync::{Mutex, OnceLock};

use crate::config_dir::try_get_config_dir;
use crate::project_files::get_config_dir;
use crate::settings::{ByokConnection, load_settings_from, settings_path};

struct ByokState {
    loaded: bool,
    selected: Option<ByokConnection>,
    setup_open: bool,
}

fn state_slot() -> &'static Mutex<ByokState> {
    static STATE: OnceLock<Mutex<ByokState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(ByokState {
            loaded: false,
            selected: None,
            setup_open: false,
        })
    })
}

fn default_config_dir() -> std::path::PathBuf {
    try_get_config_dir().unwrap_or_else(|_| get_config_dir())
}

fn ensure_loaded(state: &mut ByokState) {
    if !state.loaded {
        let settings = load_settings_from(&default_config_dir());
        state.selected = settings.byok_connection;
        state.loaded = true;
    }
}

pub fn initialize_byok_selection(config_dir: &std::path::Path) {
    if let Ok(mut state) = state_slot().lock() {
        state.selected = load_settings_from(config_dir).byok_connection;
        state.loaded = true;
    }
}

pub fn open_byok_setup() {
    if let Ok(mut state) = state_slot().lock() {
        state.setup_open = true;
    }
}

pub fn close_byok_setup() {
    if let Ok(mut state) = state_slot().lock() {
        state.setup_open = false;
    }
}

pub fn is_byok_setup_open() -> bool {
    state_slot()
        .lock()
        .map(|state| state.setup_open)
        .unwrap_or(false)
}

pub fn selected_byok_connection() -> Option<ByokConnection> {
    let mut state = state_slot().lock().ok()?;
    ensure_loaded(&mut state);
    state.selected.clone()
}

pub fn has_selected_byok_connection() -> bool {
    selected_byok_connection().is_some()
}

/// Save or clear the selected BYOK connection in settings and memory.
pub fn save_selected_byok_connection(
    connection: Option<ByokConnection>,
    config_dir: &std::path::Path,
) {
    let mut settings = load_settings_from(config_dir);
    settings.byok_connection = connection.clone();
    let _ = std::fs::create_dir_all(config_dir);
    if let Ok(text) = serde_json::to_string_pretty(&settings) {
        let _ = std::fs::write(settings_path(config_dir), text);
    }
    if let Ok(mut state) = state_slot().lock() {
        state.selected = connection;
        state.loaded = true;
        state.setup_open = false;
    }
}

/// The message shown when a selected connection cannot load.
pub fn byok_load_failure_message(error_name: Option<&str>, error_message: &str) -> String {
    if error_name == Some("ByokCredentialError") {
        format!("⚠️ Unable to load the selected BYOK connection: {error_message}")
    } else {
        "⚠️ Unable to load the selected BYOK connection. Check its credential and select it again.".to_string()
    }
}

pub fn describe_byok_connection(
    name: &str,
    provider: Option<&str>,
    model: &str,
) -> String {
    let provider_label = match provider {
        Some("openrouter") => "OpenRouter",
        Some("chatgpt") => "ChatGPT plan",
        _ => "OpenAI-compatible",
    };
    format!("{name} ({provider_label} · {model})")
}

pub fn is_byok_environment_variable_name(value: &str) -> bool {
    regex::Regex::new(r###"^[A-Z_][A-Z0-9_]*$"###)
        .map(|regex| regex.is_match(value))
        .unwrap_or(false)
}

pub fn reset_byok_state_for_tests() {
    if let Ok(mut state) = state_slot().lock() {
        state.loaded = false;
        state.selected = None;
        state.setup_open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_descriptions() {
        assert_eq!(
            describe_byok_connection("Work", Some("openrouter"), "model/x"),
            "Work (OpenRouter · model/x)"
        );
        assert_eq!(
            describe_byok_connection("Local", None, "llama"),
            "Local (OpenAI-compatible · llama)"
        );
        assert!(is_byok_environment_variable_name("OPENAI_API_KEY"));
        assert!(!is_byok_environment_variable_name("openai_key"));
        assert!(byok_load_failure_message(Some("ByokCredentialError"), "missing key")
            .contains("missing key"));
    }
}
