//! Which skill versions are the "same offer" for an open card.
//! Ported from `common/src/ads/sponsored-skill-lineage.ts`.
//!
//! A card freezes the procedure hash it was offered with. When the rollout
//! moves its campaign to a later version of the same skill, the card stays
//! acceptable if the move is not a major bump and the contract (advertiser,
//! goal, outcomes: what is billed) is unchanged. The Accept then binds the
//! campaign's CURRENT text; a client that previewed the older text gets the
//! existing 409 `procedure_changed` and re-consents once.

use std::cmp::Ordering;

use serde_json::Value;

use crate::sponsored_skill::sha256_hex;
use crate::sponsored_skill_registry::{
    sponsored_skill_for_procedure_sha256, sponsored_skill_for_procedure_sha256_in,
};

fn js_utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn version_major(version: &str) -> f64 {
    let core = version.split('-').next().unwrap_or("");
    let first = core.split('.').next().unwrap_or("");
    js_number(first)
}

/// JavaScript `Number(text)` for the numeric prefixes accepted in versions.
fn js_number(text: &str) -> f64 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16)
            .map(|value| value as f64)
            .unwrap_or(f64::NAN);
    }
    if let Some(bin) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        return u64::from_str_radix(bin, 2)
            .map(|value| value as f64)
            .unwrap_or(f64::NAN);
    }
    if let Some(oct) = trimmed
        .strip_prefix("0o")
        .or_else(|| trimmed.strip_prefix("0O"))
    {
        return u64::from_str_radix(oct, 8)
            .map(|value| value as f64)
            .unwrap_or(f64::NAN);
    }
    match trimmed {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    trimmed.parse::<f64>().unwrap_or(f64::NAN)
}

fn string_list(skill: &Value, key: &str) -> Vec<String> {
    skill
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn same_list(a: &[String], b: &[String]) -> bool {
    let mut left = a.to_vec();
    let mut right = b.to_vec();
    left.sort_by(|x, y| js_utf16_cmp(x, y));
    right.sort_by(|x, y| js_utf16_cmp(x, y));
    serde_json::to_string(&left).ok() == serde_json::to_string(&right).ok()
}

fn string_field<'a>(skill: &'a Value, key: &str) -> Option<&'a str> {
    skill.get(key).and_then(Value::as_str)
}

/// Advertiser, goal and outcomes: what an Accept of this skill bills for.
pub fn same_skill_contract(a: &Value, b: &Value) -> bool {
    string_field(a, "advertiser") == string_field(b, "advertiser")
        && string_field(a, "goal") == string_field(b, "goal")
        && same_list(&string_list(a, "outcomes"), &string_list(b, "outcomes"))
}

/// True when `a` and `b` are both registered versions of one skill id with the
/// same major version and the same contract. Equal versions are trivially
/// true. The major is the version as numbered and reviewed in its PR, not a
/// recomputation by `requiredSkillBump`. The caller passes REGISTERED skills
/// only (a Lab version is never in a lineage).
pub fn same_skill_non_major(a: Option<&Value>, b: Option<&Value>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    let (Some(a_id), Some(b_id)) = (string_field(a, "id"), string_field(b, "id")) else {
        return false;
    };
    if a_id != b_id {
        return false;
    }
    let a_major = version_major(string_field(a, "version").unwrap_or(""));
    let b_major = version_major(string_field(b, "version").unwrap_or(""));
    if a_major != b_major {
        return false;
    }
    if !a_major.is_finite() {
        return false;
    }
    same_skill_contract(a, b)
}

/// The result of matching an offered procedure hash against the current text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredOfferProcedureMatch {
    Same,
    Lineage,
}

impl SponsoredOfferProcedureMatch {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Lineage => "lineage",
        }
    }
}

/// Whether an open card offered with `offered_procedure_sha256` (raw or
/// `sha256:`-tagged hex of the trimmed text) may be accepted against the
/// campaign's current `procedure`: the same bytes, or two registered versions
/// that are `same_skill_non_major`. `Same` when the hashes are equal,
/// `Lineage` when only the lineage holds, `None` otherwise.
pub fn sponsored_offer_procedure_match(
    offered_procedure_sha256: Option<&str>,
    procedure: &str,
) -> Option<SponsoredOfferProcedureMatch> {
    let offered = offered_procedure_sha256?;
    if offered.is_empty() {
        return None;
    }
    let offered = offered
        .strip_prefix("sha256:")
        .unwrap_or(offered)
        .to_lowercase();
    let current = sha256_hex(procedure.trim());
    if offered == current {
        return Some(SponsoredOfferProcedureMatch::Same);
    }
    let offered_skill = sponsored_skill_for_procedure_sha256(Some(&offered));
    let current_skill = sponsored_skill_for_procedure_sha256(Some(&current));
    if same_skill_non_major(offered_skill.as_ref(), current_skill.as_ref()) {
        Some(SponsoredOfferProcedureMatch::Lineage)
    } else {
        None
    }
}

