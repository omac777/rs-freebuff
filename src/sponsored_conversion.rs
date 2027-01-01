//! Sponsored conversion definitions, evidence, reports and assessment merging.
//! Ported from `common/src/ads/sponsored-conversion.ts`.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value};
use url::Url;

fn js_len(value: &str) -> usize {
    value.encode_utf16().count()
}

static SLUG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z][a-z0-9-]{0,63}$").expect("slug pattern valid")
});
static CREDENTIAL_ENV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Z][A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD)$")
        .expect("credential env pattern valid")
});
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .expect("uuid pattern valid")
});

fn strict_object<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Map<String, Value>> {
    let map = value.as_object()?;
    if map
        .keys()
        .any(|key| !keys.iter().any(|allowed| allowed == key))
    {
        return None;
    }
    Some(map)
}

fn string_with_len(value: &Value, min: usize, max: usize) -> Option<String> {
    let text = value.as_str()?;
    let len = js_len(text);
    if len < min || len > max {
        return None;
    }
    Some(text.to_string())
}

fn parse_slug(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    if !SLUG.is_match(text) {
        return None;
    }
    Some(text.to_string())
}

/// Zod `z.string().max(256).refine(value => new URL(value).protocol === 'https:'
/// && url.origin === value)`: an exact HTTPS origin with no path, query,
/// fragment, default port, user info or uppercase host.
fn parse_origin(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    if js_len(text) > 256 {
        return None;
    }
    let url = Url::parse(text).ok()?;
    if url.scheme() != "https" || url.origin().ascii_serialization() != text {
        return None;
    }
    Some(text.to_string())
}

fn parse_uuid(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    if !UUID.is_match(text) {
        return None;
    }
    Some(text.to_string())
}

fn parse_nonnegative_int(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_i64() {
        return (number >= 0).then_some(number);
    }
    if let Some(number) = value.as_u64() {
        return i64::try_from(number).ok();
    }
    let number = value.as_f64()?;
    if number.is_finite()
        && number >= 0.0
        && number.fract() == 0.0
        && number <= i64::MAX as f64
    {
        Some(number as i64)
    } else {
        None
    }
}

