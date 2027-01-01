//! Theme configuration, plugin support, and default theme overrides.
//!
//! Port of `cli/src/types/theme-system.ts` and `cli/src/utils/theme-config.ts`.

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeName {
    Dark,
    Light,
}

impl ThemeName {
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeName::Dark => "dark",
            ThemeName::Light => "light",
        }
    }

    pub fn opposite(self) -> ThemeName {
        match self {
            ThemeName::Dark => ThemeName::Light,
            ThemeName::Light => ThemeName::Dark,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkdownThemeOverrides {
    pub code_background: Option<String>,
    pub code_header_fg: Option<String>,
    pub inline_code_fg: Option<String>,
    pub code_text_fg: Option<String>,
    pub heading_fg: BTreeMap<u8, String>,
    pub list_bullet_fg: Option<String>,
    pub blockquote_border_fg: Option<String>,
    pub blockquote_text_fg: Option<String>,
    pub divider_fg: Option<String>,
    pub code_monochrome: Option<bool>,
    pub link_fg: Option<String>,
}

impl MarkdownThemeOverrides {
    pub fn merge_from(&mut self, other: &MarkdownThemeOverrides) {
        if let Some(value) = &other.code_background {
            self.code_background = Some(value.clone());
        }
        if let Some(value) = &other.code_header_fg {
            self.code_header_fg = Some(value.clone());
        }
        if let Some(value) = &other.inline_code_fg {
            self.inline_code_fg = Some(value.clone());
        }
        if let Some(value) = &other.code_text_fg {
            self.code_text_fg = Some(value.clone());
        }
        for (level, color) in &other.heading_fg {
            self.heading_fg.insert(*level, color.clone());
        }
        if let Some(value) = &other.list_bullet_fg {
            self.list_bullet_fg = Some(value.clone());
        }
        if let Some(value) = &other.blockquote_border_fg {
            self.blockquote_border_fg = Some(value.clone());
        }
        if let Some(value) = &other.blockquote_text_fg {
            self.blockquote_text_fg = Some(value.clone());
        }
        if let Some(value) = &other.divider_fg {
            self.divider_fg = Some(value.clone());
        }
        if let Some(value) = other.code_monochrome {
            self.code_monochrome = Some(value);
        }
        if let Some(value) = &other.link_fg {
            self.link_fg = Some(value.clone());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTheme {
    pub name: ThemeName,
    pub primary: String,
    pub secondary: String,
    pub success: String,
    pub error: String,
    pub warning: String,
    pub info: String,
    pub link: String,
    pub directory: String,
    pub foreground: String,
    pub background: String,
    pub muted: String,
    pub border: String,
    pub surface: String,
    pub surface_hover: String,
    pub ai_line: String,
    pub user_line: String,
    pub agent_toggle_header_bg: String,
    pub agent_toggle_expanded_bg: String,
    pub agent_focused_bg: String,
    pub agent_content_bg: String,
    pub input_fg: String,
    pub input_focused_fg: String,
    pub mode_fast_bg: String,
    pub mode_fast_text: String,
    pub mode_max_bg: String,
    pub mode_max_text: String,
    pub mode_plan_bg: String,
    pub mode_plan_text: String,
    pub image_card_border: String,
    pub markdown: Option<MarkdownThemeOverrides>,
    pub message_text_attributes: Option<i32>,
}

/// Partial theme used for custom colors and plugin overrides.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatThemeOverrides {
    pub name: Option<ThemeName>,
    pub primary: Option<String>,
    pub secondary: Option<String>,
    pub success: Option<String>,
    pub error: Option<String>,
    pub warning: Option<String>,
    pub info: Option<String>,
    pub link: Option<String>,
    pub directory: Option<String>,
    pub foreground: Option<String>,
    pub background: Option<String>,
    pub muted: Option<String>,
    pub border: Option<String>,
    pub surface: Option<String>,
    pub surface_hover: Option<String>,
    pub ai_line: Option<String>,
    pub user_line: Option<String>,
    pub agent_toggle_header_bg: Option<String>,
    pub agent_toggle_expanded_bg: Option<String>,
    pub agent_focused_bg: Option<String>,
    pub agent_content_bg: Option<String>,
    pub input_fg: Option<String>,
    pub input_focused_fg: Option<String>,
    pub mode_fast_bg: Option<String>,
    pub mode_fast_text: Option<String>,
    pub mode_max_bg: Option<String>,
    pub mode_max_text: Option<String>,
    pub mode_plan_bg: Option<String>,
    pub mode_plan_text: Option<String>,
    pub image_card_border: Option<String>,
    pub markdown: Option<MarkdownThemeOverrides>,
    pub message_text_attributes: Option<i32>,
}

impl ChatThemeOverrides {
    fn assign_to(&self, theme: &mut ChatTheme) {
        macro_rules! apply {
            ($($field:ident),* $(,)?) => {
                $(
                    if let Some(value) = &self.$field {
                        theme.$field = value.clone();
                    }
                )*
            };
        }
        apply!(
            primary,
            secondary,
            success,
            error,
            warning,
            info,
            link,
            directory,
            foreground,
            background,
            muted,
            border,
            surface,
            surface_hover,
            ai_line,
            user_line,
            agent_toggle_header_bg,
            agent_toggle_expanded_bg,
            agent_focused_bg,
            agent_content_bg,
            input_fg,
            input_focused_fg,
            mode_fast_bg,
            mode_fast_text,
            mode_max_bg,
            mode_max_text,
            mode_plan_bg,
            mode_plan_text,
            image_card_border,
        );
        if let Some(name) = self.name {
            theme.name = name;
        }
        if let Some(attributes) = self.message_text_attributes {
            theme.message_text_attributes = Some(attributes);
        }
        if let Some(markdown) = &self.markdown {
            let target = theme.markdown.get_or_insert_with(MarkdownThemeOverrides::default);
            target.merge_from(markdown);
        }
    }
}

/// Plugin interface for extending the theme system.
pub trait ThemePlugin: Send + Sync {
    fn name(&self) -> &str;
    fn apply(&self, theme: &ChatTheme, mode: ThemeName) -> ChatThemeOverrides;
}

#[derive(Default)]
pub struct ThemeConfig {
    pub custom_colors: Option<ChatThemeOverrides>,
    pub plugins: Vec<std::sync::Arc<dyn ThemePlugin>>,
}

fn default_fallback(mode: ThemeName) -> &'static str {
    match mode {
        ThemeName::Dark => "#ffffff",
        ThemeName::Light => "#000000",
    }
}

fn resolve_color(value: &str, fallback: &str) -> String {
    let normalized = value.trim().to_lowercase();
    if normalized == "default" || normalized.is_empty() {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

/// Resolve `'default'` and empty theme colors to real colors.
pub fn resolve_theme_colors(theme: &mut ChatTheme, mode: ThemeName) {
    let fallback = default_fallback(mode);
    theme.foreground = resolve_color(&theme.foreground, fallback);
    theme.muted = resolve_color(&theme.muted, fallback);
    theme.input_fg = resolve_color(&theme.input_fg, fallback);
    theme.input_focused_fg = resolve_color(&theme.input_focused_fg, fallback);
}

/// Build a complete theme by applying custom colors and plugins.
pub fn build_theme(
    base_theme: &ChatTheme,
    mode: ThemeName,
    custom_colors: Option<&ChatThemeOverrides>,
    plugins: &[std::sync::Arc<dyn ThemePlugin>],
) -> ChatTheme {
    let mut theme = base_theme.clone();
    if let Some(custom) = custom_colors {
        custom.assign_to(&mut theme);
    }
    for plugin in plugins {
        let overrides = plugin.apply(&theme, mode);
        overrides.assign_to(&mut theme);
    }
    resolve_theme_colors(&mut theme, mode);
    theme.name = mode;
    theme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_name_and_resolution() {
        assert_eq!(ThemeName::Dark.as_str(), "dark");
        assert_eq!(ThemeName::Dark.opposite(), ThemeName::Light);
        let mut overrides = MarkdownThemeOverrides::default();
        overrides.heading_fg.insert(1, "#fff".to_string());
        let mut target = MarkdownThemeOverrides::default();
        target.merge_from(&overrides);
        assert_eq!(target.heading_fg.get(&1).map(String::as_str), Some("#fff"));
    }
}
