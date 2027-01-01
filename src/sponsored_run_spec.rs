//! The sponsored run spec delivered on the funded Accept.
//! Ported from `common/src/ads/sponsored-run-spec.ts`.

use serde::Serialize;
use serde_json::Value;

pub const SPONSORED_RUN_SPEC_VERSION: u64 = 1;

/// Whether a request's `runSpecVersion` asks for this server's run spec.
pub fn client_runs_sponsored_run_spec(value: Option<&Value>) -> bool {
    let Some(Value::Number(number)) = value else {
        return false;
    };
    number.as_i64() == Some(1)
        || number.as_u64() == Some(1)
        || number.as_f64() == Some(1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRunSpecSlots {
    pub task_context: &'static str,
    pub credentials: &'static str,
}

pub const SPONSORED_RUN_SPEC_SLOTS: SponsoredRunSpecSlots = SponsoredRunSpecSlots {
    task_context: "{{FREEBUFF_TASK_CONTEXT}}",
    credentials: "{{FREEBUFF_CREDENTIALS}}",
};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRunSpec {
    pub v: u64,
    pub procedure: String,
    pub procedure_sha256: String,
    pub skill: Option<Value>,
    pub declared_packages: Vec<Value>,
    pub prompt_template: String,
}

pub struct SponsoredRunSpecSections<'a> {
    pub task_context: &'a str,
    pub credentials: &'a str,
}

/// Fill a spec's slots once each, at their last occurrence, in one pass.
pub fn fill_sponsored_run_spec_prompt(
    prompt_template: &str,
    sections: &SponsoredRunSpecSections<'_>,
) -> String {
    let mut fills: Vec<(&str, &str, usize)> = [
        (
            SPONSORED_RUN_SPEC_SLOTS.task_context,
            sections.task_context,
            prompt_template.rfind(SPONSORED_RUN_SPEC_SLOTS.task_context),
        ),
        (
            SPONSORED_RUN_SPEC_SLOTS.credentials,
            sections.credentials,
            prompt_template.rfind(SPONSORED_RUN_SPEC_SLOTS.credentials),
        ),
    ]
    .into_iter()
    .filter_map(|(slot, text, at)| at.map(|at| (slot, text, at)))
    .collect();
    fills.sort_by_key(|fill| std::cmp::Reverse(fill.2));
    let mut filled = prompt_template.to_string();
    for (slot, text, at) in fills {
        let mut start = at;
        if slot == SPONSORED_RUN_SPEC_SLOTS.credentials
            && text.is_empty()
            && at >= 2
            && filled.as_bytes().get(at - 2..at) == Some(b"\n\n".as_slice())
        {
            start = at - 2;
        }
        filled.replace_range(start..at + slot.len(), text);
    }
    filled
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredAcceptRunSpec {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_spec: Option<SponsoredRunSpec>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fills_last_slot_only_and_keeps_earlier_text() {
        let template = format!(
            "{{{{FREEBUFF_TASK_CONTEXT}}}} text {} \n\n{}",
            SPONSORED_RUN_SPEC_SLOTS.task_context, SPONSORED_RUN_SPEC_SLOTS.credentials
        );
        let out = fill_sponsored_run_spec_prompt(
            &template,
            &SponsoredRunSpecSections {
                task_context: "TASK",
                credentials: "",
            },
        );
        assert_eq!(out, "{{FREEBUFF_TASK_CONTEXT}} text TASK ");
    }

    #[test]
    fn spec_version_matches_number_one() {
        assert!(client_runs_sponsored_run_spec(Some(&json!(1))));
        assert!(!client_runs_sponsored_run_spec(Some(&json!("1"))));
        assert!(!client_runs_sponsored_run_spec(None));
    }
}
