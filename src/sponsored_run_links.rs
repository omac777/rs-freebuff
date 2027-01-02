//! The links a sponsored run's account step shows or opens, resolved ONCE.
//! Ported from `common/src/ads/sponsored-run-links.ts`.
//!
//! One resolver fills the signed click id into the procedure's tracked
//! sign-up link and each declared key page. Its output never carries an
//! unfilled click id. The funded Accept may answer `resolvedLinks`, which is
//! preferred when well formed and matching the consented procedure; otherwise
//! the client resolves locally. The guard runs at every open or display point.

use std::panic::AssertUnwindSafe;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use url::Url;

use crate::sponsored_instant_setup::signup_url_with_email;
use crate::sponsored_procedure_inputs::{
    SponsoredProcedureRuntimeInputs, advertiser_click_id_from_link,
    resolve_sponsored_bfcid_template,
};
use crate::sponsored_run_credentials::{
    SponsoredRunCredential, declared_run_credentials, sponsored_credential_get_url,
};
use crate::sponsored_signup_step::{
    SponsoredSignupStep, sponsored_signup_step, tracked_advertiser_link,
};

/// Where the sign-up link came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SponsoredRunSignupSource {
    /// The procedure's own tracked link, click id filled in.
    Procedure,
    /// The Accept's signed advertiser link (no tracked link but needs account).
    Landing,
    /// The procedure has a tracked link this Accept cannot fill.
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredRunLinks {
    /// The sign-up link with its click id filled in, or null. An `{email}`
    /// slot is kept: a surface that asks the user may fill it.
    pub signup_url: Option<String>,
    pub signup_source: Option<SponsoredRunSignupSource>,
    /// Declared credentials, in order, each key page resolved.
    pub credentials: Vec<SponsoredRunCredential>,
}

/// Where the chosen link set came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SponsoredRunLinksFrom {
    Server,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SponsoredRunLinksWithSource {
    #[serde(flatten)]
    pub links: SponsoredRunLinks,
    pub from: SponsoredRunLinksFrom,
}

/// The warning a surface logs when the guard refuses a link.
pub const UNFILLED_CLICK_ID_BLOCKED_METRIC: &str = "ads.unfilled_click_id_blocked";

/// `{bfcid}`, its URL-encoded `%7Bbfcid%7D` and double-encoded `%257Bbfcid%257D`
/// spellings, in any letter case.
static UNFILLED_CLICK_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\{bfcid\}|%7Bbfcid%7D|%257Bbfcid%257D")
        .expect("unfilled click id pattern valid")
});

/// Whether `url` still carries an unfilled click id slot.
pub fn is_unfilled_click_id_url(url: Option<&str>) -> bool {
    url.is_some_and(|url| UNFILLED_CLICK_ID.is_match(url))
}

const MAX_LINK_CHARS: usize = 2048;

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// An https link with no userinfo and no unfilled click id, else null.
fn safe_link(value: Option<&str>) -> Option<String> {
    let value = value?;
    if js_len(value) > MAX_LINK_CHARS {
        return None;
    }
    let checked = sponsored_credential_get_url(Some(value))?;
    if is_unfilled_click_id_url(Some(&checked)) {
        return None;
    }
    Some(checked)
}

fn skill_has_user_step(skill: Option<&Value>) -> bool {
    skill
        .and_then(|skill| skill.get("steps"))
        .and_then(Value::as_array)
        .is_some_and(|steps| {
            steps
                .iter()
                .any(|step| step.get("kind").and_then(Value::as_str) == Some("user"))
        })
}

