//! Post-click adoption of developer-tool vendors for ads.
//! Ported from `cli/src/ads/ad-adoption.ts` and vendor maps in
//! `common/src/types/ad-client-context.ts`.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde_json::{Value, json};

pub const ADOPTION_MAX_WATCHES: usize = 8;
pub const AD_ENGAGEMENT_VERSION: i64 = 1;
pub const AD_MS_CAP: i64 = 3_600_000;
const COMMAND_SCAN_CHARS: usize = 4_096;
const MAX_PACKAGES_PER_COMMAND: usize = 64;

const INSTALL_VERBS: &[(&str, &[&str])] = &[
    ("npm", &["i", "install", "add", "in", "isntall"]),
    ("bun", &["add", "a", "i", "install"]),
    ("pnpm", &["add", "i", "install"]),
    ("yarn", &["add"]),
];

const FLAGS_WITH_VALUE: &[&str] = &[
    "--registry", "--prefix", "--cwd", "--filter", "-F", "-C", "--workspace", "-w", "--tag",
];

const VENDOR_DOMAINS: &[(&str, &[&str])] = &[
    ("supabase", &["supabase.com", "supabase.co"]),
    ("stripe", &["stripe.com"]),
    ("vercel", &["vercel.com"]),
    ("netlify", &["netlify.com"]),
    ("cloudflare", &["cloudflare.com"]),
    ("sentry", &["sentry.io"]),
    ("clerk", &["clerk.com", "clerk.dev"]),
    ("auth0", &["auth0.com"]),
    ("resend", &["resend.com"]),
    ("posthog", &["posthog.com"]),
    ("neon", &["neon.tech", "neon.com"]),
    ("planetscale", &["planetscale.com"]),
    ("prisma", &["prisma.io"]),
    ("convex", &["convex.dev"]),
    ("upstash", &["upstash.com"]),
    ("mongodb", &["mongodb.com"]),
    ("firebase", &["firebase.google.com", "firebase.com"]),
    ("openai", &["openai.com"]),
    ("anthropic", &["anthropic.com", "claude.com"]),
    ("datadog", &["datadoghq.com"]),
    ("railway", &["railway.app", "railway.com"]),
    ("render", &["render.com"]),
    ("fly", &["fly.io"]),
    ("algolia", &["algolia.com"]),
    ("twilio", &["twilio.com"]),
    ("linear", &["linear.app"]),
    ("github", &["github.com"]),
    ("greptile", &["greptile.com"]),
    ("coderabbit", &["coderabbit.ai"]),
    ("infisical", &["infisical.com"]),
];

const VENDOR_PACKAGES: &[(&str, &str)] = &[
    ("supabase", r"^@supabase/|^supabase$"),
    ("stripe", r"^stripe$|^@stripe/"),
    ("vercel", r"^vercel$|^@vercel/"),
    ("netlify", r"^netlify(-cli)?$|^@netlify/"),
    ("cloudflare", r"^wrangler$|^@cloudflare/"),
    ("sentry", r"^@sentry/"),
    ("clerk", r"^@clerk/"),
    ("auth0", r"^auth0$|^@auth0/"),
    ("resend", r"^resend$"),
    ("posthog", r"^posthog-(js|node)$"),
    ("neon", r"^@neondatabase/"),
    ("planetscale", r"^@planetscale/"),
    ("prisma", r"^prisma$|^@prisma/"),
    ("convex", r"^convex$"),
    ("upstash", r"^@upstash/"),
    ("mongodb", r"^mongodb$|^mongoose$"),
    ("firebase", r"^firebase(-admin|-tools)?$"),
    ("openai", r"^openai$|^@openai/"),
    ("anthropic", r"^@anthropic-ai/"),
    ("datadog", r"^dd-trace$|^@datadog/"),
    ("railway", r"^@railway/"),
    ("render", r"^@render/"),
    ("fly", r"^@flydotio/"),
    ("algolia", r"^algoliasearch$|^@algolia/"),
    ("twilio", r"^twilio$"),
    ("linear", r"^@linear/"),
    ("github", r"^@octokit/"),
    ("greptile", r"^greptile$|^@greptile/"),
    ("coderabbit", r"^coderabbit$|^@coderabbit/"),
    ("infisical", r"^@infisical/"),
];

