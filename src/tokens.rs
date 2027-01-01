//! Token totals and display formatting.
//! Ported from `common/src/util/tokens.ts`.

fn group_thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    let len = digits.len();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (len - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn total_tokens(input_tokens: f64, output_tokens: f64) -> f64 {
    input_tokens + output_tokens
}

pub fn fresh_input_tokens(input_tokens: f64, cache_read_tokens: f64) -> f64 {
    (input_tokens - cache_read_tokens).max(0.0)
}

pub fn format_tokens(value: f64) -> String {
    if !value.is_finite() || value <= 0.0 {
        return "0".to_string();
    }
    if value < 10_000.0 {
        return group_thousands(value.round().max(0.0) as u64);
    }
    if value < 1_000_000.0 {
        return format!("{:.1}K", value / 1_000.0);
    }
    if value < 1_000_000_000.0 {
        return format!("{:.1}M", value / 1_000_000.0);
    }
    if value < 1_000_000_000_000.0 {
        return format!("{:.2}B", value / 1_000_000_000.0);
    }
    format!("{:.2}T", value / 1_000_000_000_000.0)
}