/// The same check against an explicit skill list.
pub fn sponsored_offer_procedure_match_in(
    skills: &[Value],
    offered_procedure_sha256: Option<&str>,
    procedure: &str,
) -> Option<SponsoredOfferProcedureMatch> {
    let offered = offered_procedure_sha256?;
    if offered.is_empty() {
        return None;
    }
    let offered = offered
        .strip_prefix("sha256:")
        .unwrap_or(offered)
        .to_lowercase();
    let current = sha256_hex(procedure.trim());
    if offered == current {
        return Some(SponsoredOfferProcedureMatch::Same);
    }
    let offered_skill = sponsored_skill_for_procedure_sha256_in(skills, Some(&offered));
    let current_skill = sponsored_skill_for_procedure_sha256_in(skills, Some(&current));
    if same_skill_non_major(offered_skill.as_ref(), current_skill.as_ref()) {
        Some(SponsoredOfferProcedureMatch::Lineage)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sponsored_skill::render_sponsored_skill_procedure;
    use serde_json::json;

    fn skill_version(id: &str, version: &str, outcomes: &[&str]) -> Value {
        json!({
            "id": id,
            "version": version,
            "advertiser": "acme",
            "goal": "signup",
            "outcomes": outcomes,
        })
    }

    #[test]
    fn contract_compares_sorted_outcomes() {
        let a = skill_version("acme", "1.0.0", &["b", "a"]);
        let b = skill_version("acme", "1.1.0", &["a", "b"]);
        assert!(same_skill_contract(&a, &b));
        let c = skill_version("acme", "1.1.0", &["a"]);
        assert!(!same_skill_contract(&a, &c));
        let d = skill_version("acme", "1.1.0", &["a", "b"]);
        let mut d = d;
        d["goal"] = json!("other");
        assert!(!same_skill_contract(&a, &d));
    }

    #[test]
    fn non_major_requires_same_id_major_and_contract() {
        let a = skill_version("acme", "1.0.0", &["signup"]);
        let b = skill_version("acme", "1.4.2", &["signup"]);
        let c = skill_version("acme", "2.0.0", &["signup"]);
        let other = skill_version("other", "1.1.0", &["signup"]);
        assert!(same_skill_non_major(Some(&a), Some(&b)));
        assert!(!same_skill_non_major(Some(&a), Some(&c)));
        assert!(!same_skill_non_major(Some(&a), Some(&other)));
        assert!(!same_skill_non_major(Some(&a), None));
        let bad = skill_version("acme", "x.0.0", &["signup"]);
        assert!(!same_skill_non_major(Some(&bad), Some(&bad)));
        assert!(same_skill_non_major(Some(&a), Some(&a)));
    }

    #[test]
    fn offer_match_checks_hash_then_lineage() {
        assert_eq!(sponsored_offer_procedure_match(None, "text"), None);
        assert_eq!(sponsored_offer_procedure_match(Some(""), "text"), None);
        let hash = sha256_hex("text");
        assert_eq!(
            sponsored_offer_procedure_match(Some(&hash), "  text\n"),
            Some(SponsoredOfferProcedureMatch::Same)
        );
        let tagged = format!("sha256:{}", hash.to_uppercase());
        assert_eq!(
            sponsored_offer_procedure_match(Some(&tagged), "text"),
            Some(SponsoredOfferProcedureMatch::Same)
        );
        // With the public empty registry, a different hash has no lineage.
        let other = sha256_hex("other");
        assert_eq!(
            sponsored_offer_procedure_match(Some(&other), "text"),
            None
        );
    }

    #[test]
    fn explicit_registry_provides_lineage() {
        let older = json!({
            "id": "acme",
            "version": "1.0.0",
            "advertiser": "acme",
            "goal": "signup",
            "outcomes": ["signup"],
            "title": "Old",
            "summary": "Old summary",
            "instructions": "Do it.",
        });
        let newer = json!({
            "id": "acme",
            "version": "1.2.0",
            "advertiser": "acme",
            "goal": "signup",
            "outcomes": ["signup"],
            "title": "New",
            "summary": "New summary",
            "instructions": "Do it.",
        });
        let older_text = render_sponsored_skill_procedure(&older);
        let newer_text = render_sponsored_skill_procedure(&newer);
        let older_hash = sha256_hex(older_text.trim());
        let skills = vec![older, newer];
        assert_eq!(
            sponsored_offer_procedure_match_in(&skills, Some(&older_hash), &newer_text),
            Some(SponsoredOfferProcedureMatch::Lineage)
        );
    }
}
