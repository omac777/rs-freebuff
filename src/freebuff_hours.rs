//! Hours display helpers for Freebucks values.
//!
//! Port of `common/src/util/freebuff-hours.ts`.

pub const FREEBUCKS_PER_HOUR: f64 = 5.0;
pub const HOURS_LABEL: &str = "Hours";
pub const HOURS_RELABEL_NOTE: &str =
    "A 1x model uses one hour of your balance per session hour. A 3x model uses three.";
pub const FREEBUCKS_SHARED_DEVICE_NOTE: &str =
    "The accounts on this device share one daily allowance.";
pub const FREEBUFF_HOURS_USED_UP: &str = "Today’s hours are used up";

pub fn group_thousands(whole: i64) -> String {
    let digits = whole.unsigned_abs().to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if whole < 0 {
        format!("-{out}")
    } else {
        out
    }
}

fn format_one_decimal(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    let whole = rounded.trunc() as i64;
    let tenth = ((rounded - rounded.trunc()).abs() * 10.0).round() as i64;
    if tenth == 0 {
        group_thousands(whole)
    } else {
        format!("{}.{tenth}", group_thousands(whole))
    }
}

pub fn freebucks_to_hours(freebucks: f64) -> f64 {
    freebucks / FREEBUCKS_PER_HOUR
}

pub fn format_hours(freebucks: f64) -> String {
    let hours = ((freebucks.max(0.0) / FREEBUCKS_PER_HOUR) + 1e-9).floor();
    group_thousands(hours as i64)
}

pub fn format_hours_with_unit(freebucks: f64) -> String {
    let text = format_hours(freebucks);
    format!("{text} {}", if text == "1" { "hour" } else { "hours" })
}

pub fn format_hours_short(freebucks: f64) -> String {
    let text = format_hours(freebucks);
    format!("{text} {}", if text == "1" { "hr" } else { "hrs" })
}

pub fn freebucks_to_minutes(freebucks: f64) -> i64 {
    if !freebucks.is_finite() {
        return 0;
    }
    ((freebucks.max(0.0) * 60.0) / FREEBUCKS_PER_HOUR + 1e-9).floor() as i64
}

pub fn format_minutes_clock(minutes: i64) -> String {
    let whole = minutes.max(0);
    format!(
        "{}:{:02}",
        group_thousands(whole / 60),
        whole % 60
    )
}

pub fn format_hours_clock(freebucks: f64) -> String {
    format_minutes_clock(freebucks_to_minutes(freebucks))
}

pub struct HoursClockUsage {
    pub left: String,
    pub used: String,
    pub limit: String,
}

pub fn hours_clock_usage(limit_freebucks: f64, remaining_freebucks: f64) -> HoursClockUsage {
    let limit = freebucks_to_minutes(limit_freebucks);
    let left = limit.min(freebucks_to_minutes(remaining_freebucks));
    HoursClockUsage {
        left: format_minutes_clock(left),
        used: format_minutes_clock(limit - left),
        limit: format_minutes_clock(limit),
    }
}

pub fn freebuff_price_hours_label(price_freebucks: Option<f64>) -> Option<String> {
    let price = price_freebucks?;
    if !price.is_finite() || price <= 0.0 {
        return None;
    }
    let hours = (price / FREEBUCKS_PER_HOUR * 10.0).round() / 10.0;
    let text = format_one_decimal(hours);
    Some(format!("{text} {}", if hours == 1.0 { "hr" } else { "hrs" }))
}

pub fn freebuff_model_multiplier_label(price_freebucks: Option<f64>) -> Option<String> {
    let price = price_freebucks?;
    if !price.is_finite() || price <= 0.0 {
        return None;
    }
    let multiplier = (price / FREEBUCKS_PER_HOUR * 10.0).round() / 10.0;
    Some(format!("{}x", format_one_decimal(multiplier)))
}

pub fn freebuff_sessions_left_label(
    balance: Option<f64>,
    price_freebucks: Option<f64>,
) -> Option<String> {
    let balance = balance?;
    let price = price_freebucks?;
    if !balance.is_finite() || price <= 0.0 || !price.is_finite() {
        return None;
    }
    let sessions = (balance.max(0.0) / price + 1e-9).floor() as i64;
    Some(format!(
        "{} one-hour {} left",
        group_thousands(sessions),
        if sessions == 1 { "session" } else { "sessions" }
    ))
}

