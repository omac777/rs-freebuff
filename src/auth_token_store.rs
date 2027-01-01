//! Auth token secret-store abstraction.
//!
//! Port of the store selection and cache in
//! `cli/src/utils/auth-token-store.ts`. No OS keychain backend is linked into
//! this crate yet, so resolution falls back to the credentials file.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

pub const KEYCHAIN_TIMEOUT_MS: u64 = 2_000;
pub const KEYCHAIN_TIMEOUT_MESSAGE: &str = "keychain timed out";

#[async_trait]
pub trait SecretStore: Send + Sync {
    async fn get(&self) -> Result<Option<String>, String>;
    async fn set(&self, value: &str) -> Result<(), String>;
    async fn delete(&self) -> Result<(), String>;
}

enum StoreOverride {
    Unset,
    Disabled,
    Store(Arc<dyn SecretStore>),
}

static STORE_OVERRIDE: Mutex<Option<StoreOverride>> = Mutex::new(None);
static CACHED_TOKEN: Mutex<Option<Option<String>>> = Mutex::new(None);

/// `None` = not loaded yet or no keychain; `Some(None)` = loaded, empty.
pub fn get_cached_keychain_token() -> Option<Option<String>> {
    CACHED_TOKEN
        .lock()
        .ok()
        .and_then(|cached| cached.clone())
}

pub fn set_cached_keychain_token(token: Option<Option<String>>) {
    if let Ok(mut cached) = CACHED_TOKEN.lock() {
        *cached = token;
    }
}

/// Inject a store for tests; `Some(None)` disables the keychain.
pub fn set_secret_store_for_tests(store: Option<Option<Arc<dyn SecretStore>>>) {
    if let Ok(mut override_slot) = STORE_OVERRIDE.lock() {
        *override_slot = Some(match store {
            Some(Some(store)) => StoreOverride::Store(store),
            Some(None) => StoreOverride::Disabled,
            None => StoreOverride::Unset,
        });
    }
    if let Ok(mut cached) = CACHED_TOKEN.lock() {
        *cached = None;
    }
}

/// Resolve the secret store, or None to keep the token in the file.
pub fn resolve_secret_store(
    credentials_path: &str,
    env: &BTreeMap<String, String>,
) -> Option<Arc<dyn SecretStore>> {
    let _ = credentials_path;
    if let Ok(override_slot) = STORE_OVERRIDE.lock()
        && let Some(override_value) = override_slot.as_ref()
    {
        return match override_value {
            StoreOverride::Store(store) => Some(store.clone()),
            StoreOverride::Disabled | StoreOverride::Unset => None,
        };
    }
    if env
        .get("NODE_ENV")
        .map(String::as_str)
        == Some("test")
    {
        return None;
    }
    if env
        .get("CODEBUFF_LOCAL_BUILD")
        .is_some_and(|value| value == "true")
    {
        return None;
    }
    // No OS keychain backend is linked into this crate.
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_token_and_selects_store() {
        set_secret_store_for_tests(Some(None));
        set_cached_keychain_token(Some(Some("tok".into())));
        assert_eq!(
            get_cached_keychain_token(),
            Some(Some("tok".to_string()))
        );
        let env = BTreeMap::from([("NODE_ENV".to_string(), "test".to_string())]);
        assert!(resolve_secret_store("/tmp/credentials.json", &env).is_none());
        set_secret_store_for_tests(None);
        set_cached_keychain_token(None);
    }
}
