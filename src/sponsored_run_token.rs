//! How long an off-Cloud sponsored run may report on itself.
//! Ported from `common/src/ads/sponsored-run-token.ts`.

/// Lifetime of a signed run token in milliseconds: 24 hours.
pub const SPONSORED_RUN_TOKEN_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// Reporting grace for observing a recorded PR after execution authority ends.
pub const SPONSORED_MERGE_REPORT_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
