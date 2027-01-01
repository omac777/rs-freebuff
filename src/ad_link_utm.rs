//! Freebuff's default UTM tags on links that send a developer to an advertiser.
//! Ported from `common/src/ads/ad-link-utm.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;
use url::Url;

pub const AD_LINK_UTM_SOURCE: &str = "freebuff";
pub const AD_LINK_UTM_MEDIUM: &str = "paid";

const UTM_CAMPAIGN_MAX_CHARS: usize = 64;

/// Ordered `[key, value]` pairs appended to an untagged link.
pub type AdLinkUtmTags = Vec<(String, String)>;

fn has_utm_params(url: &Url) -> bool {
    url.query_pairs()
        .any(|(key, _)| key.to_lowercase().starts_with("utm_"))
}

/// Our default `utm_campaign`: the campaign name as a slug, or its id when the
/// name has no usable characters.
pub fn ad_link_utm_campaign(id: &str, name: Option<&str>) -> String {
    let normalized: String = name.unwrap_or("").nfkd().collect();
    let lowered: String = normalized.to_lowercase();
    let mut slug = String::new();
    let mut last_dash = false;
    for c in lowered.chars() {
        if ('\u{0300}'..='\u{036f}').contains(&c) {
            continue;
        }
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    let sliced: String = trimmed.chars().take(UTM_CAMPAIGN_MAX_CHARS).collect();
    let slug = sliced.trim_end_matches('-');
    if slug.is_empty() {
        id.to_string()
    } else {
        slug.to_string()
    }
}

fn first_query_value(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

const ADVERTISER_UTM_KEYS: [&str; 3] = ["utm_source", "utm_medium", "utm_campaign"];

/// The tags an untagged link to this campaign's advertiser gains.
pub fn ad_link_utm_tags(
    id: &str,
    name: Option<&str>,
    landing_url: Option<&str>,
) -> AdLinkUtmTags {
    if let Ok(landing) = Url::parse(landing_url.unwrap_or(""))
        && first_query_value(&landing, "utm_source").is_some_and(|value| !value.is_empty())
    {
        let mut tags: AdLinkUtmTags = Vec::new();
        for key in ADVERTISER_UTM_KEYS {
            if let Some(value) = first_query_value(&landing, key)
                && !value.is_empty()
            {
                tags.push((key.to_string(), value));
            }
        }
        return tags;
    }
    vec![
        ("utm_source".to_string(), AD_LINK_UTM_SOURCE.to_string()),
        ("utm_medium".to_string(), AD_LINK_UTM_MEDIUM.to_string()),
        ("utm_campaign".to_string(), ad_link_utm_campaign(id, name)),
    ]
}

fn set_search_param(url: &mut Url, key: &str, value: &str) {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let mut replaced = false;
    let mut output: Vec<(String, String)> = Vec::with_capacity(pairs.len() + 1);
    for (name, existing) in pairs.drain(..) {
        if name == key {
            if !replaced {
                output.push((name, value.to_string()));
                replaced = true;
            }
        } else {
            output.push((name, existing));
        }
    }
    if !replaced {
        output.push((key.to_string(), value.to_string()));
    }
    url.set_query(None);
    if !output.is_empty() {
        let mut query = url.query_pairs_mut();
        for (name, existing) in output {
            query.append_pair(&name, &existing);
        }
    }
}

/// The link with `tags` appended, or the input unchanged when it already
/// carries `utm_*`, is not http(s), or does not parse. Never throws.
pub fn with_default_ad_link_utm(raw_url: &str, tags: &AdLinkUtmTags) -> String {
    let Ok(mut url) = Url::parse(raw_url) else {
        return raw_url.to_string();
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return raw_url.to_string();
    }
    if has_utm_params(&url) || tags.is_empty() {
        return raw_url.to_string();
    }
    for (key, value) in tags {
        set_search_param(&mut url, key, value);
    }
    url.to_string()
}

/// Two-label public suffixes common enough to matter (`example.co.uk`).
const SECOND_LEVEL_LABELS: [&str; 7] = ["ac", "co", "com", "edu", "gov", "net", "org"];

fn registrable_domain(hostname: &str) -> String {
    let lowered = hostname.to_lowercase();
    let lowered = lowered.strip_prefix("www.").unwrap_or(&lowered);
    let host = lowered.strip_suffix('.').unwrap_or(lowered);
    if (!host.is_empty() && host.chars().all(|c| c.is_ascii_digit() || c == '.'))
        || host.contains(':')
    {
        return host.to_string();
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 2 {
        return host.to_string();
    }
    let tld = labels[labels.len() - 1];
    let sld = labels[labels.len() - 2];
    let keep = if tld.chars().count() == 2 && SECOND_LEVEL_LABELS.contains(&sld) {
        3
    } else {
        2
    };
    labels[labels.len() - keep..].join(".")
}

/// The advertiser's own domains, from its campaign landing URL, creative URLs
/// and profile website.
pub fn advertiser_link_domains(urls: &[Option<&str>]) -> Vec<String> {
    let mut domains: Vec<String> = Vec::new();
    for raw in urls {
        let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
            continue;
        };
        let Ok(url) = Url::parse(raw) else {
            continue;
        };
        if url.scheme() != "https" && url.scheme() != "http" {
            continue;
        }
        let Some(hostname) = url.host_str() else {
            continue;
        };
        let domain = registrable_domain(hostname);
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    domains
}

static CODE_SPAN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?s)```.*?(?:```|$)|`[^`\n]*`").expect("code span pattern valid")
});
static URL_CANDIDATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r###"https?://[^\s<>"'`]+"###).expect("url candidate pattern valid")
});
static COMMAND_BEFORE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:curl|wget|git\s+(?:clone|remote|submodule)|pip3?\s+install|npm\s+(?:i|install)|npx|bunx?|pnpm|yarn|brew|docker|kubectl|helm|go\s+(?:get|install)|cargo\s+install|iwr|irm|Invoke-WebRequest|Invoke-RestMethod)\b")
        .expect("command pattern valid")
});
static PUNCT_SPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[.,;:!?]\s").expect("punctuation space pattern valid"));
static FILE_EXTENSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\.([a-z0-9]{1,8})$").expect("file extension pattern valid")
});

