//! Freebucks display helpers and daily-pool shown figures.
//!
//! Port of `common/src/util/freebucks-open-hours.ts`,
//! `common/src/util/freebucks-reset.ts`, and `cli/src/utils/freebucks.ts`.

use crate::freebuff_hours::{
    format_hours, format_hours_with_unit, freebuff_model_multiplier_label, hours_clock_usage,
};
use crate::freebuff_session_pools::{
    compare_by_freebucks_price, FreebuffFreebucksInfo, FreebuffFreebucksWindow,
};

pub const FREEBUCKS_RESET_POLICY_COPY: &str =
    "Daily hours refill at midnight in your local timezone. When making the one-time switch from Pacific time, your first refill may arrive earlier. Later timezone changes keep your scheduled refill and may delay the following one. Follow the displayed reset time.";
pub const FREEBUCKS_REFILL_PENDING_LABEL: &str = "Updating balance…";
pub const FREEBUCKS_SHARED_DEVICE_NOTE: &str =
    "The accounts on this device share one daily allowance.";

fn parse_instant_ms(value: &str) -> Option<i64> {
    let parsed =
        time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()?;
    Some(parsed.unix_timestamp() * 1000 + i64::from(parsed.millisecond()))
}

fn unshown_share(
    hour: &crate::freebuff_session_pools::FreebuffFreebucksOpenHour,
    now_ms: i64,
) -> f64 {
    let Some(starts_at) = parse_instant_ms(&hour.starts_at) else {
        return 0.0;
    };
    let Some(ends_at) = parse_instant_ms(&hour.ends_at) else {
        return 0.0;
    };
    if ends_at <= starts_at || hour.amount <= 0.0 || !hour.amount.is_finite() {
        return 0.0;
    }
    let left = ((ends_at - now_ms) as f64 / (ends_at - starts_at) as f64).clamp(0.0, 1.0);
    hour.amount * left
}

pub struct FreebucksDailyShown {
    pub limit: f64,
    pub spent: f64,
    pub remaining: f64,
    pub draining: bool,
}

pub fn freebucks_daily_shown(daily: &FreebuffFreebucksWindow, now_ms: i64) -> FreebucksDailyShown {
    let reset_at = parse_instant_ms(&daily.reset_at);
    let unshown = match &daily.open_hours {
        Some(open_hours) if !reset_at.is_some_and(|reset| reset <= now_ms) => open_hours
            .iter()
            .map(|hour| unshown_share(hour, now_ms))
            .sum(),
        _ => 0.0,
    };
    let reserved = unshown.min(daily.spent.max(0.0));
    if reserved <= 0.0 {
        return FreebucksDailyShown {
            limit: daily.limit,
            spent: daily.spent,
            remaining: daily.remaining,
            draining: false,
        };
    }
    let spent = daily.spent - reserved;
    FreebucksDailyShown {
        limit: daily.limit,
        spent,
        remaining: (daily.limit - spent).max(0.0),
        draining: true,
    }
}

pub fn freebucks_drain_ends_at(daily: &FreebuffFreebucksWindow, now_ms: i64) -> Option<i64> {
    let reset_at = parse_instant_ms(&daily.reset_at);
    let mut ends_at: Option<i64> = None;
    for hour in daily.open_hours.as_deref().unwrap_or(&[]) {
        if unshown_share(hour, now_ms) <= 0.0 {
            continue;
        }
        let Some(end) = parse_instant_ms(&hour.ends_at) else {
            continue;
        };
        ends_at = Some(match ends_at {
            Some(current) => current.max(end),
            None => end,
        });
    }
    let ends_at = ends_at?;
    if reset_at.is_some_and(|reset| reset <= now_ms) {
        return None;
    }
    Some(match reset_at {
        Some(reset) => ends_at.min(reset),
        None => ends_at,
    })
}

pub fn freebucks_refill_pending(reset_at: &str, now_ms: i64) -> bool {
    parse_instant_ms(reset_at).is_some_and(|reset| reset <= now_ms)
}