/// The one resolver.
pub fn resolve_sponsored_run_links(
    procedure: &str,
    runtime_inputs: &SponsoredProcedureRuntimeInputs,
    skill: Option<&Value>,
) -> SponsoredRunLinks {
    let has_user_step = skill_has_user_step(skill);
    let step = sponsored_signup_step(procedure, runtime_inputs, has_user_step);
    let mut signup_url: Option<String> = None;
    let mut signup_source: Option<SponsoredRunSignupSource> = None;
    if let Some(step) = step {
        signup_url = step
            .url
            .filter(|url| !is_unfilled_click_id_url(Some(url)));
        // With no click id to fill, only the procedure's own tracked link
        // still makes a step ({ url: null }).
        let no_link_inputs = SponsoredProcedureRuntimeInputs { advertiser_link: None };
        let own_link = sponsored_signup_step(procedure, &no_link_inputs, has_user_step).is_some();
        signup_source = Some(if signup_url.is_none() {
            SponsoredRunSignupSource::Unresolved
        } else if own_link {
            SponsoredRunSignupSource::Procedure
        } else {
            SponsoredRunSignupSource::Landing
        });
    }
    let credentials = resolve_sponsored_credential_links(
        &declared_run_credentials(Some(procedure)),
        runtime_inputs,
    );
    SponsoredRunLinks {
        signup_url,
        signup_source,
        credentials,
    }
}

/// Each key page with its `{bfcid}` slot filled from this run's signed click
/// id. A link that cannot be attributed is dropped, and an `{email}` slot is
/// removed: nobody agreed to share the email on the key form.
pub fn resolve_sponsored_credential_links(
    credentials: &[SponsoredRunCredential],
    runtime_inputs: &SponsoredProcedureRuntimeInputs,
) -> Vec<SponsoredRunCredential> {
    credentials
        .iter()
        .map(|credential| {
            let resolved = credential
                .get_url
                .as_deref()
                .and_then(|url| resolve_sponsored_bfcid_template(url, runtime_inputs))
                .and_then(|resolved| signup_url_with_email(&resolved, None))
                .filter(|resolved| !is_unfilled_click_id_url(Some(resolved)));
            SponsoredRunCredential {
                env: credential.env.clone(),
                label: credential.label.clone(),
                get_url: resolved,
            }
        })
        .collect()
}

/// The server's `resolvedLinks` when well formed AND matching the consented
/// procedure. Null for anything else.
pub fn parse_sponsored_run_links(value: &Value, procedure: &str) -> Option<SponsoredRunLinks> {
    let raw = value.as_object()?;
    let signup_source = match raw.get("signupSource") {
        Some(Value::Null) => None,
        Some(Value::String(source)) => match source.as_str() {
            "procedure" => Some(SponsoredRunSignupSource::Procedure),
            "landing" => Some(SponsoredRunSignupSource::Landing),
            "unresolved" => Some(SponsoredRunSignupSource::Unresolved),
            _ => return None,
        },
        _ => return None,
    };
    let signup_url: Option<String> = match signup_source {
        Some(SponsoredRunSignupSource::Procedure)
        | Some(SponsoredRunSignupSource::Landing) => {
            let url = safe_link(raw.get("signupUrl").and_then(Value::as_str))?;
            Some(url)
        }
        _ => {
            // `undefined !== null` in the reference, so a missing key refuses.
            match raw.get("signupUrl") {
                Some(Value::Null) => None,
                _ => return None,
            }
        }
    };
    let entries = raw.get("credentials").and_then(Value::as_array)?;
    let declared = declared_run_credentials(Some(procedure));
    if entries.len() != declared.len() {
        return None;
    }
    let mut credentials: Vec<SponsoredRunCredential> = Vec::with_capacity(entries.len());
    for (expected, entry) in declared.iter().zip(entries.iter()) {
        let entry = entry.as_object()?;
        if entry.get("env").and_then(Value::as_str) != Some(expected.env.as_str()) {
            return None;
        }
        if entry.get("label").and_then(Value::as_str) != Some(expected.label.as_str()) {
            return None;
        }
        if !entry.contains_key("getUrl") {
            credentials.push(SponsoredRunCredential {
                env: expected.env.clone(),
                label: expected.label.clone(),
                get_url: None,
            });
            continue;
        }
        let get_url = safe_link(entry.get("getUrl").and_then(Value::as_str))?;
        credentials.push(SponsoredRunCredential {
            env: expected.env.clone(),
            label: expected.label.clone(),
            get_url: Some(get_url),
        });
    }
    Some(SponsoredRunLinks {
        signup_url,
        signup_source,
        credentials,
    })
}

