//! Free-text sponsored procedures are retired.
//! Ported from `common/src/ads/sponsored-procedure-retirement.ts`.
//!
//! Every procedure that serves is a rendered sponsored skill. A free-text
//! procedure is never offered, never accepted, and never saved as NEW text.

use crate::sponsored_skill::sponsored_skill_directive;

/// The refusal an authoring path answers for free text. Advertiser-facing.
pub const SPONSORED_PROCEDURE_NOT_SKILL_ERROR: &str =
    "Agent instructions must be a Freebuff skill; free-text instructions are no longer accepted. Leave the instructions empty and submit the campaign for review: Freebuff builds a skill from your goal, website and intent criteria, and the campaign serves once that skill is approved.";

/// The refusal for text that names a skill no store renders to exactly it.
pub const SPONSORED_PROCEDURE_UNKNOWN_SKILL_ERROR: &str =
    "These agent instructions name a skill Freebuff cannot find, or were edited after the skill rendered them. Paste the skill’s exact rendered text, or leave the instructions empty so Freebuff builds one.";

/// Whether a procedure text names a skill on its first line.
pub fn sponsored_procedure_names_skill(procedure: Option<&str>) -> bool {
    sponsored_skill_directive(procedure).is_some()
}

/// The authoring rule, given what is stored now: null (no procedure) is always
/// fine, and so is keeping the current text byte for byte; NEW text must name
/// a skill. Returns the refusal, or None.
pub fn sponsored_procedure_free_text_error(
    next: Option<&str>,
    current: Option<&str>,
) -> Option<&'static str> {
    let next = next?;
    if sponsored_procedure_names_skill(Some(next)) {
        return None;
    }
    if let Some(current) = current
        && next == current
    {
        return None;
    }
    Some(SPONSORED_PROCEDURE_NOT_SKILL_ERROR)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: &str = "Add greptile.json to the repo root.";

    #[test]
    fn names_skill_only_for_directive_text() {
        let skill_text = "skill: acme@1.0.0 sha256:abc\nDo the thing";
        assert!(sponsored_procedure_names_skill(Some(skill_text)));
        assert!(!sponsored_procedure_names_skill(Some(FREE)));
        assert!(!sponsored_procedure_names_skill(None));
        assert!(!sponsored_procedure_names_skill(Some("skill: not a directive")));
    }

    #[test]
    fn new_free_text_is_refused_but_unchanged_text_is_kept() {
        let skill_text = "skill: acme@1.0.0 sha256:abc\nDo the thing";
        assert_eq!(
            sponsored_procedure_free_text_error(Some(FREE), None),
            Some(SPONSORED_PROCEDURE_NOT_SKILL_ERROR)
        );
        assert_eq!(
            sponsored_procedure_free_text_error(Some(FREE), Some(skill_text)),
            Some(SPONSORED_PROCEDURE_NOT_SKILL_ERROR)
        );
        assert_eq!(
            sponsored_procedure_free_text_error(Some("Add greptile.json. More."), Some(FREE)),
            Some(SPONSORED_PROCEDURE_NOT_SKILL_ERROR)
        );
        assert_eq!(sponsored_procedure_free_text_error(None, Some(FREE)), None);
        assert_eq!(
            sponsored_procedure_free_text_error(Some(skill_text), Some(FREE)),
            None
        );
        assert_eq!(
            sponsored_procedure_free_text_error(Some(FREE), Some(FREE)),
            None
        );
    }
}