fn parse_bool(value: &Value) -> Option<bool> {
    value.as_bool()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionClaim {
    NewAccount,
    NewApiKey,
    SignedIn,
    ProductDownload,
}

impl ConversionClaim {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NewAccount => "new_account",
            Self::NewApiKey => "new_api_key",
            Self::SignedIn => "signed_in",
            Self::ProductDownload => "product_download",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "new_account" => Some(Self::NewAccount),
            "new_api_key" => Some(Self::NewApiKey),
            "signed_in" => Some(Self::SignedIn),
            "product_download" => Some(Self::ProductDownload),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyConversionCriterion {
    pub id: String,
    pub claim: ConversionClaim,
    pub origin: String,
    pub created_at_selector: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyConversionDefinition {
    pub id: String,
    pub version: u8,
    pub goal: String,
    pub criteria: Vec<LegacyConversionCriterion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentNewAccountCriterion {
    pub id: String,
    pub claim: ConversionClaim,
    pub origin: String,
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentNewApiKeyCriterion {
    pub id: String,
    pub claim: ConversionClaim,
    pub origin: String,
    pub instructions: String,
    pub credential_env: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum AgentConversionCriterion {
    NewAccount(AgentNewAccountCriterion),
    NewApiKey(AgentNewApiKeyCriterion),
}

impl AgentConversionCriterion {
    pub fn id(&self) -> &str {
        match self {
            Self::NewAccount(criterion) => &criterion.id,
            Self::NewApiKey(criterion) => &criterion.id,
        }
    }

    pub fn origin(&self) -> &str {
        match self {
            Self::NewAccount(criterion) => &criterion.origin,
            Self::NewApiKey(criterion) => &criterion.origin,
        }
    }

    pub fn claim(&self) -> ConversionClaim {
        match self {
            Self::NewAccount(_) => ConversionClaim::NewAccount,
            Self::NewApiKey(_) => ConversionClaim::NewApiKey,
        }
    }

    pub fn instructions(&self) -> &str {
        match self {
            Self::NewAccount(criterion) => &criterion.instructions,
            Self::NewApiKey(criterion) => &criterion.instructions,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConversionDefinition {
    pub id: String,
    pub version: u8,
    pub goal: String,
    pub criteria: Vec<AgentConversionCriterion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SimpleProduct {
    Cli,
    Sdk,
}

impl SimpleProduct {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "cli" => Some(Self::Cli),
            "sdk" => Some(Self::Sdk),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleSignedInCriterion {
    pub id: String,
    pub claim: ConversionClaim,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleNewApiKeyCriterion {
    pub id: String,
    pub claim: ConversionClaim,
    pub origin: String,
    pub credential_env: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleProductDownloadCriterion {
    pub id: String,
    pub claim: ConversionClaim,
    pub origin: String,
    pub product: SimpleProduct,
    pub package: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum SimpleConversionCriterion {
    SignedIn(SimpleSignedInCriterion),
    NewApiKey(SimpleNewApiKeyCriterion),
    ProductDownload(SimpleProductDownloadCriterion),
}

impl SimpleConversionCriterion {
    pub fn id(&self) -> &str {
        match self {
            Self::SignedIn(criterion) => &criterion.id,
            Self::NewApiKey(criterion) => &criterion.id,
            Self::ProductDownload(criterion) => &criterion.id,
        }
    }

    pub fn origin(&self) -> &str {
        match self {
            Self::SignedIn(criterion) => &criterion.origin,
            Self::NewApiKey(criterion) => &criterion.origin,
            Self::ProductDownload(criterion) => &criterion.origin,
        }
    }

    pub fn claim(&self) -> ConversionClaim {
        match self {
            Self::SignedIn(_) => ConversionClaim::SignedIn,
            Self::NewApiKey(_) => ConversionClaim::NewApiKey,
            Self::ProductDownload(_) => ConversionClaim::ProductDownload,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleConversionDefinition {
    pub id: String,
    pub version: u8,
    pub goal: String,
    pub criteria: Vec<SimpleConversionCriterion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ConversionDefinition {
    Simple(SimpleConversionDefinition),
    Legacy(LegacyConversionDefinition),
    Agent(AgentConversionDefinition),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConversionCriterionView<'a> {
    pub id: &'a str,
    pub claim: ConversionClaim,
    pub origin: &'a str,
}

impl ConversionDefinition {
    pub fn id(&self) -> &str {
        match self {
            Self::Simple(definition) => &definition.id,
            Self::Legacy(definition) => &definition.id,
            Self::Agent(definition) => &definition.id,
        }
    }

    pub fn version(&self) -> u8 {
        match self {
            Self::Simple(definition) => definition.version,
            Self::Legacy(definition) => definition.version,
            Self::Agent(definition) => definition.version,
        }
    }

    pub fn goal(&self) -> &str {
        match self {
            Self::Simple(definition) => &definition.goal,
            Self::Legacy(definition) => &definition.goal,
            Self::Agent(definition) => &definition.goal,
        }
    }

    pub fn criteria(&self) -> Vec<ConversionCriterionView<'_>> {
        match self {
            Self::Simple(definition) => definition
                .criteria
                .iter()
                .map(|criterion| ConversionCriterionView {
                    id: criterion.id(),
                    claim: criterion.claim(),
                    origin: criterion.origin(),
                })
                .collect(),
            Self::Legacy(definition) => definition
                .criteria
                .iter()
                .map(|criterion| ConversionCriterionView {
                    id: &criterion.id,
                    claim: criterion.claim,
                    origin: &criterion.origin,
                })
                .collect(),
            Self::Agent(definition) => definition
                .criteria
                .iter()
                .map(|criterion| ConversionCriterionView {
                    id: criterion.id(),
                    claim: criterion.claim(),
                    origin: criterion.origin(),
                })
                .collect(),
        }
    }

    fn criterion(&self, id: &str) -> Option<ConversionCriterionView<'_>> {
        self.criteria().into_iter().find(|criterion| criterion.id == id)
    }
}

fn parse_legacy_criterion(value: &Value) -> Option<LegacyConversionCriterion> {
    let map = strict_object(value, &["id", "claim", "origin", "createdAtSelector"])?;
    let id = parse_slug(map.get("id")?)?;
    let claim = match map.get("claim")?.as_str()? {
        "new_account" => ConversionClaim::NewAccount,
        "new_api_key" => ConversionClaim::NewApiKey,
        _ => return None,
    };
    let origin = parse_origin(map.get("origin")?)?;
    let created_at_selector = string_with_len(map.get("createdAtSelector")?, 1, 160)?;
    Some(LegacyConversionCriterion {
        id,
        claim,
        origin,
        created_at_selector,
    })
}

fn parse_agent_criterion(value: &Value) -> Option<AgentConversionCriterion> {
    let claim = value.as_object()?.get("claim")?.as_str()?;
    match claim {
        "new_account" => {
            let map =
                strict_object(value, &["id", "claim", "origin", "instructions"])?;
            let id = parse_slug(map.get("id")?)?;
            let origin = parse_origin(map.get("origin")?)?;
            let instructions = string_with_len(map.get("instructions")?, 1, 600)?;
            Some(AgentConversionCriterion::NewAccount(
                AgentNewAccountCriterion {
                    id,
                    claim: ConversionClaim::NewAccount,
                    origin,
                    instructions,
                },
            ))
        }
        "new_api_key" => {
            let map = strict_object(
                value,
                &["id", "claim", "origin", "instructions", "credentialEnv"],
            )?;
            let id = parse_slug(map.get("id")?)?;
            let origin = parse_origin(map.get("origin")?)?;
            let instructions = string_with_len(map.get("instructions")?, 1, 600)?;
            let credential_env = map.get("credentialEnv")?.as_str()?;
            if !CREDENTIAL_ENV.is_match(credential_env) {
                return None;
            }
            Some(AgentConversionCriterion::NewApiKey(
                AgentNewApiKeyCriterion {
                    id,
                    claim: ConversionClaim::NewApiKey,
                    origin,
                    instructions,
                    credential_env: credential_env.to_string(),
                },
            ))
        }
        _ => None,
    }
}

fn parse_simple_criterion(value: &Value) -> Option<SimpleConversionCriterion> {
    let claim = value.as_object()?.get("claim")?.as_str()?;
    match claim {
        "signed_in" => {
            let map = strict_object(value, &["id", "claim", "origin"])?;
            if map.get("id")?.as_str()? != "sign-in" {
                return None;
            }
            let origin = parse_origin(map.get("origin")?)?;
            Some(SimpleConversionCriterion::SignedIn(
                SimpleSignedInCriterion {
                    id: "sign-in".to_string(),
                    claim: ConversionClaim::SignedIn,
                    origin,
                },
            ))
        }
        "new_api_key" => {
            let map =
                strict_object(value, &["id", "claim", "origin", "credentialEnv"])?;
            if map.get("id")?.as_str()? != "api-key" {
                return None;
            }
            let origin = parse_origin(map.get("origin")?)?;
            let credential_env = map.get("credentialEnv")?.as_str()?;
            if !CREDENTIAL_ENV.is_match(credential_env) {
                return None;
            }
            Some(SimpleConversionCriterion::NewApiKey(
                SimpleNewApiKeyCriterion {
                    id: "api-key".to_string(),
                    claim: ConversionClaim::NewApiKey,
                    origin,
                    credential_env: credential_env.to_string(),
                },
            ))
        }
        "product_download" => {
            let map = strict_object(
                value,
                &["id", "claim", "origin", "product", "package"],
            )?;
            if map.get("id")?.as_str()? != "product-download" {
                return None;
            }
            let origin = parse_origin(map.get("origin")?)?;
            let product = SimpleProduct::parse(map.get("product")?.as_str()?)?;
            let package = string_with_len(map.get("package")?, 1, 214)?;
            Some(SimpleConversionCriterion::ProductDownload(
                SimpleProductDownloadCriterion {
                    id: "product-download".to_string(),
                    claim: ConversionClaim::ProductDownload,
                    origin,
                    product,
                    package,
                },
            ))
        }
        _ => None,
    }
}

fn unique_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> bool {
    let mut seen = HashSet::new();
    ids.into_iter().all(|id| seen.insert(id))
}

fn parse_simple_definition(value: &Value) -> Option<SimpleConversionDefinition> {
    let map = strict_object(value, &["id", "version", "goal", "criteria"])?;
    if map.get("id")?.as_str()? != "onboarding" {
        return None;
    }
    if parse_nonnegative_int(map.get("version")?)? != 3 {
        return None;
    }
    if map.get("goal")?.as_str()? != "Verify product onboarding" {
        return None;
    }
    let items = map.get("criteria")?.as_array()?;
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let criteria: Vec<SimpleConversionCriterion> = items
        .iter()
        .map(parse_simple_criterion)
        .collect::<Option<_>>()?;
    if !unique_ids(criteria.iter().map(|criterion| criterion.id())) {
        return None;
    }
    if criteria
        .iter()
        .filter(|criterion| criterion.claim() != ConversionClaim::SignedIn)
        .count()
        > 1
    {
        return None;
    }
    Some(SimpleConversionDefinition {
        id: "onboarding".to_string(),
        version: 3,
        goal: "Verify product onboarding".to_string(),
        criteria,
    })
}

fn parse_legacy_definition(value: &Value) -> Option<LegacyConversionDefinition> {
    let map = strict_object(value, &["id", "version", "goal", "criteria"])?;
    let id = parse_slug(map.get("id")?)?;
    if parse_nonnegative_int(map.get("version")?)? != 1 {
        return None;
    }
    let goal = string_with_len(map.get("goal")?, 1, 400)?;
    let items = map.get("criteria")?.as_array()?;
    if items.is_empty() || items.len() > 4 {
        return None;
    }
    let criteria: Vec<LegacyConversionCriterion> = items
        .iter()
        .map(parse_legacy_criterion)
        .collect::<Option<_>>()?;
    if !unique_ids(criteria.iter().map(|criterion| criterion.id.as_str())) {
        return None;
    }
    Some(LegacyConversionDefinition {
        id,
        version: 1,
        goal,
        criteria,
    })
}

fn parse_agent_definition(value: &Value) -> Option<AgentConversionDefinition> {
    let map = strict_object(value, &["id", "version", "goal", "criteria"])?;
    let id = parse_slug(map.get("id")?)?;
    if parse_nonnegative_int(map.get("version")?)? != 2 {
        return None;
    }
    let goal = string_with_len(map.get("goal")?, 1, 400)?;
    let items = map.get("criteria")?.as_array()?;
    if items.is_empty() || items.len() > 4 {
        return None;
    }
    let criteria: Vec<AgentConversionCriterion> = items
        .iter()
        .map(parse_agent_criterion)
        .collect::<Option<_>>()?;
    if !unique_ids(criteria.iter().map(|criterion| criterion.id())) {
        return None;
    }
    Some(AgentConversionDefinition {
        id,
        version: 2,
        goal,
        criteria,
    })
}

/// `conversionDefinitionSchema`: simple v3, legacy v1 or agent v2.
pub fn parse_conversion_definition(value: &Value) -> Option<ConversionDefinition> {
    if let Some(definition) = parse_simple_definition(value) {
        return Some(ConversionDefinition::Simple(definition));
    }
    if let Some(definition) = parse_legacy_definition(value) {
        return Some(ConversionDefinition::Legacy(definition));
    }
    parse_agent_definition(value).map(ConversionDefinition::Agent)
}

pub fn valid_conversion_basis(claim: &str, basis: &str) -> bool {
    if claim == "signed_in" {
        return basis == "authenticated_session";
    }
    if claim == "product_download" {
        return basis == "installation_verified";
    }
    basis == "creation_metadata"
        || basis
            == (if claim == "new_account" {
                "signup_completion"
            } else {
                "key_creation"
            })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentBasis {
    AuthenticatedSession,
    InstallationVerified,
    SignupCompletion,
    KeyCreation,
    CreationMetadata,
    ExistingResource,
    InsufficientEvidence,
}

impl AgentBasis {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AuthenticatedSession => "authenticated_session",
            Self::InstallationVerified => "installation_verified",
            Self::SignupCompletion => "signup_completion",
            Self::KeyCreation => "key_creation",
            Self::CreationMetadata => "creation_metadata",
            Self::ExistingResource => "existing_resource",
            Self::InsufficientEvidence => "insufficient_evidence",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "authenticated_session" => Some(Self::AuthenticatedSession),
            "installation_verified" => Some(Self::InstallationVerified),
            "signup_completion" => Some(Self::SignupCompletion),
            "key_creation" => Some(Self::KeyCreation),
            "creation_metadata" => Some(Self::CreationMetadata),
            "existing_resource" => Some(Self::ExistingResource),
            "insufficient_evidence" => Some(Self::InsufficientEvidence),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConversionInputCriterion {
    pub criterion_id: String,
    pub snapshot_id: String,
    pub verdict: ConversionVerdict,
    pub basis: AgentBasis,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConversionInput {
    pub criteria: Vec<AgentConversionInputCriterion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionVerdict {
    Satisfied,
    Inconclusive,
}

impl ConversionVerdict {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "satisfied" => Some(Self::Satisfied),
            "inconclusive" => Some(Self::Inconclusive),
            _ => None,
        }
    }
}

fn parse_agent_conversion_input_criterion(
    value: &Value,
) -> Option<AgentConversionInputCriterion> {
    let map = strict_object(value, &["criterionId", "snapshotId", "verdict", "basis"])?;
    let criterion_id = parse_slug(map.get("criterionId")?)?;
    let snapshot_id = parse_uuid(map.get("snapshotId")?)?;
    let verdict = ConversionVerdict::parse(map.get("verdict")?.as_str()?)?;
    let basis = AgentBasis::parse(map.get("basis")?.as_str()?)?;
    Some(AgentConversionInputCriterion {
        criterion_id,
        snapshot_id,
        verdict,
        basis,
    })
}

/// `agentConversionInputSchema`: model-supplied decisions only.
pub fn parse_agent_conversion_input(value: &Value) -> Option<AgentConversionInput> {
    let map = strict_object(value, &["criteria"])?;
    let items = map.get("criteria")?.as_array()?;
    if items.is_empty() || items.len() > 4 {
        return None;
    }
    let criteria: Vec<AgentConversionInputCriterion> = items
        .iter()
        .map(parse_agent_conversion_input_criterion)
        .collect::<Option<_>>()?;
    Some(AgentConversionInput { criteria })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionEvidenceSource {
    BrowserMetadata,
    AgentBrowser,
    AgentInstall,
}

impl ConversionEvidenceSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BrowserMetadata => "browser_metadata",
            Self::AgentBrowser => "agent_browser",
            Self::AgentInstall => "agent_install",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "browser_metadata" => Some(Self::BrowserMetadata),
            "agent_browser" => Some(Self::AgentBrowser),
            "agent_install" => Some(Self::AgentInstall),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyConversionEvidence {
    pub criterion_id: String,
    pub source: ConversionEvidenceSource,
    pub origin: String,
    pub observed_at: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConversionEvidence {
    pub criterion_id: String,
    pub source: ConversionEvidenceSource,
    pub origin: String,
    pub observed_at: i64,
    pub verdict: ConversionVerdict,
    pub basis: AgentBasis,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_credential_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installation_verified: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ConversionEvidence {
    Legacy(LegacyConversionEvidence),
    Agent(AgentConversionEvidence),
}

impl ConversionEvidence {
    pub fn criterion_id(&self) -> &str {
        match self {
            Self::Legacy(evidence) => &evidence.criterion_id,
            Self::Agent(evidence) => &evidence.criterion_id,
        }
    }

    pub fn source(&self) -> ConversionEvidenceSource {
        match self {
            Self::Legacy(evidence) => evidence.source,
            Self::Agent(evidence) => evidence.source,
        }
    }

    pub fn origin(&self) -> &str {
        match self {
            Self::Legacy(evidence) => &evidence.origin,
            Self::Agent(evidence) => &evidence.origin,
        }
    }

    pub fn observed_at(&self) -> i64 {
        match self {
            Self::Legacy(evidence) => evidence.observed_at,
            Self::Agent(evidence) => evidence.observed_at,
        }
    }

    pub fn verdict(&self) -> Option<ConversionVerdict> {
        match self {
            Self::Legacy(_) => None,
            Self::Agent(evidence) => Some(evidence.verdict),
        }
    }

    pub fn basis(&self) -> Option<AgentBasis> {
        match self {
            Self::Legacy(_) => None,
            Self::Agent(evidence) => Some(evidence.basis),
        }
    }
}

fn parse_legacy_evidence(value: &Value) -> Option<LegacyConversionEvidence> {
    let map =
        strict_object(value, &["criterionId", "source", "origin", "observedAt", "createdAt"])?;
    let criterion_id = parse_slug(map.get("criterionId")?)?;
    let source = ConversionEvidenceSource::parse(map.get("source")?.as_str()?)?;
    if source != ConversionEvidenceSource::BrowserMetadata {
        return None;
    }
    let origin = parse_origin(map.get("origin")?)?;
    let observed_at = parse_nonnegative_int(map.get("observedAt")?)?;
    let created_at = parse_nonnegative_int(map.get("createdAt")?)?;
    Some(LegacyConversionEvidence {
        criterion_id,
        source,
        origin,
        observed_at,
        created_at,
    })
}

fn parse_agent_evidence(value: &Value) -> Option<AgentConversionEvidence> {
    let map = strict_object(
        value,
        &[
            "criterionId",
            "source",
            "origin",
            "observedAt",
            "verdict",
            "basis",
            "projectCredentialAvailable",
            "installationVerified",
        ],
    )?;
    let criterion_id = parse_slug(map.get("criterionId")?)?;
    let source = ConversionEvidenceSource::parse(map.get("source")?.as_str()?)?;
    if source == ConversionEvidenceSource::BrowserMetadata {
        return None;
    }
    let origin = parse_origin(map.get("origin")?)?;
    let observed_at = parse_nonnegative_int(map.get("observedAt")?)?;
    let verdict = ConversionVerdict::parse(map.get("verdict")?.as_str()?)?;
    let basis = AgentBasis::parse(map.get("basis")?.as_str()?)?;
    let project_credential_available = match map.get("projectCredentialAvailable") {
        None => None,
        Some(value) => Some(parse_bool(value)?),
    };
    let installation_verified = match map.get("installationVerified") {
        None => None,
        Some(value) => Some(parse_bool(value)?),
    };
    Some(AgentConversionEvidence {
        criterion_id,
        source,
        origin,
        observed_at,
        verdict,
        basis,
        project_credential_available,
        installation_verified,
    })
}

fn parse_conversion_evidence(value: &Value) -> Option<ConversionEvidence> {
    if let Some(evidence) = parse_legacy_evidence(value) {
        return Some(ConversionEvidence::Legacy(evidence));
    }
    parse_agent_evidence(value).map(ConversionEvidence::Agent)
}

pub const CONVERSION_DIRECTIVE: &str = "conversion-definition: ";

/// `conversionToolsVersion` is a capability marker, not a version floor.
pub const SPONSORED_CONVERSION_TOOLS_VERSION: u8 = 2;

/// Whether an untrusted `conversionToolsVersion` value says the client has the
/// original browser tools (set 1) or newer.
pub fn client_has_sponsored_conversion_tools(value: &Value) -> bool {
    let Some(number) = value.as_f64() else {
        return false;
    };
    number.is_finite() && number.fract() == 0.0 && number >= 1.0
}

/// How long after Accept a run can still produce evidence.
pub const CONVERSION_EVIDENCE_WINDOW_MS: i64 = 25 * 60 * 60_000;
/// Tolerated clock disagreement between the reporting client and the server.
pub const CONVERSION_CLOCK_SKEW_MS: i64 = 5 * 60_000;

pub fn conversion_definition_from_procedure(
    procedure: Option<&str>,
) -> Option<ConversionDefinition> {
    let lines: Vec<&str> = procedure
        .map(|text| {
            text.split('\n')
                .filter(|line| line.starts_with(CONVERSION_DIRECTIVE))
                .collect()
        })
        .unwrap_or_default();
    if lines.len() != 1 || js_len(lines[0]) > 4096 {
        return None;
    }
    let json = lines[0].strip_prefix(CONVERSION_DIRECTIVE)?;
    let value: Value = serde_json::from_str(json).ok()?;
    parse_conversion_definition(&value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UserAnswer {
    Confirmed,
    Declined,
    Unknown,
}

impl UserAnswer {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "confirmed" => Some(Self::Confirmed),
            "declined" => Some(Self::Declined),
            "unknown" => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionLifecycle {
    Pending,
    Completed,
    Interrupted,
    TimedOut,
}

impl ConversionLifecycle {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "completed" => Some(Self::Completed),
            "interrupted" => Some(Self::Interrupted),
            "timed_out" => Some(Self::TimedOut),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionReason {
    AwaitingUser,
    UserDeclined,
    NotAssessed,
    BrowserUnavailable,
    TabClosed,
    OriginMismatch,
    MetadataMissing,
    InsufficientEvidence,
    ProjectKeyMissing,
    ExistingResource,
    CriteriaSatisfied,
    Interrupted,
    TimedOut,
}

impl ConversionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingUser => "awaiting_user",
            Self::UserDeclined => "user_declined",
            Self::NotAssessed => "not_assessed",
            Self::BrowserUnavailable => "browser_unavailable",
            Self::TabClosed => "tab_closed",
            Self::OriginMismatch => "origin_mismatch",
            Self::MetadataMissing => "metadata_missing",
            Self::InsufficientEvidence => "insufficient_evidence",
            Self::ProjectKeyMissing => "project_key_missing",
            Self::ExistingResource => "existing_resource",
            Self::CriteriaSatisfied => "criteria_satisfied",
            Self::Interrupted => "interrupted",
            Self::TimedOut => "timed_out",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "awaiting_user" => Some(Self::AwaitingUser),
            "user_declined" => Some(Self::UserDeclined),
            "not_assessed" => Some(Self::NotAssessed),
            "browser_unavailable" => Some(Self::BrowserUnavailable),
            "tab_closed" => Some(Self::TabClosed),
            "origin_mismatch" => Some(Self::OriginMismatch),
            "metadata_missing" => Some(Self::MetadataMissing),
            "insufficient_evidence" => Some(Self::InsufficientEvidence),
            "project_key_missing" => Some(Self::ProjectKeyMissing),
            "existing_resource" => Some(Self::ExistingResource),
            "criteria_satisfied" => Some(Self::CriteriaSatisfied),
            "interrupted" => Some(Self::Interrupted),
            "timed_out" => Some(Self::TimedOut),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionReport {
    pub user_answer: UserAnswer,
    pub lifecycle: ConversionLifecycle,
    pub reason: ConversionReason,
    pub evidence: Vec<ConversionEvidence>,
}

/// `conversionReportSchema`: strict; no prose, credentials or identities.
pub fn parse_conversion_report(value: &Value) -> Option<ConversionReport> {
    let map = strict_object(value, &["userAnswer", "lifecycle", "reason", "evidence"])?;
    let user_answer = UserAnswer::parse(map.get("userAnswer")?.as_str()?)?;
    let lifecycle = ConversionLifecycle::parse(map.get("lifecycle")?.as_str()?)?;
    let reason = ConversionReason::parse(map.get("reason")?.as_str()?)?;
    let items = map.get("evidence")?.as_array()?;
    if items.len() > 4 {
        return None;
    }
    let evidence: Vec<ConversionEvidence> = items
        .iter()
        .map(parse_conversion_evidence)
        .collect::<Option<_>>()?;
    Some(ConversionReport {
        user_answer,
        lifecycle,
        reason,
        evidence,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionAssessmentStatus {
    NotAssessed,
    Inconclusive,
    Satisfied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversionAssessment {
    pub definition: ConversionDefinition,
    pub accepted_at: i64,
    pub updated_at: i64,
    pub user_answer: UserAnswer,
    pub lifecycle: ConversionLifecycle,
    pub reason: ConversionReason,
    pub evidence: Vec<ConversionEvidence>,
    pub assessment: ConversionAssessmentStatus,
}

pub fn pending_conversion(definition: ConversionDefinition, accepted_at: i64) -> ConversionAssessment {
    ConversionAssessment {
        definition,
        accepted_at,
        updated_at: accepted_at,
        user_answer: UserAnswer::Unknown,
        lifecycle: ConversionLifecycle::Pending,
        reason: ConversionReason::AwaitingUser,
        evidence: Vec::new(),
        assessment: ConversionAssessmentStatus::NotAssessed,
    }
}

pub const WEAK_REPORT_REASONS: [ConversionReason; 4] = [
    ConversionReason::AwaitingUser,
    ConversionReason::NotAssessed,
    ConversionReason::Interrupted,
    ConversionReason::TimedOut,
];

pub const INCONCLUSIVE_REPORT_REASONS: [ConversionReason; 8] = [
    ConversionReason::BrowserUnavailable,
    ConversionReason::TabClosed,
    ConversionReason::OriginMismatch,
    ConversionReason::MetadataMissing,
    ConversionReason::InsufficientEvidence,
    ConversionReason::ProjectKeyMissing,
    ConversionReason::ExistingResource,
    ConversionReason::CriteriaSatisfied,
];

/// Merge one report into a run's assessment. Retries and later weaker reports
/// cannot erase observed evidence.
pub fn merge_conversion_report(
    current: &ConversionAssessment,
    report: &ConversionReport,
    now: i64,
) -> ConversionAssessment {
    let mut evidence = current.evidence.clone();
    for item in &report.evidence {
        let Some(criterion) = current.definition.criterion(item.criterion_id()) else {
            continue;
        };
        if criterion.origin != item.origin() {
            continue;
        }
        let observed_at = item.observed_at();
        if observed_at < current.accepted_at - CONVERSION_CLOCK_SKEW_MS
            || observed_at > now + CONVERSION_CLOCK_SKEW_MS
            || observed_at
                > current.accepted_at
                    + CONVERSION_EVIDENCE_WINDOW_MS
                    + CONVERSION_CLOCK_SKEW_MS
        {
            continue;
        }
        match item {
            ConversionEvidence::Legacy(legacy) => {
                if current.definition.version() != 1
                    || legacy.created_at < current.accepted_at
                    || legacy.created_at > observed_at + CONVERSION_CLOCK_SKEW_MS
                {
                    continue;
                }
            }
            ConversionEvidence::Agent(agent) => {
                if current.definition.version() == 1 {
                    continue;
                }
                if (criterion.claim == ConversionClaim::ProductDownload)
                    != (agent.source == ConversionEvidenceSource::AgentInstall)
                {
                    continue;
                }
                if agent.verdict == ConversionVerdict::Satisfied {
                    let effective_answer = if current.user_answer == UserAnswer::Unknown {
                        report.user_answer
                    } else {
                        current.user_answer
                    };
                    if (criterion.claim != ConversionClaim::ProductDownload
                        && effective_answer != UserAnswer::Confirmed)
                        || !valid_conversion_basis(criterion.claim.as_str(), agent.basis.as_str())
                        || (if criterion.claim == ConversionClaim::ProductDownload {
                            agent.source != ConversionEvidenceSource::AgentInstall
                                || agent.installation_verified != Some(true)
                        } else {
                            agent.source != ConversionEvidenceSource::AgentBrowser
                        })
                        || (criterion.claim == ConversionClaim::NewApiKey
                            && agent.project_credential_available != Some(true))
                    {
                        continue;
                    }
                }
            }
        }
        let prior_index = evidence
            .iter()
            .position(|stored| stored.criterion_id() == item.criterion_id());
        let should_store = match prior_index {
            None => true,
            Some(index) => {
                let prior = &evidence[index];
                prior.source() != ConversionEvidenceSource::BrowserMetadata
                    && prior.verdict() != Some(ConversionVerdict::Satisfied)
            }
        };
        if should_store {
            match prior_index {
                Some(index) => evidence[index] = item.clone(),
                None => evidence.push(item.clone()),
            }
        }
    }
    let satisfied = current.definition.criteria().into_iter().all(|criterion| {
        evidence
            .iter()
            .find(|stored| stored.criterion_id() == criterion.id)
            .is_some_and(|stored| {
                stored.source() == ConversionEvidenceSource::BrowserMetadata
                    || stored.verdict() == Some(ConversionVerdict::Satisfied)
            })
    });
    let user_answer = if current.user_answer == UserAnswer::Unknown {
        report.user_answer
    } else {
        current.user_answer
    };
    let lifecycle = if satisfied {
        ConversionLifecycle::Completed
    } else if current.lifecycle != ConversionLifecycle::Pending
        && report.lifecycle == ConversionLifecycle::Pending
    {
        current.lifecycle
    } else {
        report.lifecycle
    };
    let reason = if satisfied {
        ConversionReason::CriteriaSatisfied
    } else if report.reason == ConversionReason::CriteriaSatisfied {
        if current.definition.version() != 1 {
            ConversionReason::InsufficientEvidence
        } else {
            ConversionReason::MetadataMissing
        }
    } else if current.assessment == ConversionAssessmentStatus::Inconclusive
        && WEAK_REPORT_REASONS.contains(&report.reason)
    {
        current.reason
    } else {
        report.reason
    };
    let assessment = if satisfied {
        ConversionAssessmentStatus::Satisfied
    } else if INCONCLUSIVE_REPORT_REASONS.contains(&report.reason) {
        ConversionAssessmentStatus::Inconclusive
    } else {
        current.assessment
    };
    ConversionAssessment {
        definition: current.definition.clone(),
        accepted_at: current.accepted_at,
        updated_at: now,
        user_answer,
        lifecycle,
        reason,
        evidence,
        assessment,
    }
}

/// Criterion ids whose evidence `merged` did not keep. Evidence outranked by a
/// stronger item already stored is not listed.
pub fn rejected_conversion_evidence(
    merged: &ConversionAssessment,
    report: &ConversionReport,
) -> Vec<String> {
    let mut rejected: Vec<String> = Vec::new();
    for item in &report.evidence {
        let Some(kept) = merged
            .evidence
            .iter()
            .find(|stored| stored.criterion_id() == item.criterion_id())
        else {
            if !rejected.iter().any(|id| id == item.criterion_id()) {
                rejected.push(item.criterion_id().to_string());
            }
            continue;
        };
        if kept.source() == item.source() && kept.observed_at() == item.observed_at() {
            continue;
        }
        let stronger = kept.source() == ConversionEvidenceSource::BrowserMetadata
            || kept.verdict() == Some(ConversionVerdict::Satisfied);
        if !stronger && !rejected.iter().any(|id| id == item.criterion_id()) {
            rejected.push(item.criterion_id().to_string());
        }
    }
    rejected
}

/// Parse the host's fixed browser response; unexpected page fields are dropped.
pub fn browser_conversion_report(
    current: &ConversionAssessment,
    raw: &Value,
    now: i64,
) -> ConversionReport {
    let mut base = ConversionReport {
        user_answer: current.user_answer,
        lifecycle: ConversionLifecycle::Completed,
        reason: ConversionReason::MetadataMissing,
        evidence: Vec::new(),
    };
    if current.definition.version() != 1 {
        return base;
    }
    let Some(map) = raw.as_object() else {
        return base;
    };
    let Some(origin) = map.get("origin").and_then(Value::as_str) else {
        return base;
    };
    let Some(observations) = map.get("observations").and_then(Value::as_array) else {
        return base;
    };
    if observations.len() > 4 {
        return base;
    }
    let mut parsed: Vec<(String, Option<i64>)> = Vec::new();
    for observation in observations {
        let Some(observation) = observation.as_object() else {
            return base;
        };
        let Some(criterion_id) = observation.get("criterionId").and_then(parse_slug) else {
            return base;
        };
        let created_at = match observation.get("createdAt") {
            Some(Value::Null) => None,
            Some(value) => match parse_nonnegative_int(value) {
                Some(number) => Some(number),
                None => return base,
            },
            None => return base,
        };
        parsed.push((criterion_id, created_at));
    }
    if !current
        .definition
        .criteria()
        .iter()
        .any(|criterion| criterion.origin == origin)
    {
        base.reason = ConversionReason::OriginMismatch;
        return base;
    }
    for criterion in current.definition.criteria() {
        let observation = parsed
            .iter()
            .find(|(criterion_id, _)| criterion_id == criterion.id);
        let Some((_, Some(created_at))) = observation else {
            continue;
        };
        if criterion.origin != origin {
            continue;
        }
        if *created_at < current.accepted_at {
            base.reason = ConversionReason::ExistingResource;
            continue;
        }
        if *created_at > now {
            continue;
        }
        base.evidence.push(ConversionEvidence::Legacy(
            LegacyConversionEvidence {
                criterion_id: criterion.id.to_string(),
                source: ConversionEvidenceSource::BrowserMetadata,
                origin: criterion.origin.to_string(),
                observed_at: now,
                created_at: *created_at,
            },
        ));
    }
    if base.evidence.len() == current.definition.criteria().len() {
        base.reason = ConversionReason::CriteriaSatisfied;
    }
    base
}

/// Missing reports remain measurable after a crash; no timer implies a decline.
pub fn effective_conversion(current: &ConversionAssessment, now: i64) -> ConversionAssessment {
    if current.lifecycle != ConversionLifecycle::Pending
        || now <= current.accepted_at + CONVERSION_EVIDENCE_WINDOW_MS
    {
        return current.clone();
    }
    ConversionAssessment {
        lifecycle: ConversionLifecycle::TimedOut,
        reason: if current.assessment == ConversionAssessmentStatus::Satisfied {
            current.reason
        } else {
            ConversionReason::TimedOut
        },
        ..current.clone()
    }
}

/// Fixed, read-only DOM extraction. No model-provided JS and no arbitrary page
/// text crosses the bridge.
pub fn conversion_browser_expression(
    definition: &ConversionDefinition,
) -> Result<String, &'static str> {
    let ConversionDefinition::Legacy(legacy) = definition else {
        return Err("Agent definitions require browser inspection");
    };
    let criteria =
        serde_json::to_string(&legacy.criteria).map_err(|_| "criteria serialize failed")?;
    Ok(format!(
        "(() => {{\n    const criteria = {criteria};\n    return {{ origin: location.origin, observations: criteria.filter(c => c.origin === location.origin).map(c => {{\n      const nodes = Array.from(document.querySelectorAll(c.createdAtSelector)).slice(0, 20);\n      const times = nodes.filter(n => n.getClientRects().length > 0 && getComputedStyle(n).visibility !== 'hidden')\n        .map(n => (n.getAttribute('datetime') || n.textContent || '').trim())\n        .filter(t => /^\\d{{4}}-\\d{{2}}-\\d{{2}}T\\d{{2}}:\\d{{2}}:\\d{{2}}(?:\\.\\d{{1,3}})?Z$/.test(t))\n        .map(t => Date.parse(t)).filter(t => Number.isFinite(t));\n      return {{ criterionId: c.id, createdAt: times.length ? Math.max(...times) : null }};\n    }}) }};\n  }})()"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const START: i64 = 1_790_000_000_000;

    fn legacy_definition() -> ConversionDefinition {
        parse_conversion_definition(&json!({
            "id": "signup-key",
            "version": 1,
            "goal": "Create a new account and key",
            "criteria": [
                {
                    "id": "account",
                    "claim": "new_account",
                    "origin": "https://acme.example",
                    "createdAtSelector": "#account-created"
                },
                {
                    "id": "key",
                    "claim": "new_api_key",
                    "origin": "https://acme.example",
                    "createdAtSelector": ".key-created"
                }
            ]
        }))
        .expect("legacy definition parses")
    }

    fn report(overrides: Value) -> ConversionReport {
        let mut value = json!({
            "userAnswer": "confirmed",
            "lifecycle": "completed",
            "reason": "not_assessed",
            "evidence": []
        });
        if let (Some(target), Some(source)) = (value.as_object_mut(), overrides.as_object()) {
            for (key, item) in source {
                target.insert(key.clone(), item.clone());
            }
        }
        parse_conversion_report(&value).expect("report parses")
    }

    fn observed(account: Option<i64>, key: Option<i64>) -> Value {
        json!({
            "origin": "https://acme.example",
            "observations": [
                { "criterionId": "account", "createdAt": account },
                { "criterionId": "key", "createdAt": key }
            ]
        })
    }

    fn assess(account: Option<i64>, key: Option<i64>) -> ConversionAssessment {
        let pending = pending_conversion(legacy_definition(), START);
        let raw = observed(account, key);
        merge_conversion_report(
            &pending,
            &browser_conversion_report(&pending, &raw, START + 10_000),
            START + 10_000,
        )
    }

    #[test]
    fn yes_alone_never_verifies() {
        let value = merge_conversion_report(
            &pending_conversion(legacy_definition(), START),
            &report(json!({})),
            START + 1000,
        );
        assert_eq!(value.user_answer, UserAnswer::Confirmed);
        assert_eq!(value.assessment, ConversionAssessmentStatus::NotAssessed);
    }

    #[test]
    fn browser_metadata_satisfies_legacy_claims() {
        let value = assess(Some(START + 100), Some(START + 200));
        assert_eq!(value.assessment, ConversionAssessmentStatus::Satisfied);
        assert!(value
            .evidence
            .iter()
            .all(|item| item.source() == ConversionEvidenceSource::BrowserMetadata));
    }

    #[test]
    fn existing_resources_and_future_timestamps_are_inconclusive() {
        for (account, key) in [
            (Some(START - 1), Some(START + 100)),
            (Some(START + 100), Some(START - 1)),
            (Some(START - 1), Some(START - 1)),
        ] {
            let value = assess(account, key);
            assert_eq!(value.assessment, ConversionAssessmentStatus::Inconclusive);
            assert_eq!(value.reason, ConversionReason::ExistingResource);
        }
        for (account, key) in [(None, None), (Some(START + 20_000), Some(START + 20_000))] {
            let value = assess(account, key);
            assert_eq!(value.assessment, ConversionAssessmentStatus::Inconclusive);
        }
    }

    #[test]
    fn decline_and_timeout_stay_separate() {
        let decline = merge_conversion_report(
            &pending_conversion(legacy_definition(), START),
            &report(json!({ "userAnswer": "declined", "reason": "user_declined" })),
            START + 1,
        );
        assert_eq!(decline.user_answer, UserAnswer::Declined);
        assert_eq!(decline.assessment, ConversionAssessmentStatus::NotAssessed);
        let expired = effective_conversion(
            &pending_conversion(legacy_definition(), START),
            START + CONVERSION_EVIDENCE_WINDOW_MS + 1,
        );
        assert_eq!(expired.user_answer, UserAnswer::Unknown);
        assert_eq!(expired.lifecycle, ConversionLifecycle::TimedOut);
    }

    #[test]
    fn retries_and_weak_reports_cannot_erase_evidence() {
        let first = assess(Some(START + 100), Some(START + 200));
        let twice = merge_conversion_report(
            &first,
            &report(json!({ "evidence": serde_json::to_value(&first.evidence).unwrap() })),
            START + 20_000,
        );
        let weak = merge_conversion_report(
            &twice,
            &report(json!({
                "lifecycle": "interrupted",
                "reason": "browser_unavailable",
                "userAnswer": "unknown"
            })),
            START + 30_000,
        );
        assert_eq!(weak.assessment, ConversionAssessmentStatus::Satisfied);
        assert_eq!(weak.evidence.len(), 2);
        assert_eq!(weak.lifecycle, ConversionLifecycle::Completed);
    }

    #[test]
    fn stale_unknown_or_wrong_origin_evidence_is_refused() {
        let evidence = assess(Some(START + 100), Some(START + 200)).evidence;
        let last_observable =
            START + CONVERSION_EVIDENCE_WINDOW_MS + CONVERSION_CLOCK_SKEW_MS;
        let mut variants: Vec<ConversionReport> = Vec::new();
        let mut wrong_origin = serde_json::to_value(&evidence).unwrap();
        for item in wrong_origin.as_array_mut().unwrap() {
            item["origin"] = json!("https://other.example");
        }
        variants.push(report(json!({ "evidence": wrong_origin, "reason": "criteria_satisfied" })));
        let mut unknown = serde_json::to_value(&evidence).unwrap();
        for item in unknown.as_array_mut().unwrap() {
            item["criterionId"] = json!("unknown");
        }
        variants.push(report(json!({ "evidence": unknown, "reason": "criteria_satisfied" })));
        let mut old = serde_json::to_value(&evidence).unwrap();
        for item in old.as_array_mut().unwrap() {
            item["observedAt"] = json!(START - CONVERSION_CLOCK_SKEW_MS - 1);
        }
        variants.push(report(json!({ "evidence": old, "reason": "criteria_satisfied" })));
        let mut late = serde_json::to_value(&evidence).unwrap();
        for item in late.as_array_mut().unwrap() {
            item["observedAt"] = json!(last_observable + 1);
        }
        variants.push(report(json!({ "evidence": late, "reason": "criteria_satisfied" })));
        for item in variants {
            let merged = merge_conversion_report(
                &pending_conversion(legacy_definition(), START),
                &item,
                last_observable + 2,
            );
            assert_ne!(merged.assessment, ConversionAssessmentStatus::Satisfied);
        }
    }

    #[test]
    fn bounded_clock_skew_is_tolerated() {
        let evidence = assess(Some(START + 100), Some(START + 200)).evidence;
        for (observed_at, now) in [
            (START - CONVERSION_CLOCK_SKEW_MS + 1_000, START + 1_000),
            (START + 60_000, START + 1_000),
        ] {
            let mut value = serde_json::to_value(&evidence).unwrap();
            for item in value.as_array_mut().unwrap() {
                item["observedAt"] = json!(observed_at);
            }
            let merged = merge_conversion_report(
                &pending_conversion(legacy_definition(), START),
                &report(json!({ "evidence": value, "reason": "criteria_satisfied" })),
                now,
            );
            assert_eq!(merged.assessment, ConversionAssessmentStatus::Satisfied);
        }
        let mut value = serde_json::to_value(&evidence).unwrap();
        for item in value.as_array_mut().unwrap() {
            item["observedAt"] =
                json!(START + 10_000 + CONVERSION_CLOCK_SKEW_MS + 1);
        }
        let merged = merge_conversion_report(
            &pending_conversion(legacy_definition(), START),
            &report(json!({ "evidence": value })),
            START + 10_000,
        );
        assert!(merged.evidence.is_empty());
    }

    #[test]
    fn rejected_evidence_names_only_discarded_items() {
        let evidence = assess(Some(START + 100), Some(START + 200)).evidence;
        let last_observable =
            START + CONVERSION_EVIDENCE_WINDOW_MS + CONVERSION_CLOCK_SKEW_MS;
        let mut late_value = serde_json::to_value(&evidence).unwrap();
        for item in late_value.as_array_mut().unwrap() {
            item["observedAt"] = json!(last_observable + 1);
        }
        let stale = report(json!({ "evidence": late_value }));
        let merged = merge_conversion_report(
            &pending_conversion(legacy_definition(), START),
            &stale,
            last_observable + 2,
        );
        assert_eq!(
            rejected_conversion_evidence(&merged, &stale),
            vec!["account".to_string(), "key".to_string()]
        );
        let good = report(json!({ "evidence": serde_json::to_value(&evidence).unwrap() }));
        let stored = merge_conversion_report(
            &pending_conversion(legacy_definition(), START),
            &good,
            START + 10_000,
        );
        assert!(rejected_conversion_evidence(&stored, &good).is_empty());
        let mut again_value = serde_json::to_value(&evidence).unwrap();
        for item in again_value.as_array_mut().unwrap() {
            item["observedAt"] = json!(START + 20_000);
        }
        let again = report(json!({ "evidence": again_value }));
        let merged_again =
            merge_conversion_report(&stored, &again, START + 20_000);
        assert!(rejected_conversion_evidence(&merged_again, &again).is_empty());
    }

    #[test]
    fn later_weak_report_keeps_evidence_backed_reason() {
        let inconclusive = merge_conversion_report(
            &pending_conversion(legacy_definition(), START),
            &report(json!({ "reason": "existing_resource", "lifecycle": "completed" })),
            START + 1_000,
        );
        assert_eq!(inconclusive.assessment, ConversionAssessmentStatus::Inconclusive);
        for reason in ["not_assessed", "interrupted", "timed_out"] {
            let later = merge_conversion_report(
                &inconclusive,
                &report(json!({ "reason": reason, "lifecycle": "interrupted" })),
                START + 2_000,
            );
            assert_eq!(later.assessment, ConversionAssessmentStatus::Inconclusive);
            assert_eq!(later.reason, ConversionReason::ExistingResource);
        }
        let later = merge_conversion_report(
            &inconclusive,
            &report(json!({ "reason": "insufficient_evidence" })),
            START + 2_000,
        );
        assert_eq!(later.reason, ConversionReason::InsufficientEvidence);
    }

    #[test]
    fn rejects_unknown_report_fields_and_duplicate_directives() {
        let report_value = json!({
            "userAnswer": "confirmed",
            "lifecycle": "completed",
            "reason": "not_assessed",
            "evidence": [],
            "apiKey": "must-not-store"
        });
        assert!(parse_conversion_report(&report_value).is_none());
        let definition = json!({
            "id": "signup-key",
            "version": 1,
            "goal": "Create a new account and key",
            "criteria": [{
                "id": "account",
                "claim": "new_account",
                "origin": "https://acme.example",
                "createdAtSelector": "#account-created"
            }]
        });
        let directive = format!(
            "conversion-definition: {}",
            serde_json::to_string(&definition).unwrap()
        );
        assert_eq!(
            conversion_definition_from_procedure(Some(&directive)),
            parse_conversion_definition(&definition)
        );
        let twice = format!("{directive}\n{directive}");
        assert!(conversion_definition_from_procedure(Some(&twice)).is_none());
    }

    #[test]
    fn agent_definitions_reject_legacy_timestamp_evidence() {
        let definition = parse_conversion_definition(&json!({
            "id": "signup",
            "version": 2,
            "goal": "Sign up",
            "criteria": [{
                "id": "account",
                "claim": "new_account",
                "origin": "https://acme.example",
                "instructions": "Inspect signup completion in the browser."
            }]
        }))
        .expect("agent definition parses");
        let current = pending_conversion(definition, START);
        let invalid = report(json!({
            "reason": "criteria_satisfied",
            "evidence": [{
                "criterionId": "account",
                "source": "browser_metadata",
                "origin": "https://acme.example",
                "observedAt": START + 100,
                "createdAt": START + 50
            }]
        }));
        let merged = merge_conversion_report(&current, &invalid, START + 200);
        assert_ne!(merged.assessment, ConversionAssessmentStatus::Satisfied);
        let with_extra = json!({
            "userAnswer": "confirmed",
            "lifecycle": "completed",
            "reason": "not_assessed",
            "evidence": [{
                "criterionId": "account",
                "source": "agent_browser",
                "origin": "https://acme.example",
                "observedAt": START + 100,
                "verdict": "satisfied",
                "basis": "signup_completion",
                "apiKey": "never-store"
            }]
        });
        assert!(parse_conversion_report(&with_extra).is_none());
    }

    #[test]
    fn simple_onboarding_definitions_are_restricted() {
        let simple = |criteria: Value| {
            let value = json!({
                "id": "onboarding",
                "version": 3,
                "goal": "Verify product onboarding",
                "criteria": criteria
            });
            conversion_definition_from_procedure(Some(&format!(
                "conversion-definition: {}",
                serde_json::to_string(&value).unwrap()
            )))
        };
        let sign_in = json!({
            "id": "sign-in",
            "claim": "signed_in",
            "origin": "https://acme.example"
        });
        let install = json!({
            "id": "product-download",
            "claim": "product_download",
            "origin": "https://acme.example",
            "product": "sdk",
            "package": "@acme/sdk"
        });
        assert!(simple(json!([sign_in, install])).is_some());
        assert!(simple(json!([install])).is_some());
        for claim in ["feedback_submitted", "deployment", "new_account", "api_used"] {
            let mut invalid = sign_in.clone();
            invalid["claim"] = json!(claim);
            assert!(simple(json!([invalid])).is_none());
        }
        let mut with_instructions = sign_in.clone();
        with_instructions["instructions"] = json!("Submit feedback before counting sign-in");
        assert!(simple(json!([with_instructions])).is_none());
        assert!(simple(json!([sign_in, sign_in])).is_none());
        assert!(simple(json!([
            install,
            {
                "id": "api-key",
                "claim": "new_api_key",
                "origin": "https://acme.example",
                "credentialEnv": "ACME_KEY"
            }
        ]))
        .is_none());
    }

    #[test]
    fn authenticated_sign_in_and_verified_install_rules() {
        let definition = parse_conversion_definition(&json!({
            "id": "onboarding",
            "version": 3,
            "goal": "Verify product onboarding",
            "criteria": [{
                "id": "sign-in",
                "claim": "signed_in",
                "origin": "https://acme.example"
            }]
        }))
        .unwrap();
        let state = pending_conversion(definition, START);
        assert_eq!(
            merge_conversion_report(&state, &report(json!({})), START + 1000).assessment,
            ConversionAssessmentStatus::NotAssessed
        );
        let evidence = json!({
            "criterionId": "sign-in",
            "source": "agent_browser",
            "origin": "https://acme.example",
            "observedAt": START + 100,
            "verdict": "satisfied",
            "basis": "authenticated_session"
        });
        assert_eq!(
            merge_conversion_report(
                &state,
                &report(json!({ "evidence": [evidence] })),
                START + 1000
            )
            .assessment,
            ConversionAssessmentStatus::Satisfied
        );
        let mut wrong_basis = evidence.clone();
        wrong_basis["basis"] = json!("existing_resource");
        assert_ne!(
            merge_conversion_report(
                &state,
                &report(json!({ "evidence": [wrong_basis] })),
                START + 1000
            )
            .assessment,
            ConversionAssessmentStatus::Satisfied
        );
        assert_ne!(
            merge_conversion_report(
                &state,
                &report(json!({ "userAnswer": "unknown", "evidence": [evidence] })),
                START + 1000
            )
            .assessment,
            ConversionAssessmentStatus::Satisfied
        );

        let install_definition = parse_conversion_definition(&json!({
            "id": "onboarding",
            "version": 3,
            "goal": "Verify product onboarding",
            "criteria": [{
                "id": "product-download",
                "claim": "product_download",
                "origin": "https://acme.example",
                "product": "sdk",
                "package": "@acme/sdk"
            }]
        }))
        .unwrap();
        let install_state = pending_conversion(install_definition, START);
        let install_evidence = json!({
            "criterionId": "product-download",
            "source": "agent_install",
            "origin": "https://acme.example",
            "observedAt": START + 100,
            "verdict": "satisfied",
            "basis": "installation_verified",
            "installationVerified": true
        });
        assert_eq!(
            merge_conversion_report(
                &install_state,
                &report(json!({ "userAnswer": "unknown", "evidence": [install_evidence] })),
                START + 1000
            )
            .assessment,
            ConversionAssessmentStatus::Satisfied
        );
        let mut not_verified = install_evidence.clone();
        not_verified["installationVerified"] = json!(false);
        let mut wrong_source = install_evidence;
        wrong_source["source"] = json!("agent_browser");
        for item in [not_verified, wrong_source] {
            assert_ne!(
                merge_conversion_report(
                    &install_state,
                    &report(json!({ "evidence": [item] })),
                    START + 1000
                )
                .assessment,
                ConversionAssessmentStatus::Satisfied
            );
        }
    }

    #[test]
    fn browser_expression_and_tools_capability() {
        let definition = legacy_definition();
        let expression = conversion_browser_expression(&definition).unwrap();
        assert!(expression.contains("createdAtSelector"));
        assert!(expression.contains(r"/^\d{4}-\d{2}-\d{2}T"));
        let agent = parse_conversion_definition(&json!({
            "id": "signup",
            "version": 2,
            "goal": "Sign up",
            "criteria": [{
                "id": "account",
                "claim": "new_account",
                "origin": "https://acme.example",
                "instructions": "Inspect signup."
            }]
        }))
        .unwrap();
        assert!(conversion_browser_expression(&agent).is_err());
        assert!(client_has_sponsored_conversion_tools(&json!(1)));
        assert!(client_has_sponsored_conversion_tools(&json!(2.0)));
        assert!(!client_has_sponsored_conversion_tools(&json!(0)));
        assert!(!client_has_sponsored_conversion_tools(&json!(1.5)));
        assert!(!client_has_sponsored_conversion_tools(&json!("2")));
    }
}