/// What a client uses: the server's resolved links when present and valid,
/// else the shared resolver over the same inputs.
pub fn sponsored_run_links(
    procedure: &str,
    runtime_inputs: &SponsoredProcedureRuntimeInputs,
    skill: Option<&Value>,
    server_links: Option<&Value>,
) -> SponsoredRunLinksWithSource {
    let local = resolve_sponsored_run_links(procedure, runtime_inputs, skill);
    let server = server_links.and_then(|links| parse_sponsored_run_links(links, procedure));
    // A server link is used only where it points at the page the procedure
    // itself names. With no signed click id of its own, the client checks
    // against the procedure's templates through a probe id.
    let expected = if advertiser_click_id_from_link(runtime_inputs.advertiser_link.as_deref())
        .is_some()
    {
        local.clone()
    } else {
        let probe = SponsoredProcedureRuntimeInputs::new(Some(TARGET_PROBE_LINK));
        resolve_sponsored_run_links(procedure, &probe, skill)
    };
    if let Some(server) = server
        && same_link_targets(&server, &expected)
    {
        return SponsoredRunLinksWithSource {
            links: server,
            from: SponsoredRunLinksFrom::Server,
        };
    }
    SponsoredRunLinksWithSource {
        links: local,
        from: SponsoredRunLinksFrom::Local,
    }
}

/// A stand-in signed link, only ever used to read the procedure's link targets.
const TARGET_PROBE_LINK: &str = "https://target-probe.invalid/?bfcid=bfc_1.probe.probe";

/// Origin + path of a URL, or null when it does not parse.
fn link_target(url: Option<&str>) -> Option<String> {
    let url = url?;
    let parsed = Url::parse(url).ok()?;
    Some(format!(
        "{}{}",
        parsed.origin().ascii_serialization(),
        parsed.path()
    ))
}

fn same_link_targets(server: &SponsoredRunLinks, local: &SponsoredRunLinks) -> bool {
    if server.signup_source == Some(SponsoredRunSignupSource::Landing)
        && link_target(local.signup_url.as_deref())
            .is_some_and(|target| target.starts_with("https://target-probe.invalid"))
    {
        return false;
    }
    if server.signup_source != local.signup_source {
        return false;
    }
    if link_target(server.signup_url.as_deref()) != link_target(local.signup_url.as_deref()) {
        return false;
    }
    if server.credentials.len() != local.credentials.len() {
        return false;
    }
    server
        .credentials
        .iter()
        .zip(local.credentials.iter())
        .all(|(credential, mine)| {
            credential.env == mine.env
                && link_target(credential.get_url.as_deref())
                    == link_target(mine.get_url.as_deref())
        })
}

/// The account step's sign-up shape from resolved links.
pub fn sponsored_run_links_signup_step(links: &SponsoredRunLinks) -> Option<SponsoredSignupStep> {
    links.signup_source.map(|_| SponsoredSignupStep {
        url: links.signup_url.clone(),
        tab_id: None,
    })
}

/// The guard every open or display point runs. A link with no unfilled click
/// id is returned as it is. One with an unfilled click id is never opened:
/// the Accept's advertiser link takes its place when that carries a signed
/// click id, otherwise nothing is shown (null). `on_blocked` is told either
/// way, and is given no URL.
pub fn guard_sponsored_link<F: FnMut(&str) + ?Sized>(
    url: Option<&str>,
    advertiser_link: Option<&str>,
    on_blocked: Option<&mut F>,
) -> Option<String> {
    let url = url.filter(|url| !url.is_empty())?;
    if !is_unfilled_click_id_url(Some(url)) {
        return Some(url.to_string());
    }
    let landing = if advertiser_click_id_from_link(advertiser_link).is_some() {
        let inputs = SponsoredProcedureRuntimeInputs::new(advertiser_link);
        tracked_advertiser_link(&inputs)
    } else {
        None
    };
    let fallback =
        landing.filter(|landing| !is_unfilled_click_id_url(Some(landing.as_str())));
    if let Some(callback) = on_blocked {
        let outcome = if fallback.is_some() {
            "advertiser_link"
        } else {
            "none"
        };
        // A logging failure never opens the link.
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| callback(outcome)));
    }
    fallback
}