pub fn freebucks_reset_copy(daily: &FreebuffFreebucksWindow, now_ms: i64) -> String {
    if freebucks_refill_pending(&daily.reset_at, now_ms) {
        return "The daily refill is due. This is the last confirmed balance; an updated balance will appear shortly.".to_string();
    }
    let Some(reset) = parse_instant_ms(&daily.reset_at) else {
        return "Check your daily reset countdown.".to_string();
    };
    let datetime = time::OffsetDateTime::from_unix_timestamp(reset.div_euclid(1000))
        .unwrap_or(time::OffsetDateTime::UNIX_EPOCH)
        .to_offset(time::UtcOffset::UTC);
    let month = match datetime.month() {
        time::Month::January => "Jan",
        time::Month::February => "Feb",
        time::Month::March => "Mar",
        time::Month::April => "Apr",
        time::Month::May => "May",
        time::Month::June => "Jun",
        time::Month::July => "Jul",
        time::Month::August => "Aug",
        time::Month::September => "Sep",
        time::Month::October => "Oct",
        time::Month::November => "Nov",
        time::Month::December => "Dec",
    };
    let hour12 = match datetime.hour() % 12 {
        0 => 12,
        hour => hour,
    };
    let at = format!(
        "{month} {}, {hour12}:{:02} {}",
        datetime.day(),
        datetime.minute(),
        if datetime.hour() < 12 { "AM" } else { "PM" }
    );
    let zone = daily
        .reset_time_zone
        .as_deref()
        .map(|zone| format!(" Reset timezone: {}.", zone.replace('_', " ")))
        .unwrap_or_default();
    format!("Next refill: {at} (your device time).{zone}")
}

pub fn freebucks_daily_figure(daily: &FreebuffFreebucksWindow, now_ms: Option<i64>) -> String {
    let shown = match now_ms {
        Some(now_ms) => freebucks_daily_shown(daily, now_ms),
        None => FreebucksDailyShown {
            limit: daily.limit,
            spent: daily.spent,
            remaining: daily.remaining,
            draining: false,
        },
    };
    let clock = hours_clock_usage(shown.limit, shown.remaining);
    format!("{}/{}", clock.left, clock.limit)
}

pub fn freebucks_header_line(info: &FreebuffFreebucksInfo, now_ms: Option<i64>) -> String {
    let mut parts = vec![format!(
        "{} hours daily",
        freebucks_daily_figure(&info.daily, now_ms)
    )];
    if let Some(now_ms) = now_ms {
        parts.push(if freebucks_refill_pending(&info.daily.reset_at, now_ms) {
            FREEBUCKS_REFILL_PENDING_LABEL.to_string()
        } else {
            format!(
                "resets in {}",
                freebucks_reset_countdown(&info.daily.reset_at, now_ms)
            )
        });
    }
    if format_hours(info.wallet.balance) != "0" {
        parts.push(format!(
            "{} in wallet",
            format_hours_with_unit(info.wallet.balance)
        ));
    }
    parts.join(" · ")
}

pub fn format_allowance_usd(usd: f64) -> String {
    let safe = usd.max(0.0);
    if safe >= 10.0 {
        return format!("${}", (safe + 0.5).floor() as i64);
    }
    if safe >= 1.0 {
        let one = format!("{safe:.1}");
        return format!("${}", one.strip_suffix(".0").unwrap_or(&one));
    }
    format!("${safe:.2}")
}

pub fn freebucks_price_text(price: f64) -> String {
    freebuff_model_multiplier_label(Some(price)).unwrap_or_else(|| {
        if price <= 0.0 {
            "Free".to_string()
        } else {
            "1x".to_string()
        }
    })
}

