//! Local development only forced campaign helper.
//! Ported from `common/src/ads/local-agentic-test.ts`.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

static CAMPAIGN_UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$")
        .expect("campaign uuid pattern valid")
});

/// Whether a URL points to this machine with no query or fragment.
pub fn is_loopback_url(value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    matches!(
        url.scheme(),
        "http" | "https" | "postgres" | "postgresql" | "redis" | "rediss"
    ) && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        && url.query().is_none()
        && url.fragment().is_none()
}

/// A snapshot of the environment the campaign checks read.
#[derive(Debug, Clone, Default)]
pub struct LocalAgenticTestEnv {
    pub test_agentic_ads: Option<String>,
    pub test_agentic_ads_campaign: Option<String>,
    pub node_env: Option<String>,
    pub next_public_cb_environment: Option<String>,
    pub next_public_codebuff_app_url: Option<String>,
    pub next_public_freebuff_app_url: Option<String>,
    pub database_url: Option<String>,
    pub direct_database_url: Option<String>,
    pub next_public_convex_url: Option<String>,
    pub redis_url: Option<String>,
    pub convex_deploy_key: Option<String>,
    pub convex_admin_key: Option<String>,
}

impl LocalAgenticTestEnv {
    fn get(&self, name: &str) -> Option<&str> {
        match name {
            "TEST_AGENTIC_ADS" => self.test_agentic_ads.as_deref(),
            "TEST_AGENTIC_ADS_CAMPAIGN" => self.test_agentic_ads_campaign.as_deref(),
            "NODE_ENV" => self.node_env.as_deref(),
            "NEXT_PUBLIC_CB_ENVIRONMENT" => self.next_public_cb_environment.as_deref(),
            "NEXT_PUBLIC_CODEBUFF_APP_URL" => self.next_public_codebuff_app_url.as_deref(),
            "NEXT_PUBLIC_FREEBUFF_APP_URL" => self.next_public_freebuff_app_url.as_deref(),
            "DATABASE_URL" => self.database_url.as_deref(),
            "DIRECT_DATABASE_URL" => self.direct_database_url.as_deref(),
            "NEXT_PUBLIC_CONVEX_URL" => self.next_public_convex_url.as_deref(),
            "REDIS_URL" => self.redis_url.as_deref(),
            "CONVEX_DEPLOY_KEY" => self.convex_deploy_key.as_deref(),
            "CONVEX_ADMIN_KEY" => self.convex_admin_key.as_deref(),
            _ => None,
        }
    }
}

pub fn local_agentic_test_campaign(env: &LocalAgenticTestEnv) -> Result<Option<String>, String> {
    if env.get("TEST_AGENTIC_ADS") != Some("true") {
        return Ok(None);
    }
    if env.get("NODE_ENV") == Some("production")
        || env.get("NEXT_PUBLIC_CB_ENVIRONMENT") != Some("dev")
    {
        return Err("TEST_AGENTIC_ADS requires a development runtime".to_string());
    }
    let id = env.get("TEST_AGENTIC_ADS_CAMPAIGN");
    let Some(id) = id.filter(|value| CAMPAIGN_UUID.is_match(value)) else {
        return Err("TEST_AGENTIC_ADS_CAMPAIGN must be a local campaign UUID".to_string());
    };
    for name in [
        "NEXT_PUBLIC_CODEBUFF_APP_URL",
        "NEXT_PUBLIC_FREEBUFF_APP_URL",
    ] {
        if !is_loopback_url(env.get(name)) {
            return Err(format!("TEST_AGENTIC_ADS requires loopback {name}"));
        }
    }
    Ok(Some(id.to_string()))
}

pub fn local_agentic_backend_campaign(env: &LocalAgenticTestEnv) -> Result<Option<String>, String> {
    let Some(id) = local_agentic_test_campaign(env)? else {
        return Ok(None);
    };
    for name in [
        "DATABASE_URL",
        "DIRECT_DATABASE_URL",
        "NEXT_PUBLIC_CONVEX_URL",
        "REDIS_URL",
    ] {
        if !is_loopback_url(env.get(name)) {
            return Err(format!("TEST_AGENTIC_ADS requires loopback {name}"));
        }
    }
    for name in ["DATABASE_URL", "DIRECT_DATABASE_URL"] {
        let pathname = env
            .get(name)
            .and_then(|value| Url::parse(value).ok())
            .map(|url| url.path().to_string())
            .unwrap_or_default();
        if pathname != "/freebuff_agentic_test" {
            return Err(
                "TEST_AGENTIC_ADS requires the dedicated freebuff_agentic_test database"
                    .to_string(),
            );
        }
    }
    for name in ["CONVEX_DEPLOY_KEY", "CONVEX_ADMIN_KEY"] {
        if env
            .get(name)
            .is_some_and(|value| value.starts_with("prod:"))
        {
            return Err("TEST_AGENTIC_ADS refuses production Convex credentials".to_string());
        }
    }
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_check() {
        assert!(is_loopback_url(Some("http://localhost:3000")));
        assert!(is_loopback_url(Some("postgres://127.0.0.1:5432/db")));
        assert!(!is_loopback_url(Some("http://localhost:3000?x=1")));
        assert!(!is_loopback_url(Some("https://freebuff.com")));
    }

    #[test]
    fn campaign_needs_dev_loopback_and_uuid() {
        let mut env = LocalAgenticTestEnv {
            test_agentic_ads: Some("true".into()),
            test_agentic_ads_campaign: Some("123e4567-e89b-42d3-a456-426614174000".into()),
            node_env: Some("development".into()),
            next_public_cb_environment: Some("dev".into()),
            next_public_codebuff_app_url: Some("http://localhost:3000".into()),
            next_public_freebuff_app_url: Some("http://127.0.0.1:3001".into()),
            ..Default::default()
        };
        assert_eq!(
            local_agentic_test_campaign(&env).expect("campaign"),
            Some("123e4567-e89b-42d3-a456-426614174000".to_string())
        );
        env.node_env = Some("production".into());
        assert!(local_agentic_test_campaign(&env).is_err());
    }
}
