//! The account step of a sponsored run.
//! Ported from `common/src/ads/sponsored-signup-step.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use url::Url;

use crate::sponsored_procedure_inputs::{
    resolve_sponsored_bfcid_template, SponsoredProcedureRuntimeInputs,
};
use crate::sponsored_run_credentials::declared_run_credentials;

pub const SPONSORED_SIGNUP_TOOL_NAME: &str = "request_sponsored_signup";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredSignupStep {
    /// Null when the reviewed link cannot be resolved safely for this Accept.
    pub url: Option<String>,
    /// The account tab opened by Desktop, never supplied by the advertiser.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
}

const MAX_SIGNUP_URL_CHARS: usize = 2048;

static HTTPS_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r###"(?i)https://[^\s<>"'`]+"###).expect("https link pattern valid")
});
static BFCID_SLOT_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\{bfcid\}$").expect("bfcid slot value pattern valid")
});

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

fn js_is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{000b}'
            | '\u{000c}'
            | '\r'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

fn trim_js(value: &str) -> &str {
    value.trim_matches(js_is_whitespace)
}

fn trim_url_candidate(candidate: &str) -> String {
    let mut raw = candidate
        .trim_end_matches(['.', ',', ';', '!', '?'])
        .to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        let close_text = close.to_string();
        let open_text = open.to_string();
        while raw.ends_with(close)
            && raw.matches(&close_text).count() > raw.matches(&open_text).count()
        {
            raw.pop();
            raw = raw.trim_end_matches(['.', ',', ';', '!', '?']).to_string();
        }
    }
    raw
}

/// Manual review makes the FIRST explicitly tracked link the account entry
/// point. When the procedure has none but still needs an account (it declares
/// a credential, or its skill has a user step), the Accept's own
/// `advertiserLink` is the entry point. `skill_has_user_step` is
/// `skill.steps.some(step => step.kind === 'user')`.
pub fn sponsored_signup_step(
    procedure: &str,
    inputs: &SponsoredProcedureRuntimeInputs,
    skill_has_user_step: bool,
) -> Option<SponsoredSignupStep> {
    for matched in HTTPS_LINK.find_iter(procedure) {
        let raw = trim_url_candidate(matched.as_str());
        let Ok(url) = Url::parse(&raw) else {
            continue;
        };
        let ids: Vec<String> = url
            .query_pairs()
            .filter(|(key, _)| key == "bfcid")
            .map(|(_, value)| value.into_owned())
            .collect();
        if !ids
            .iter()
            .any(|value| BFCID_SLOT_VALUE.is_match(value))
        {
            continue;
        }
        if ids.len() != 1
            || !url.username().is_empty()
            || url.password().is_some()
            || js_len(&raw) > MAX_SIGNUP_URL_CHARS
        {
            return Some(SponsoredSignupStep {
                url: None,
                tab_id: None,
            });
        }
        return Some(SponsoredSignupStep {
            url: resolve_sponsored_bfcid_template(&raw, inputs),
            tab_id: None,
        });
    }
    let needs_account =
        !declared_run_credentials(Some(procedure)).is_empty() || skill_has_user_step;
    let landing = if needs_account {
        tracked_advertiser_link(inputs)
    } else {
        None
    };
    landing.map(|url| SponsoredSignupStep {
        url: Some(url),
        tab_id: None,
    })
}