/// The credentials with every key page passed through `guard_sponsored_link`.
pub fn guard_sponsored_credentials(
    credentials: &[SponsoredRunCredential],
    advertiser_link: Option<&str>,
    on_blocked: Option<&mut dyn FnMut(&str)>,
) -> Vec<SponsoredRunCredential> {
    let mut callback = on_blocked;
    let mut guarded_credentials = Vec::with_capacity(credentials.len());
    for credential in credentials {
        let guarded = match credential.get_url.as_deref() {
            Some(url) => {
                guard_sponsored_link(Some(url), advertiser_link, callback.as_deref_mut())
            }
            None => None,
        };
        guarded_credentials.push(SponsoredRunCredential {
            env: credential.env.clone(),
            label: credential.label.clone(),
            get_url: guarded,
        });
    }
    guarded_credentials
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_unfilled_click_ids() {
        assert!(is_unfilled_click_id_url(Some(
            "https://example.com/?bfcid={bfcid}"
        )));
        assert!(is_unfilled_click_id_url(Some(
            "https://example.com/?bfcid=%7bbfcid%7d"
        )));
        assert!(is_unfilled_click_id_url(Some(
            "https://example.com/?bfcid=%257Bbfcid%257D"
        )));
        assert!(!is_unfilled_click_id_url(Some(
            "https://example.com/?bfcid=bfc_1.a.b"
        )));
        assert!(!is_unfilled_click_id_url(None));
    }

    #[test]
    fn guard_blocks_unfilled_links() {
        let mut seen: Vec<String> = Vec::new();
        let mut callback = |outcome: &str| seen.push(outcome.to_string());
        assert_eq!(
            guard_sponsored_link(Some("https://example.com/?bfcid={bfcid}"), None, Some(&mut callback)),
            None
        );
        assert_eq!(seen, vec!["none".to_string()]);
        assert_eq!(
            guard_sponsored_link::<fn(&str)>(
                Some("https://example.com/?bfcid=bfc_1.a.b"),
                None,
                None,
            ),
            Some("https://example.com/?bfcid=bfc_1.a.b".to_string())
        );
        assert_eq!(guard_sponsored_link::<fn(&str)>(None, None, None), None);
    }

    #[test]
    fn resolves_and_parses_links() {
        let procedure =
            "Do it https://example.com/signup?utm_source=freebuff&bfcid={bfcid}";
        let inputs = SponsoredProcedureRuntimeInputs::new(Some(
            "https://example.com/?bfcid=bfc_1.signed.token",
        ));
        let links = resolve_sponsored_run_links(procedure, &inputs, None);
        assert_eq!(
            links.signup_url.as_deref(),
            Some("https://example.com/signup?utm_source=freebuff&bfcid=bfc_1.signed.token")
        );
        assert_eq!(
            links.signup_source,
            Some(SponsoredRunSignupSource::Procedure)
        );
        let server = serde_json::json!({
            "signupUrl": links.signup_url,
            "signupSource": "procedure",
            "credentials": [],
        });
        let parsed = parse_sponsored_run_links(&server, procedure).expect("valid links");
        assert_eq!(parsed, links);
        assert!(parse_sponsored_run_links(&serde_json::json!(null), procedure).is_none());
        let chosen = sponsored_run_links(procedure, &inputs, None, Some(&server));
        assert_eq!(chosen.from, SponsoredRunLinksFrom::Server);
        let step = sponsored_run_links_signup_step(&parsed).expect("step");
        assert_eq!(step.url, parsed.signup_url);
    }

    #[test]
    fn resolves_credentials_and_drops_unattributed_key_pages() {
        let procedure = "requires-credential: env=EXAMPLE_API_KEY label=\"Example key\" get_url=https://example.com/key?bfcid={bfcid}";
        let inputs = SponsoredProcedureRuntimeInputs::default();
        let links = resolve_sponsored_run_links(procedure, &inputs, None);
        assert_eq!(links.credentials.len(), 1);
        assert_eq!(links.credentials[0].get_url, None);
        assert_eq!(links.signup_source, None);
    }
}
