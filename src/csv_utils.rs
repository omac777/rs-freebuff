//! CSV formatting that bends spreadsheet formula parsing.
//! Ported from `common/src/util/csv.ts`.

fn value_to_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn looks_like_formula(text: &str) -> bool {
    let trimmed = text.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    matches!(
        trimmed.chars().next(),
        Some('=' | '+' | '-' | '@')
    )
}

pub fn csv_cell(value: &serde_json::Value) -> String {
    let text = value_to_text(value);
    let safe = if looks_like_formula(&text) {
        format!("'{text}")
    } else {
        text
    };
    if safe.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

pub fn csv_row(values: &[serde_json::Value]) -> String {
    values
        .iter()
        .map(csv_cell)
        .collect::<Vec<_>>()
        .join(",")
}