pub fn clamp_ms(value: i64) -> i64 {
    value.clamp(0, AD_MS_CAP)
}

fn strip_quotes(token: &str) -> String {
    token.trim_matches(|c| c == '\'' || c == '"').to_string()
}

pub fn parse_installed_packages(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let scanned: String = command.chars().take(COMMAND_SCAN_CHARS).collect();
    let splitter = Regex::new(r"&&|\|\||[;|\n]").ok();
    let Some(splitter) = splitter else {
        return out;
    };
    let env_assign = Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*=").ok();
    let shellish = Regex::new(r"^[<>&]|^\d?>").ok();
    let path_like = Regex::new(r"^[./~]|://|^(git|github|file|link|workspace):").ok();
    for segment in splitter.split(&scanned) {
        let tokens: Vec<String> = segment.split_whitespace().map(strip_quotes).collect();
        let mut i = 0;
        while i < tokens.len()
            && (env_assign.as_ref().is_some_and(|re| re.is_match(&tokens[i]))
                || tokens[i] == "sudo"
                || tokens[i] == "env")
        {
            i += 1;
        }
        let Some(manager) = tokens.get(i).map(|t| t.to_lowercase()) else {
            continue;
        };
        let Some((_, verbs)) = INSTALL_VERBS.iter().find(|(name, _)| *name == manager) else {
            continue;
        };
        let mut j = i + 1;
        while j < tokens.len() && tokens[j].starts_with('-') {
            if FLAGS_WITH_VALUE.contains(&tokens[j].as_str()) {
                j += 1;
            }
            j += 1;
        }
        let Some(verb) = tokens.get(j) else {
            continue;
        };
        if !verbs.contains(&verb.to_lowercase().as_str()) {
            continue;
        }
        let mut k = j + 1;
        while k < tokens.len() {
            let token = &tokens[k];
            if token.is_empty() {
                k += 1;
                continue;
            }
            if token.starts_with('-') {
                if FLAGS_WITH_VALUE.contains(&token.as_str()) {
                    k += 1;
                }
                k += 1;
                continue;
            }
            if shellish.as_ref().is_some_and(|re| re.is_match(token)) {
                break;
            }
            if path_like.as_ref().is_some_and(|re| re.is_match(token)) {
                k += 1;
                continue;
            }
            out.push(token.clone());
            if out.len() >= MAX_PACKAGES_PER_COMMAND {
                return out;
            }
            k += 1;
        }
    }
    out
}

pub fn ad_vendor_of_package(name: &str) -> Option<&'static str> {
    let trimmed = name.trim().to_lowercase();
    let suffix = Regex::new(r"@[^/@]+$").ok()?;
    let candidate = suffix.replace(&trimmed, "");
    for (vendor, pattern) in VENDOR_PACKAGES {
        if let Ok(re) = Regex::new(pattern)
            && re.is_match(&candidate)
        {
            return Some(vendor);
        }
    }
    None
}

pub fn ad_vendor_of_domain(url: Option<&str>) -> Option<&'static str> {
    let url = url?;
    let parsed = reqwest::Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    for (vendor, domains) in VENDOR_DOMAINS {
        if domains
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
        {
            return Some(vendor);
        }
    }
    None
}

pub fn vendors_installed_by(command: &str) -> BTreeSet<&'static str> {
    parse_installed_packages(command)
        .into_iter()
        .filter_map(|name| ad_vendor_of_package(&name))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdEngagementMessage {
    pub v: i64,
    pub imp_url: String,
    pub post_click_package_installed: bool,
    pub adopted_at_ms: i64,
}