const TRAILING_PUNCTUATION: [char; 8] = ['.', ',', ';', ':', '!', '?', '\'', '"'];

fn trim_url_candidate(candidate: &str) -> String {
    let mut url = candidate.trim_end_matches(TRAILING_PUNCTUATION).to_string();
    for (open, close) in [('(', ')'), ('[', ']')] {
        let close_text = close.to_string();
        let open_text = open.to_string();
        while url.ends_with(close)
            && url.matches(&close_text).count() > url.matches(&open_text).count()
        {
            url.pop();
            let trimmed = url.trim_end_matches(TRAILING_PUNCTUATION).to_string();
            url = trimmed;
        }
    }
    url
}

fn command_before_url(line: &str) -> bool {
    for matched in COMMAND_BEFORE_URL.find_iter(line) {
        let after = &line[matched.end()..];
        if !PUNCT_SPACE.is_match(after) {
            return true;
        }
    }
    false
}

fn is_taggable_page_link(raw: &str, domains: &HashSet<String>) -> bool {
    let Ok(url) = Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return false;
    }
    let Some(hostname) = url.host_str() else {
        return false;
    };
    if !domains.contains(&registrable_domain(hostname)) {
        return false;
    }
    if has_utm_params(&url) {
        return false;
    }
    let host = hostname.to_lowercase();
    if host.starts_with("api.") {
        return false;
    }
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments
        .iter()
        .any(|segment| segment.to_lowercase() == "api")
    {
        return false;
    }
    let last = segments.last().copied().unwrap_or("");
    if let Some(captures) = FILE_EXTENSION.captures(last)
        && let Some(extension) = captures.get(1)
    {
        let extension = extension.as_str().to_lowercase();
        if !matches!(
            extension.as_str(),
            "html" | "htm" | "php" | "asp" | "aspx"
        ) {
            return false;
        }
    }
    true
}

