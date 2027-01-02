//! When a drawn ad must come off the screen, on every client.
//! Ported from `common/src/ads/ad-expiry.ts`.

/// The rotation interval used when a client has no policy, or the ad does not
/// rotate.
pub const AD_EXPIRY_DEFAULT_ROTATION_MS: u64 = 180_000;

/// How often a client checks whether a drawn ad has expired.
pub const AD_EXPIRY_CHECK_MS: u64 = 15_000;

fn rotation(rotation_ms: Option<f64>) -> f64 {
    match rotation_ms {
        Some(value) if value.is_finite() && value > 0.0 => value,
        _ => AD_EXPIRY_DEFAULT_ROTATION_MS as f64,
    }
}

/// The hard cap on one ad's time on screen.
pub fn ad_max_shown_ms(rotation_ms: Option<f64>) -> f64 {
    2.0 * rotation(rotation_ms)
}

/// Shown at least this long, an ad comes off as soon as the person is away.
pub fn ad_away_expiry_ms(rotation_ms: Option<f64>) -> f64 {
    rotation(rotation_ms)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdExpiryLimits {
    pub max_shown_ms: f64,
    pub away_expiry_ms: f64,
}

/// Both limits for a rotation interval (the arm's `rotationMs`, or the default).
pub fn ad_expiry_limits(rotation_ms: Option<f64>) -> AdExpiryLimits {
    AdExpiryLimits {
        max_shown_ms: ad_max_shown_ms(rotation_ms),
        away_expiry_ms: ad_away_expiry_ms(rotation_ms),
    }
}

/// Whether an ad first drawn at `shown_at` must come off now.
pub fn ad_expired(shown_at: Option<f64>, now: f64, away: bool, limits: Option<AdExpiryLimits>) -> bool {
    let Some(shown_at) = shown_at.filter(|value| value.is_finite()) else {
        return false;
    };
    let limits = limits.unwrap_or_else(|| ad_expiry_limits(None));
    let shown = now - shown_at;
    if shown >= limits.max_shown_ms {
        return true;
    }
    away && shown >= limits.away_expiry_ms
}

/// Milliseconds until the ad expires if the person stays as they are now.
/// `None` when the ad was not drawn yet; `0` means expired.
pub fn ad_expires_in_ms(
    shown_at: Option<f64>,
    now: f64,
    away: bool,
    limits: Option<AdExpiryLimits>,
) -> Option<f64> {
    let shown_at = shown_at.filter(|value| value.is_finite())?;
    let limits = limits.unwrap_or_else(|| ad_expiry_limits(None));
    let until = (if away {
        limits.away_expiry_ms
    } else {
        limits.max_shown_ms
    }) - (now - shown_at);
    Some(until.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_follow_rotation() {
        assert_eq!(ad_max_shown_ms(None), 360_000.0);
        assert_eq!(ad_away_expiry_ms(Some(60_000.0)), 60_000.0);
        assert_eq!(ad_expiry_limits(Some(0.0)).max_shown_ms, 360_000.0);
        assert_eq!(ad_expiry_check_ms(), 15_000);
    }

    #[test]
    fn expiry_rules() {
        assert!(!ad_expired(None, 1_000_000.0, true, None));
        assert!(ad_expired(Some(0.0), 360_000.0, false, None));
        assert!(!ad_expired(Some(0.0), 180_000.0, false, None));
        assert!(ad_expired(Some(0.0), 180_000.0, true, None));
        assert_eq!(ad_expires_in_ms(Some(0.0), 100_000.0, false, None), Some(260_000.0));
        assert_eq!(ad_expires_in_ms(Some(0.0), 400_000.0, false, None), Some(0.0));
    }

    fn ad_expiry_check_ms() -> u64 {
        AD_EXPIRY_CHECK_MS
    }
}