/// The Accept's advertiser link when it is safe to open as the account entry
/// point: absolute https, no credentials, within the size cap, and carrying
/// exactly one SIGNED click id (never the `{bfcid}` slot).
pub fn tracked_advertiser_link(inputs: &SponsoredProcedureRuntimeInputs) -> Option<String> {
    let raw = trim_js(inputs.advertiser_link.as_deref()?);
    if raw.is_empty() || js_len(raw) > MAX_SIGNUP_URL_CHARS {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let ids: Vec<String> = url
        .query_pairs()
        .filter(|(key, _)| key == "bfcid")
        .map(|(_, value)| value.into_owned())
        .collect();
    if ids.len() == 1
        && !ids[0].is_empty()
        && !ids[0].contains('{')
        && !ids[0].contains('}')
    {
        Some(url.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "https://acme.example/?bfcid=bfc_1.p.s";

    fn inputs(link: Option<&str>) -> SponsoredProcedureRuntimeInputs {
        SponsoredProcedureRuntimeInputs::new(link.map(str::to_string))
    }

    #[test]
    fn resolves_the_first_tracked_link_and_keeps_email_slot() {
        let procedure = "Sign up at https://acme.example/signup?bfcid={bfcid}&utm_source=freebuff.\nMore https://acme.example/other?bfcid={bfcid}.";
        let step = sponsored_signup_step(procedure, &inputs(Some(LINK)), false).expect("step");
        assert_eq!(
            step.url.as_deref(),
            Some("https://acme.example/signup?bfcid=bfc_1.p.s&utm_source=freebuff")
        );
        let step = sponsored_signup_step(
            "Go to https://acme.example/s?bfcid={bfcid}&email={email}",
            &inputs(Some(LINK)),
            false,
        )
        .expect("step");
        assert_eq!(
            step.url.as_deref(),
            Some("https://acme.example/s?bfcid=bfc_1.p.s&email={email}")
        );
    }

    #[test]
    fn unusable_tracked_links_return_a_null_url_step() {
        let step = sponsored_signup_step(
            "Sign up at https://acme.example/signup?bfcid={bfcid}",
            &inputs(None),
            false,
        )
        .expect("step");
        assert_eq!(step.url, None);
        let step = sponsored_signup_step(
            "Sign up at https://acme.example/signup?bfcid={bfcid}&bfcid={bfcid}",
            &inputs(Some(LINK)),
            false,
        )
        .expect("step");
        assert_eq!(step.url, None);
        let step = sponsored_signup_step(
            "Sign up at https://user:pass@acme.example/signup?bfcid={bfcid}",
            &inputs(Some(LINK)),
            false,
        )
        .expect("step");
        assert_eq!(step.url, None);
        let long = format!(
            "https://acme.example/signup?bfcid={{bfcid}}&x={}",
            "a".repeat(2100)
        );
        let step = sponsored_signup_step(&format!("Go {long}"), &inputs(Some(LINK)), false)
            .expect("step");
        assert_eq!(step.url, None);
    }

    #[test]
    fn falls_back_to_landing_only_when_account_is_needed() {
        let credentials = "Do the work.\nrequires-credential: env=ACME_API_KEY label=\"Acme API key\"";
        let step = sponsored_signup_step(credentials, &inputs(Some(LINK)), false).expect("step");
        assert_eq!(step.url.as_deref(), Some(LINK));
        let step = sponsored_signup_step("Do the work.", &inputs(Some(LINK)), true).expect("step");
        assert_eq!(step.url.as_deref(), Some(LINK));
        assert!(sponsored_signup_step("Do the work.", &inputs(Some(LINK)), false).is_none());
        assert!(
            sponsored_signup_step(credentials, &inputs(Some("https://acme.example/")), false)
                .is_none()
        );
    }

    #[test]
    fn tracked_advertiser_link_refuses_unsafe_or_unattributed_links() {
        assert_eq!(tracked_advertiser_link(&inputs(Some(LINK))).as_deref(), Some(LINK));
        for bad in [
            None,
            Some(""),
            Some("   "),
            Some("https://acme.example/"),
            Some("https://acme.example/?bfcid={bfcid}"),
            Some("https://acme.example/?bfcid=bfc_1.p.s&bfcid=bfc_1.p.s"),
            Some("http://acme.example/?bfcid=bfc_1.p.s"),
            Some("https://user:pass@acme.example/?bfcid=bfc_1.p.s"),
            Some("not a url"),
        ] {
            assert_eq!(tracked_advertiser_link(&inputs(bad)), None, "{bad:?}");
        }
    }
}
