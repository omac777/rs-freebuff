//! The agentic pool's wire contract.
//! Ported from `common/src/ads/agentic-pool.ts`.

/// The placement a pool-served agentic impression is recorded under.
pub const AGENTIC_POOL_PLACEMENT_ID: &str = "Desktop-Agentic";

/// `agenticPoolVersion` on an `/api/ads` request.
pub const AGENTIC_POOL_CLIENT_VERSION: i64 = 1;

/// 2026-12-31T02:31:56Z in milliseconds.
const AGENTIC_PRICE_INCREASE_AT_MS: i64 = 1_798_156_316_000;

/// Evaluate at campaign creation, since a server can run across the change.
pub fn default_agentic_cpc_cents(now_ms: Option<i64>) -> i64 {
    let now = now_ms.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(0)
    });
    if now < AGENTIC_PRICE_INCREASE_AT_MS {
        450
    } else {
        600
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpc_increases_after_cutoff() {
        assert_eq!(default_agentic_cpc_cents(Some(0)), 450);
        assert_eq!(
            default_agentic_cpc_cents(Some(AGENTIC_PRICE_INCREASE_AT_MS - 1)),
            450
        );
        assert_eq!(
            default_agentic_cpc_cents(Some(AGENTIC_PRICE_INCREASE_AT_MS)),
            600
        );
    }
}
