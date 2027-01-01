//! The advertiser CTA on a sponsored proposal.
//! Ported from `common/src/ads/sponsored-proposal-cta.ts`.

use url::Url;

use crate::ad_creative_safety::sanitize_ad_url;

/// Whether the token has the signed bfcid shape.
pub fn is_signed_conversion_token(token: Option<&str>) -> bool {
    let Some(token) = token else {
        return false;
    };
    let Some(rest) = token.strip_prefix("bfc_") else {
        return false;
    };
    let rest = rest.strip_prefix("test_").unwrap_or(rest);
    let Some(rest) = rest.strip_prefix("1.") else {
        return false;
    };
    let Some((payload, signature)) = rest.split_once('.') else {
        return false;
    };
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    valid(payload) && valid(signature)
}

/// The two settlement verdicts under which a click exists to attribute to.
pub const SPONSORED_CTA_SETTLEMENT_STATUSES: [&str; 2] = ["charged", "already_clicked"];

/// The query parameter the advertiser reads the click token from.
pub const SPONSORED_CTA_TOKEN_PARAM: &str = "bfcid";

pub struct SponsoredAdvertiserCtaInput<'a> {
    pub landing_url: Option<&'a str>,
    pub conversion_token: Option<&'a str>,
    pub settlement_status: Option<&'a str>,
}

/// The advertiser CTA URL for a settled proposal, or `None`.
pub fn sponsored_advertiser_cta_url(input: &SponsoredAdvertiserCtaInput<'_>) -> Option<String> {
    let status = input.settlement_status?;
    if !SPONSORED_CTA_SETTLEMENT_STATUSES.contains(&status) {
        return None;
    }
    if !is_signed_conversion_token(input.conversion_token) {
        return None;
    }
    let landing_url = input.landing_url.filter(|url| !url.is_empty())?;
    let token = input.conversion_token?;
    let sanitized = sanitize_ad_url(landing_url).ok()?;
    let mut destination = Url::parse(&sanitized).ok()?;
    let pairs: Vec<(String, String)> = destination
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let mut replaced = false;
    let mut output = Vec::with_capacity(pairs.len() + 1);
    for (key, value) in pairs {
        if key == SPONSORED_CTA_TOKEN_PARAM {
            if !replaced {
                output.push((key, token.to_string()));
                replaced = true;
            }
        } else {
            output.push((key, value));
        }
    }
    if !replaced {
        output.push((SPONSORED_CTA_TOKEN_PARAM.to_string(), token.to_string()));
    }
    destination.set_query(None);
    {
        let mut query = destination.query_pairs_mut();
        for (key, value) in &output {
            query.append_pair(key, value);
        }
    }
    Some(destination.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_token_shape_is_checked() {
        assert!(is_signed_conversion_token(Some("bfc_1.abc.def")));
        assert!(is_signed_conversion_token(Some("bfc_test_1.abc-def.ghi_jkl")));
        assert!(!is_signed_conversion_token(Some("spct_deadbeef")));
        assert!(!is_signed_conversion_token(Some("bfc_1.abc")));
    }

    #[test]
    fn existing_bfcid_is_replaced() {
        let input = SponsoredAdvertiserCtaInput {
            landing_url: Some("https://example.com/page?bfcid=old&x=1"),
            conversion_token: Some("bfc_1.abc.def"),
            settlement_status: Some("charged"),
        };
        let url = sponsored_advertiser_cta_url(&input).expect("cta");
        assert_eq!(url, "https://example.com/page?bfcid=bfc_1.abc.def&x=1");
    }
}
