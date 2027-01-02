//! Public stand-in for the private bench receipts: they name advertisers'
//! skill versions, which are not published.
//! Ported from `common/src/ads/sponsored-skills/receipts.ts`.

use serde_json::Value;

/// The public export's stand-in for the private bench receipts.
pub const SPONSORED_SKILL_BENCH_RECEIPTS: &[Value] = &[];

/// A skill's bench receipt, or `None`: the public export has none.
pub fn sponsored_skill_bench_receipt(
    _skill: &Value,
    _receipts: &[Value],
) -> Option<Value> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_receipts_are_empty() {
        assert!(SPONSORED_SKILL_BENCH_RECEIPTS.is_empty());
        assert!(sponsored_skill_bench_receipt(&serde_json::json!({}), SPONSORED_SKILL_BENCH_RECEIPTS).is_none());
    }
}