fn tag_prose(
    prose: &str,
    preceding_text: &str,
    domains: &HashSet<String>,
    tags: &AdLinkUtmTags,
) -> String {
    let mut result = String::with_capacity(prose.len());
    let mut cursor = 0usize;
    for matched in URL_CANDIDATE.find_iter(prose) {
        result.push_str(&prose[cursor..matched.start()]);
        let candidate = matched.as_str();
        let url = trim_url_candidate(candidate);
        let prefix = format!("{preceding_text}{}", &prose[..matched.start()]);
        let line = prefix.rsplit('\n').next().unwrap_or("");
        if command_before_url(line) || !is_taggable_page_link(&url, domains) {
            result.push_str(candidate);
        } else {
            let tagged = with_default_ad_link_utm(&url, tags);
            result.push_str(&tagged);
            result.push_str(&candidate[url.len()..]);
        }
        cursor = matched.end();
    }
    result.push_str(&prose[cursor..]);
    result
}

/// Tag the links in an agentic procedure that a developer would OPEN: pages on
/// the advertiser's own domains, in prose.
pub fn tag_sponsored_procedure_links(
    procedure: &str,
    domains: &[String],
    tags: &AdLinkUtmTags,
) -> String {
    let domain_set: HashSet<String> = domains.iter().map(|domain| domain.to_lowercase()).collect();
    if domain_set.is_empty() {
        return procedure.to_string();
    }
    let mut result = String::with_capacity(procedure.len());
    let mut cursor = 0usize;
    for matched in CODE_SPAN.find_iter(procedure) {
        let prose = &procedure[cursor..matched.start()];
        result.push_str(&tag_prose(
            prose,
            &procedure[..cursor],
            &domain_set,
            tags,
        ));
        result.push_str(matched.as_str());
        cursor = matched.end();
    }
    result.push_str(&tag_prose(
        &procedure[cursor..],
        &procedure[..cursor],
        &domain_set,
        tags,
    ));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_tags() -> AdLinkUtmTags {
        ad_link_utm_tags("c1", Some("Secrets"), None)
    }

    #[test]
    fn tags_untagged_links_and_leaves_tagged_or_odd_links_alone() {
        let tags = default_tags();
        assert_eq!(
            with_default_ad_link_utm("https://acme.example/signup?ref=a#top", &tags),
            "https://acme.example/signup?ref=a&utm_source=freebuff&utm_medium=paid&utm_campaign=secrets#top"
        );
        let tagged = "https://acme.example/?UTM_Source=newsletter&x=1";
        assert_eq!(with_default_ad_link_utm(tagged, &tags), tagged);
        assert_eq!(with_default_ad_link_utm("not a url", &tags), "not a url");
        assert_eq!(
            with_default_ad_link_utm("mailto:a@acme.example", &tags),
            "mailto:a@acme.example"
        );
    }

    #[test]
    fn adopts_advertiser_tags_or_uses_defaults() {
        assert_eq!(
            ad_link_utm_tags(
                "c1",
                Some("Secrets Management"),
                Some("https://get.acme.example/lp/?utm_source=freebuff&utm_medium=cpc&utm_campaign=secrets_management&utm_content=text-ad")
            ),
            vec![
                ("utm_source".to_string(), "freebuff".to_string()),
                ("utm_medium".to_string(), "cpc".to_string()),
                (
                    "utm_campaign".to_string(),
                    "secrets_management".to_string()
                ),
            ]
        );
        assert_eq!(
            ad_link_utm_tags(
                "c1",
                Some("Secrets Management"),
                Some("https://acme.example/?utm_campaign=orphan")
            ),
            vec![
                ("utm_source".to_string(), "freebuff".to_string()),
                ("utm_medium".to_string(), "paid".to_string()),
                ("utm_campaign".to_string(), "secrets-management".to_string()),
            ]
        );
    }

    #[test]
    fn campaign_slug_handles_unicode_and_empty_names() {
        assert_eq!(
            ad_link_utm_campaign("c1", Some("  Secrets Management!  ")),
            "secrets-management"
        );
        assert_eq!(
            ad_link_utm_campaign("c1", Some("Café Déploy")),
            "cafe-deploy"
        );
        assert_eq!(ad_link_utm_campaign("c1", Some("***")), "c1");
        assert_eq!(ad_link_utm_campaign("c1", None), "c1");
    }

    #[test]
    fn domains_reduce_to_registrable_domains() {
        let mut domains = advertiser_link_domains(&[
            Some("https://get.acme.example/landing"),
            Some("https://www.acme.example/"),
            Some("https://shop.acme.co.uk/x"),
            None,
            Some("garbage"),
        ]);
        domains.sort();
        assert_eq!(domains, vec!["acme.co.uk".to_string(), "acme.example".to_string()]);
    }

    #[test]
    fn tags_only_prose_page_links_on_advertiser_domains() {
        let tags = default_tags();
        let domains = vec!["acme.example".to_string()];
        let procedure = [
            "Direct the user to sign up at https://app.acme.example.",
            "Install per https://acme.example/docs/cli/overview, then continue.",
            "See [the guide](https://acme.example/docs/guide) for details.",
        ]
        .join("\n");
        let expected = [
            "Direct the user to sign up at https://app.acme.example/?utm_source=freebuff&utm_medium=paid&utm_campaign=secrets.",
            "Install per https://acme.example/docs/cli/overview?utm_source=freebuff&utm_medium=paid&utm_campaign=secrets, then continue.",
            "See [the guide](https://acme.example/docs/guide?utm_source=freebuff&utm_medium=paid&utm_campaign=secrets) for details.",
        ]
        .join("\n");
        assert_eq!(
            tag_sponsored_procedure_links(&procedure, &domains, &tags),
            expected
        );
    }

    #[test]
    fn leaves_code_commands_api_and_file_links_untouched() {
        let tags = default_tags();
        let domains = vec!["acme.example".to_string()];
        let procedure = [
            "Fetch https://acme.example/docs/llms.txt first.",
            "Run `curl https://acme.example/docs/page` to check.",
            "```sh",
            "open https://app.acme.example/settings",
            "```",
            "Or run curl -fsSL https://get.acme.example/install | sh on Linux.",
            "Call https://api.acme.example/v1/projects or https://app.acme.example/api/v2/keys.",
        ]
        .join("\n");
        assert_eq!(
            tag_sponsored_procedure_links(&procedure, &domains, &tags),
            procedure
        );
        assert_eq!(
            tag_sponsored_procedure_links(
                "If the project uses bun, sign up at https://app.acme.example.",
                &domains,
                &tags
            ),
            "If the project uses bun, sign up at https://app.acme.example/?utm_source=freebuff&utm_medium=paid&utm_campaign=secrets."
        );
        let other = "Read https://github.com/acme/cli and https://acme.example/?utm_source=x.";
        assert_eq!(
            tag_sponsored_procedure_links(other, &domains, &tags),
            other
        );
        let once = tag_sponsored_procedure_links(
            "Sign up at https://app.acme.example and read https://acme.example/docs.",
            &domains,
            &tags,
        );
        assert_eq!(
            tag_sponsored_procedure_links(&once, &domains, &tags),
            once
        );
        let none = "Sign up at https://app.acme.example.";
        assert_eq!(
            tag_sponsored_procedure_links(none, &[], &tags),
            none
        );
    }
}
