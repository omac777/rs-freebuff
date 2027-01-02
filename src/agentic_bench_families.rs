//! Each bench pool entry's language family.
//! Ported from `common/src/ads/agentic-bench-families.ts`.

use std::collections::BTreeMap;

/// The family a language belongs to for "at least one pass per family".
pub fn bench_language_family(language: &str) -> &'static str {
    match language {
        "python" | "polyglot" => "python",
        "typescript" | "javascript" => "node",
        _ => "other",
    }
}

/// Map each pool entry key to its language family.
pub fn bench_language_families(pool: &[(String, String)]) -> BTreeMap<String, String> {
    pool.iter()
        .map(|(key, language)| (key.clone(), bench_language_family(language).to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_map_to_families() {
        let families = bench_language_families(&[
            ("a".to_string(), "typescript".to_string()),
            ("b".to_string(), "python".to_string()),
            ("c".to_string(), "go".to_string()),
        ]);
        assert_eq!(families.get("a").map(String::as_str), Some("node"));
        assert_eq!(families.get("b").map(String::as_str), Some("python"));
        assert_eq!(families.get("c").map(String::as_str), Some("other"));
    }
}
