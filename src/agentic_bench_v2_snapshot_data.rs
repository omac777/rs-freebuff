//! The committed fit-file snapshots of every bench-v2 pool entry.
//! Ported from `common/src/ads/agentic-bench-v2-snapshot-data.ts`.

use std::sync::LazyLock;

use crate::agentic_bench_snapshot::{BenchSnapshot, BenchSnapshots};

pub static BENCH_V2_SNAPSHOTS: LazyLock<BenchSnapshots> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/agentic-bench-v2-snapshots.json"))
        .expect("bench-v2 snapshots JSON valid")
});

pub fn bench_v2_snapshot(key: &str) -> &'static BenchSnapshot {
    BENCH_V2_SNAPSHOTS
        .entries
        .get(&key.to_lowercase())
        .unwrap_or_else(|| panic!("No bench-v2 snapshot for {key}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_load_for_pool_keys() {
        assert_eq!(BENCH_V2_SNAPSHOTS.version, "bench-v2");
        let snapshot = bench_v2_snapshot("ixartz/Next-js-Boilerplate");
        assert!(!snapshot.files.is_empty());
        assert!(bench_v2_snapshot("fixture/windows-node")
            .files
            .contains_key("package.json"));
    }
}