pub fn freebucks_reset_countdown(reset_at: &str, now_ms: i64) -> String {
    let Some(reset) = parse_instant_ms(reset_at) else {
        return "now".to_string();
    };
    let remaining_ms = reset - now_ms;
    if remaining_ms <= 0 {
        return "now".to_string();
    }
    let total_minutes = ((remaining_ms as f64) / 60_000.0).ceil() as i64;
    let days = total_minutes / (24 * 60);
    let hours = (total_minutes % (24 * 60)) / 60;
    let minutes = total_minutes % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

pub fn freebucks_refund_line(last_refund: Option<f64>, refund_pending: bool) -> Option<String> {
    if refund_pending {
        return Some("Refund settling: an unused session comes back in full; a used one returns half its price less what it used, up to 2 hours a day.".to_string());
    }
    let last_refund = last_refund?;
    if last_refund <= 0.0 {
        return Some("No hours returned: a used session returns half its price less what it used, up to 2 hours a day, and a refund never refills a daily allowance already used up. Refunds are whole hours of balance, never unused time.".to_string());
    }
    Some(format!(
        "{} of balance returned: what the session did not cost, not the time left on it.",
        format_hours_with_unit(last_refund)
    ))
}

/// Picker rows sorted cheapest first, only for metered accounts.
pub fn sort_models_by_price<T: Clone>(
    models: &[T],
    freebucks: Option<&FreebuffFreebucksInfo>,
    key: impl Fn(&T) -> (String, String),
) -> Vec<T> {
    let Some(freebucks) = freebucks else {
        return models.to_vec();
    };
    let keyed: Vec<(T, String, String)> = models
        .iter()
        .map(|model| {
            let (id, name) = key(model);
            (model.clone(), id, name)
        })
        .collect();
    let mut sorted = keyed;
    sorted.sort_by(|a, b| compare_by_freebucks_price(freebucks, (&a.1, &a.2), (&b.1, &b.2)));
    sorted.into_iter().map(|(model, _, _)| model).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::freebuff_session_pools::FreebuffFreebucksOpenHour;

    fn window() -> FreebuffFreebucksWindow {
        FreebuffFreebucksWindow {
            limit: 100.0,
            spent: 30.0,
            remaining: 70.0,
            reset_at: "2026-09-05T08:00:00Z".into(),
            ..Default::default()
        }
    }

    #[test]
    fn shown_spreads_running_hour() {
        let mut daily = window();
        daily.open_hours = Some(vec![FreebuffFreebucksOpenHour {
            amount: 15.0,
            starts_at: "2026-09-05T05:00:00Z".into(),
            ends_at: "2026-09-05T06:00:00Z".into(),
        }]);
        let now = parse_instant_ms("2026-09-05T05:30:00Z").unwrap();
        let shown = freebucks_daily_shown(&daily, now);
        assert!(shown.draining);
        assert!((shown.spent - 22.5).abs() < 1e-9);
        assert_eq!(
            freebucks_drain_ends_at(&daily, now),
            parse_instant_ms("2026-09-05T06:00:00Z")
        );
    }

    #[test]
    fn countdown_and_text_helpers() {
        let reset = "2026-09-05T08:00:00Z";
        let now = parse_instant_ms("2026-09-05T03:48:00Z").unwrap();
        assert_eq!(freebucks_reset_countdown(reset, now), "4h 12m");
        let near = parse_instant_ms("2026-09-05T07:30:00Z").unwrap();
        assert_eq!(freebucks_reset_countdown(reset, near), "30m");
        assert_eq!(format_allowance_usd(25.0), "$25");
        assert_eq!(format_allowance_usd(4.2), "$4.2");
        assert_eq!(format_allowance_usd(0.4), "$0.40");
        assert_eq!(freebucks_price_text(0.0), "Free");
        assert_eq!(freebucks_price_text(10.0), "2x");
        assert!(freebucks_refund_line(Some(0.0), false)
            .unwrap()
            .starts_with("No hours returned"));
        assert_eq!(
            freebucks_refund_line(Some(10.0), false).unwrap(),
            "2 hours of balance returned: what the session did not cost, not the time left on it."
        );
    }
}
