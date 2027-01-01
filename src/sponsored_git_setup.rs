//! Local pre-paid Git setup contracts.
//! Ported from `common/src/ads/sponsored-git-setup.ts`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SponsoredGitInspection {
    GitRoot {
        canonical_root: String,
        can_initialize: bool,
    },
    EnclosingRepository {
        canonical_root: String,
        enclosing_root: String,
        can_initialize: bool,
    },
    NoRepository {
        canonical_root: String,
        can_initialize: bool,
    },
    UnbornRepository {
        canonical_root: String,
        can_initialize: bool,
    },
    GitUnavailable {
        can_initialize: bool,
    },
    BrokenRepository {
        canonical_root: String,
        can_initialize: bool,
    },
    PermissionDenied {
        #[serde(skip_serializing_if = "Option::is_none")]
        canonical_root: Option<String>,
        can_initialize: bool,
    },
    TimedOut {
        #[serde(skip_serializing_if = "Option::is_none")]
        canonical_root: Option<String>,
        can_initialize: bool,
    },
    TooManyFiles {
        canonical_root: String,
        can_initialize: bool,
    },
    UnsafePath {
        #[serde(skip_serializing_if = "Option::is_none")]
        canonical_root: Option<String>,
        can_initialize: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredGitSetupFileExclusion {
    SecretOrEnv,
    Generated,
    Dependency,
    GitMetadata,
    FreebuffMetadata,
    Ignored,
    Symlink,
    Unsupported,
    TooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SponsoredGitSetupFile {
    pub path: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<bool>,
    pub selectable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exclusion: Option<SponsoredGitSetupFileExclusion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsoredGitSetupIdentity {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredGitSetupIdentitySource {
    GitConfig,
    LocalDefault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsoredGitSetupSuggestedIdentity {
    pub name: String,
    pub email: String,
    pub source: SponsoredGitSetupIdentitySource,
}

pub const SPONSORED_GIT_SETUP_DEFAULT_IDENTITY_NAME: &str = "Freebuff User";
pub const SPONSORED_GIT_SETUP_DEFAULT_IDENTITY_EMAIL: &str =
    "freebuff@users.noreply.local";

/// Neutral identity for a machine with no Git identity configured.
pub fn sponsored_git_setup_default_identity() -> SponsoredGitSetupIdentity {
    SponsoredGitSetupIdentity {
        name: SPONSORED_GIT_SETUP_DEFAULT_IDENTITY_NAME.to_string(),
        email: SPONSORED_GIT_SETUP_DEFAULT_IDENTITY_EMAIL.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SponsoredGitSetupPreview {
    Ready {
        inspection: SponsoredGitInspection,
        token: String,
        expires_at: u64,
        canonical_root: String,
        files: Vec<SponsoredGitSetupFile>,
        identity: SponsoredGitSetupSuggestedIdentity,
    },
    NotNeeded {
        inspection: SponsoredGitInspection,
    },
    Unavailable {
        inspection: SponsoredGitInspection,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum SponsoredGitSetupApproval {
    Initialized {
        canonical_root: String,
        committed_files: Vec<String>,
        commit: String,
    },
    StalePreview {
        inspection: SponsoredGitInspection,
    },
    IdentityRequired {
        inspection: SponsoredGitInspection,
    },
    InvalidSelection {
        inspection: SponsoredGitInspection,
    },
    Unavailable {
        inspection: SponsoredGitInspection,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_identity_is_neutral() {
        let identity = sponsored_git_setup_default_identity();
        assert_eq!(identity.name, "Freebuff User");
        assert_eq!(identity.email, "freebuff@users.noreply.local");
    }

    #[test]
    fn inspection_serializes_with_camel_case_fields() {
        let value = serde_json::to_value(SponsoredGitInspection::NoRepository {
            canonical_root: "/tmp/x".to_string(),
            can_initialize: true,
        })
        .expect("serialize");
        assert_eq!(value, json!({"status": "no_repository", "canonicalRoot": "/tmp/x", "canInitialize": true}));
    }
}