impl AdEngagementMessage {
    pub fn to_json(&self) -> Value {
        json!({
            "v": self.v,
            "impUrl": self.imp_url,
            "postClick": {
                "packageInstalled": self.post_click_package_installed,
                "adoptedAtMs": self.adopted_at_ms,
            }
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngagementStatus {
    Live,
    Recorded,
    Flushed,
    Unknown,
}

struct Watch {
    vendor: &'static str,
    click_at: i64,
    pending: Option<AdEngagementMessage>,
    adopted: bool,
}

pub struct AdoptionWatcher {
    watches: BTreeMap<String, Watch>,
}

impl AdoptionWatcher {
    pub fn new() -> Self {
        Self {
            watches: BTreeMap::new(),
        }
    }

    pub fn size(&self) -> usize {
        self.watches.len()
    }

    pub fn arm_click(&mut self, imp_url: &str, landing_url: Option<&str>, now: i64) {
        let Some(vendor) = ad_vendor_of_domain(landing_url) else {
            return;
        };
        if imp_url.is_empty() {
            return;
        }
        self.expire(now);
        if self.watches.contains_key(imp_url) {
            return;
        }
        if self.watches.len() >= ADOPTION_MAX_WATCHES
            && let Some(oldest) = self.watches.keys().next().cloned()
        {
            self.watches.remove(&oldest);
        }
        self.watches.insert(
            imp_url.to_string(),
            Watch {
                vendor,
                click_at: now,
                pending: None,
                adopted: false,
            },
        );
    }

    fn expire(&mut self, now: i64) {
        self.watches.retain(|_, watch| {
            !(now - watch.click_at > AD_MS_CAP || (watch.adopted && watch.pending.is_none()))
        });
    }

    fn flush_ready<F, S>(&mut self, imp_url: &str, send: &mut F, status: &S)
    where
        F: FnMut(AdEngagementMessage),
        S: Fn(&str) -> EngagementStatus,
    {
        let Some(watch) = self.watches.get_mut(imp_url) else {
            return;
        };
        let Some(record) = watch.pending.clone() else {
            return;
        };
        if status(imp_url) == EngagementStatus::Live {
            return;
        }
        watch.pending = None;
        send(record);
    }

    pub fn agent_command<F, S>(&mut self, command: &str, now: i64, mut send: F, status: S)
    where
        F: FnMut(AdEngagementMessage),
        S: Fn(&str) -> EngagementStatus,
    {
        if self.watches.is_empty() {
            return;
        }
        self.expire(now);
        if self.watches.is_empty() {
            return;
        }
        let vendors = vendors_installed_by(command);
        if vendors.is_empty() {
            return;
        }
        let mut touched = Vec::new();
        for (imp_url, watch) in &mut self.watches {
            if watch.adopted || !vendors.contains(watch.vendor) {
                continue;
            }
            watch.adopted = true;
            watch.pending = Some(AdEngagementMessage {
                v: AD_ENGAGEMENT_VERSION,
                imp_url: imp_url.clone(),
                post_click_package_installed: true,
                adopted_at_ms: clamp_ms(now - watch.click_at),
            });
            touched.push(imp_url.clone());
        }
        for imp_url in touched {
            self.flush_ready(&imp_url, &mut send, &status);
        }
        self.expire(now);
    }

    pub fn main_record_sent<F, S>(&mut self, imp_url: &str, mut send: F, status: S)
    where
        F: FnMut(AdEngagementMessage),
        S: Fn(&str) -> EngagementStatus,
    {
        if !self.watches.contains_key(imp_url) {
            return;
        }
        self.flush_ready(imp_url, &mut send, &status);
        let done = self
            .watches
            .get(imp_url)
            .is_some_and(|watch| watch.adopted && watch.pending.is_none());
        if done {
            self.watches.remove(imp_url);
        }
    }
}

impl Default for AdoptionWatcher {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_install_commands() {
        assert_eq!(parse_installed_packages("npm install stripe @supabase/supabase-js"), vec!["stripe", "@supabase/supabase-js"]);
        assert!(parse_installed_packages("npm install").is_empty());
        assert!(parse_installed_packages("echo hi && pnpm add @supabase/supabase-js").iter().any(|item| item == "@supabase/supabase-js"));
    }

    #[test]
    fn vendor_maps_find_vendor() {
        assert_eq!(ad_vendor_of_package("@supabase/supabase-js"), Some("supabase"));
        assert_eq!(ad_vendor_of_domain(Some("https://www.stripe.com/pricing")), Some("stripe"));
    }
}
