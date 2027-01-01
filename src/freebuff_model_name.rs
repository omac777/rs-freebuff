//! Picker model display names.
//! Ported from `common/src/util/freebuff-model-name.ts`.

use std::sync::OnceLock;

use regex::Regex;

fn gpt_space_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bGPT\s+(\d)").expect("valid GPT regex"))
}

fn gpt_suffix_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r" \((ChatGPT|Codex)\)$").expect("valid suffix regex"))
}

fn gpt_lead_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^gpt[-_ ]?\d").expect("valid GPT lead regex"))
}

pub fn format_picker_model_name(name: &str) -> String {
    let replaced = name.trim().replace(['-', '_', '‐', '‑', '–'], " ");
    let escaped = gpt_space_regex().replace_all(&replaced, "GPT-$1").into_owned();
    let collapsed = escaped.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .split(' ')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn provider_model_name(name: &str) -> String {
    let label = gpt_suffix_regex().replace(name, "").into_owned();
    if gpt_lead_regex().is_match(&label) {
        format_picker_model_name(&label)
    } else {
        label
    }
}