pub fn freebuff_multiplier_text(price_freebucks: f64) -> String {
    freebuff_model_multiplier_label(Some(price_freebucks)).unwrap_or_else(|| {
        if price_freebucks > 0.0 {
            "1x".to_string()
        } else {
            "free".to_string()
        }
    })
}

pub struct FreebucksShortfallParams {
    pub price: f64,
    pub balance: f64,
    pub model_name: Option<String>,
    pub shared_device: bool,
    pub model_picker_hidden: bool,
    pub usage: bool,
}

pub struct FreebucksShortfallResult {
    pub line: String,
    pub cheaper_model_fits: bool,
}

pub fn freebucks_shortfall_line(params: FreebucksShortfallParams) -> FreebucksShortfallResult {
    let model = params.model_name.as_deref().unwrap_or("this model");
    let cheaper_model_fits = params.balance >= FREEBUCKS_PER_HOUR;
    let pick = if params.usage {
        "another model"
    } else {
        "a model with a lower multiplier"
    };
    let suggestion = if cheaper_model_fits && !params.model_picker_hidden {
        format!(" Pick {pick} to keep going.")
    } else {
        String::new()
    };
    if params.shared_device {
        return FreebucksShortfallResult {
            line: format!(
                "The accounts on this device share one daily allowance, and what's left today doesn't cover {} of {model}.{suggestion}",
                if params.usage { "a session" } else { "an hour" }
            ),
            cheaper_model_fits,
        };
    }
    if params.usage {
        return FreebucksShortfallResult {
            line: format!("Today's usage doesn't cover a session of {model}.{suggestion}"),
            cheaper_model_fits,
        };
    }
    let left = if cheaper_model_fits {
        format!("{} left", format_hours_with_unit(params.balance))
    } else {
        "less than an hour left".to_string()
    };
    FreebucksShortfallResult {
        line: format!(
            "An hour of {model} uses {}, and you have {left}.{suggestion}",
            format_hours_with_unit(params.price)
        ),
        cheaper_model_fits,
    }
}

pub fn is_freebuff_hours_used_up(message: Option<&str>) -> bool {
    message.is_some_and(|message| message.starts_with(FREEBUFF_HOURS_USED_UP))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_hours_and_clocks() {
        assert_eq!(format_hours(12_345.0), "2,469");
        assert_eq!(format_hours_with_unit(5.0), "1 hour");
        assert_eq!(format_hours_with_unit(25.0), "5 hours");
        assert_eq!(format_hours_short(10.0), "2 hrs");
        assert_eq!(format_minutes_clock(160), "2:40");
        assert_eq!(format_minutes_clock(75_000), "1,250:00");
        assert_eq!(format_hours_clock(13.333), "2:40");
        let usage = hours_clock_usage(25.0, 13.333);
        assert_eq!(usage.limit, "5:00");
        assert_eq!(usage.left, "2:40");
        assert_eq!(usage.used, "2:20");
    }

    #[test]
    fn labels_and_shortfall_lines() {
        assert_eq!(
            freebuff_price_hours_label(Some(15.0)).as_deref(),
            Some("3 hrs")
        );
        assert_eq!(
            freebuff_price_hours_label(Some(5.0)).as_deref(),
            Some("1 hr")
        );
        assert_eq!(freebuff_price_hours_label(Some(0.0)), None);
        assert_eq!(
            freebuff_model_multiplier_label(Some(10.0)).as_deref(),
            Some("2x")
        );
        assert_eq!(
            freebuff_sessions_left_label(Some(15.0), Some(5.0)).as_deref(),
            Some("3 one-hour sessions left")
        );
        assert_eq!(freebuff_multiplier_text(0.0), "free");
        let line = freebucks_shortfall_line(FreebucksShortfallParams {
            price: 15.0,
            balance: 5.0,
            model_name: Some("Strong".into()),
            shared_device: false,
            model_picker_hidden: false,
            usage: false,
        });
        assert!(line.cheaper_model_fits);
        assert_eq!(
            line.line,
            "An hour of Strong uses 3 hours, and you have 1 hour left. Pick a model with a lower multiplier to keep going."
        );
        assert!(is_freebuff_hours_used_up(Some(&format!(
            "{FREEBUFF_HOURS_USED_UP} — later"
        ))));
    }
}
