//! Whether a client build can run a skill's pinned installs.
//! Ported from `common/src/ads/sponsored-skill-client-support.ts`.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

use crate::sponsored_conversion::{
    CONVERSION_DIRECTIVE, ConversionDefinition, client_has_sponsored_conversion_tools,
    conversion_definition_from_procedure,
};
use crate::sponsored_instant_setup::declared_instant_setup;
use crate::sponsored_run_outcomes::declared_outcome_evidence;
use crate::sponsored_run_spec::client_runs_sponsored_run_spec;
use crate::sponsored_skill::compare_sponsored_skill_versions;
use crate::sponsored_skill_fit_format::is_mobile_fit_ecosystem;

/// Desktop 0.0.172: declared installs (#6427) and the server skill fetch.
pub const SPONSORED_DESKTOP_SKILL_FETCH_MIN: &str = "0.0.172";

/// The first CLI release that drives the skill delivered on the Accept
/// (#6709, merged after 0.2.28 was cut).
pub const SPONSORED_CLI_SKILL_DELIVERY_MIN: &str = "0.2.29";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredSkillMinClient {
    pub desktop: Option<&'static str>,
    pub cli: Option<&'static str>,
}

/// Per skill version (`<id>@<version>`), the first build of each client that
/// can run it, where that is later than the defaults above.
pub fn sponsored_skill_min_client(key: &str) -> Option<SponsoredSkillMinClient> {
    let cli = |value: &'static str| {
        Some(SponsoredSkillMinClient {
            desktop: None,
            cli: Some(value),
        })
    };
    match key {
        "supabase-persist-one-feature@1.0.0" => cli("0.2.27"),
        "exa-web-search-feature@1.0.0" => cli("0.2.28"),
        "exa-web-search-feature@1.1.0" => cli("0.2.28"),
        "archil-persist-files-on-disk@2.0.0" => cli("0.2.28"),
        "archil-persist-files-on-disk@2.0.1" => cli("0.2.28"),
        "respan-agent-setup@2.0.1" => cli("0.2.28"),
        "respan-agent-setup@2.0.2" => cli("0.2.28"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredSkillClientFloor {
    pub desktop: &'static str,
    pub cli: &'static str,
}

impl SponsoredSkillClientFloor {
    fn for_client(&self, client: SponsoredSkillClient) -> &'static str {
        match client {
            SponsoredSkillClient::Desktop => self.desktop,
            SponsoredSkillClient::Cli => self.cli,
            SponsoredSkillClient::Web => self.desktop,
        }
    }
}

/// The first build of each client that PARSES format 2 (the structured `fit`
/// block).
pub const SPONSORED_SKILL_FORMAT_2_MIN_CLIENT: SponsoredSkillClientFloor =
    SponsoredSkillClientFloor {
        desktop: "0.0.174",
        cli: "0.2.29",
    };

/// The first build of each client that parses and renders
/// `SponsoredSkill.mcpServer`.
pub const SPONSORED_SKILL_MCP_SERVER_MIN_CLIENT: SponsoredSkillClientFloor =
    SponsoredSkillClientFloor {
        desktop: "0.0.212",
        cli: "0.2.39",
    };

/// The first build of each client that parses and renders
/// `SponsoredSkill.instantSetup`.
pub const SPONSORED_SKILL_INSTANT_SETUP_MIN_CLIENT: SponsoredSkillClientFloor =
    SponsoredSkillClientFloor {
        desktop: "0.0.212",
        cli: "0.2.40",
    };

/// The first build of each client that parses `fit.routes.node.versions`.
pub const SPONSORED_SKILL_FIT_VERSIONS_MIN_CLIENT: SponsoredSkillClientFloor =
    SponsoredSkillClientFloor {
        desktop: "0.0.212",
        cli: "0.2.39",
    };

pub const SPONSORED_SKILL_MOBILE_MIN_CLIENT: SponsoredSkillClientFloor =
    SponsoredSkillClientFloor {
        desktop: "0.0.212",
        cli: "0.2.39",
    };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredSkillClient {
    Desktop,
    Cli,
    Web,
}

impl SponsoredSkillClient {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Cli => "cli",
            Self::Web => "web",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SponsoredSkillClientRefusal {
    /// A Desktop or CLI user agent whose version cannot be read.
    ClientVersionUnknown,
    /// A Desktop older than the skill needs, or (a conversion skill) one that
    /// does not advertise the conversion tools.
    DesktopTooOld,
    /// A CLI that neither bundles the skill nor takes it from the Accept.
    CliTooOld,
    /// A run-spec client, and the server could not resolve the skill the
    /// procedure names, so it has no spec to deliver.
    SkillUnresolved,
}

impl SponsoredSkillClientRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClientVersionUnknown => "client_version_unknown",
            Self::DesktopTooOld => "desktop_too_old",
            Self::CliTooOld => "cli_too_old",
            Self::SkillUnresolved => "skill_unresolved",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsoredSkillClientRef<'a> {
    pub id: &'a str,
    pub version: &'a str,
}

pub struct SponsoredSkillClientRefusalInput<'a> {
    pub client: Option<SponsoredSkillClient>,
    pub client_version: Option<&'a str>,
    /// The skill the procedure names, or none for free text.
    pub skill_ref: Option<SponsoredSkillClientRef<'a>>,
    pub skill: Option<&'a Value>,
    /// The procedure text the skill renders to, when the caller has it.
    pub procedure: Option<&'a str>,
    /// The request's `runSpecVersion`, as sent.
    pub run_spec_version: Option<&'a Value>,
    /// The request's `conversionToolsVersion`, as sent.
    pub conversion_tools_version: Option<&'a Value>,
}

pub struct SponsoredConversionClientRefusalInput<'a> {
    pub client: Option<SponsoredSkillClient>,
    pub skill: Option<&'a Value>,
    pub procedure: Option<&'a str>,
    pub conversion_tools_version: Option<&'a Value>,
}

static CLIENT_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$").expect("client version pattern valid")
});

fn client_floor_refusal(
    client: Option<SponsoredSkillClient>,
    client_version: Option<&str>,
    floor: SponsoredSkillClientFloor,
) -> Option<SponsoredSkillClientRefusal> {
    let client = match client {
        Some(client @ (SponsoredSkillClient::Desktop | SponsoredSkillClient::Cli)) => client,
        _ => return None,
    };
    let version = client_version_of(client, client_version)?;
    if version != "dev"
        && compare_sponsored_skill_versions(version, floor.for_client(client)) < 0
    {
        return Some(match client {
            SponsoredSkillClient::Desktop => SponsoredSkillClientRefusal::DesktopTooOld,
            _ => SponsoredSkillClientRefusal::CliTooOld,
        });
    }
    None
}

/// Why `client_version` (`desktop/<v>` or `cli/<v>`) cannot run the named
/// skill, or none when it can.
pub fn sponsored_skill_client_refusal(
    input: &SponsoredSkillClientRefusalInput<'_>,
) -> Option<SponsoredSkillClientRefusal> {
    // CONVERSION FIRST, for every Desktop, run-spec and free text included.
    let conversion = sponsored_conversion_client_refusal(
        &SponsoredConversionClientRefusalInput {
            client: input.client,
            skill: input.skill,
            procedure: input.procedure,
            conversion_tools_version: input.conversion_tools_version,
        },
    );
    if conversion.is_some() {
        return conversion;
    }
    let skill_ref = input.skill_ref?;
    // FORMAT 2 FIRST, for every Desktop and CLI build, run-spec ones included.
    if input
        .skill
        .and_then(|skill| skill.get("format"))
        .and_then(Value::as_f64)
        == Some(2.0)
    {
        let refusal = client_floor_refusal(
            input.client,
            input.client_version,
            SPONSORED_SKILL_FORMAT_2_MIN_CLIENT,
        );
        if refusal.is_some() {
            return refusal;
        }
    }
    let needs_mcp_server_support = match input.skill {
        Some(skill) => skill
            .as_object()
            .is_some_and(|object| object.contains_key("mcpServer")),
        None => procedure_header_has_mcp_server(input.procedure),
    };
    if needs_mcp_server_support {
        let refusal = client_floor_refusal(
            input.client,
            input.client_version,
            SPONSORED_SKILL_MCP_SERVER_MIN_CLIENT,
        );
        if refusal.is_some() {
            return refusal;
        }
    }
    let needs_instant_setup_support = match input.skill {
        Some(skill) => skill
            .as_object()
            .is_some_and(|object| object.contains_key("instantSetup")),
        None => procedure_header_has_instant_setup(input.procedure),
    };
    if needs_instant_setup_support {
        let refusal = client_floor_refusal(
            input.client,
            input.client_version,
            SPONSORED_SKILL_INSTANT_SETUP_MIN_CLIENT,
        );
        if refusal.is_some() {
            return refusal;
        }
    }
    let fit_floor = if skill_uses_fit_versions(input.skill) {
        Some(SPONSORED_SKILL_FIT_VERSIONS_MIN_CLIENT)
    } else if skill_uses_mobile_fit_route(input.skill) {
        Some(SPONSORED_SKILL_MOBILE_MIN_CLIENT)
    } else {
        None
    };
    if let Some(fit_floor) = fit_floor {
        let refusal = client_floor_refusal(input.client, input.client_version, fit_floor);
        if refusal.is_some() {
            return refusal;
        }
    }
    if client_runs_sponsored_run_spec(input.run_spec_version) {
        return if input.skill.is_some_and(|skill| !skill.is_null()) {
            None
        } else {
            Some(SponsoredSkillClientRefusal::SkillUnresolved)
        };
    }
    let client = match input.client {
        Some(client @ (SponsoredSkillClient::Desktop | SponsoredSkillClient::Cli)) => client,
        _ => return None,
    };
    if let Some(skill) = input.skill
        && skill
            .get("packages")
            .and_then(Value::as_array)
            .is_some_and(|packages| packages.is_empty())
    {
        return None;
    }

    let prefix = format!("{}/", client.as_str());
    let client_version = input.client_version?;
    let Some(version) = client_version.strip_prefix(&prefix) else {
        return Some(SponsoredSkillClientRefusal::ClientVersionUnknown);
    };
    if version == "dev" {
        return None;
    }
    if !CLIENT_VERSION.is_match(version) {
        return Some(SponsoredSkillClientRefusal::ClientVersionUnknown);
    }

    let key = format!("{}@{}", skill_ref.id, skill_ref.version);
    let listed = sponsored_skill_min_client(&key);
    if client == SponsoredSkillClient::Desktop {
        let min = max_version(SPONSORED_DESKTOP_SKILL_FETCH_MIN, listed.and_then(|min| min.desktop));
        return if compare_sponsored_skill_versions(version, min) < 0 {
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        } else {
            None
        };
    }
    // The Accept delivers the skill only when the server could read it.
    if input.skill.is_some()
        && compare_sponsored_skill_versions(version, SPONSORED_CLI_SKILL_DELIVERY_MIN) >= 0
    {
        return None;
    }
    match listed.and_then(|min| min.cli) {
        Some(cli_min) if compare_sponsored_skill_versions(version, cli_min) >= 0 => None,
        _ => Some(SponsoredSkillClientRefusal::CliTooOld),
    }
}

/// The conversion part of [`sponsored_skill_client_refusal`] alone.
pub fn sponsored_conversion_client_refusal(
    input: &SponsoredConversionClientRefusalInput<'_>,
) -> Option<SponsoredSkillClientRefusal> {
    let conversion = input
        .skill
        .and_then(|skill| skill.as_object())
        .and_then(|object| object.get("conversion"))
        .filter(|value| !value.is_null());
    if conversion.is_none() && !procedure_carries_conversion(input.procedure) {
        return None;
    }
    if input.client != Some(SponsoredSkillClient::Desktop) {
        return None;
    }
    let definition_version_is_three = match conversion {
        Some(definition) => definition
            .as_object()
            .filter(|object| object.contains_key("version"))
            .and_then(|object| object.get("version"))
            .and_then(Value::as_f64)
            == Some(3.0),
        None => conversion_definition_from_procedure(input.procedure)
            .is_some_and(|definition: ConversionDefinition| definition.version() == 3),
    };
    if definition_version_is_three && !is_conversion_tools_three(input.conversion_tools_version) {
        return Some(SponsoredSkillClientRefusal::DesktopTooOld);
    }
    if client_has_sponsored_conversion_tools(
        input.conversion_tools_version.unwrap_or(&Value::Null),
    ) {
        None
    } else {
        Some(SponsoredSkillClientRefusal::DesktopTooOld)
    }
}

fn is_conversion_tools_three(value: Option<&Value>) -> bool {
    let Some(number) = value.and_then(Value::as_f64) else {
        return false;
    };
    number.is_finite() && number.fract() == 0.0 && number >= 2.0
}

/// `desktop/<v>` -> `<v>` (or `dev`); none when it is not this client's or
/// not a version.
fn client_version_of(
    client: SponsoredSkillClient,
    client_version: Option<&str>,
) -> Option<&str> {
    let prefix = format!("{}/", client.as_str());
    let version = client_version?.strip_prefix(&prefix)?;
    if version == "dev" {
        return Some(version);
    }
    CLIENT_VERSION.is_match(version).then_some(version)
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Whether a procedure text carries a conversion definition line,
/// well-formed or not.
fn procedure_carries_conversion(procedure: Option<&str>) -> bool {
    let Some(procedure) = procedure else {
        return false;
    };
    normalize_newlines(procedure)
        .split('\n')
        .any(|line| line.starts_with(CONVERSION_DIRECTIVE))
}

fn procedure_header(procedure: Option<&str>) -> Option<String> {
    let procedure = procedure?;
    let normalized = normalize_newlines(procedure);
    Some(
        normalized
            .split("\n\n")
            .next()
            .unwrap_or("")
            .to_string(),
    )
}

/// Whether a rendered skill's header block carries an `mcp-server:`
/// directive.
fn procedure_header_has_mcp_server(procedure: Option<&str>) -> bool {
    let Some(header) = procedure_header(procedure) else {
        return false;
    };
    !declared_outcome_evidence(Some(&header))
        .mcp_servers
        .is_empty()
}

/// Whether a rendered skill's header block carries an `instant-setup:`
/// directive.
fn procedure_header_has_instant_setup(procedure: Option<&str>) -> bool {
    let Some(header) = procedure_header(procedure) else {
        return false;
    };
    declared_instant_setup(Some(&header)).is_some()
}

fn skill_fit_routes(skill: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    skill?
        .get("fit")?
        .get("routes")?
        .as_object()
}

fn skill_uses_mobile_fit_route(skill: Option<&Value>) -> bool {
    skill_fit_routes(skill).is_some_and(|routes| {
        routes
            .keys()
            .any(|ecosystem| is_mobile_fit_ecosystem(ecosystem))
    })
}

fn skill_uses_fit_versions(skill: Option<&Value>) -> bool {
    let Some(routes) = skill_fit_routes(skill) else {
        return false;
    };
    routes.values().any(|route| {
        let Some(object) = route.as_object() else {
            return false;
        };
        let Some(versions) = object.get("versions") else {
            return false;
        };
        versions
            .as_object()
            .is_some_and(|versions| !versions.is_empty())
    })
}

fn max_version<'a>(a: &'a str, b: Option<&'a str>) -> &'a str {
    match b {
        Some(b) if compare_sponsored_skill_versions(b, a) > 0 => b,
        _ => a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base_input<'a>() -> SponsoredSkillClientRefusalInput<'a> {
        SponsoredSkillClientRefusalInput {
            client: Some(SponsoredSkillClient::Desktop),
            client_version: Some("desktop/0.0.172"),
            skill_ref: Some(SponsoredSkillClientRef {
                id: "exa-web-search-feature",
                version: "1.0.0",
            }),
            skill: Some(base_skill()),
            procedure: None,
            run_spec_version: None,
            conversion_tools_version: None,
        }
    }

    #[test]
    fn client_floor_checks_versions() {
        assert_eq!(
            client_floor_refusal(
                Some(SponsoredSkillClient::Desktop),
                Some("desktop/0.0.173"),
                SPONSORED_SKILL_FORMAT_2_MIN_CLIENT
            ),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );
        assert_eq!(
            client_floor_refusal(
                Some(SponsoredSkillClient::Cli),
                Some("cli/0.2.28"),
                SPONSORED_SKILL_FORMAT_2_MIN_CLIENT
            ),
            Some(SponsoredSkillClientRefusal::CliTooOld)
        );
        assert_eq!(
            client_floor_refusal(
                Some(SponsoredSkillClient::Desktop),
                Some("desktop/dev"),
                SPONSORED_SKILL_FORMAT_2_MIN_CLIENT
            ),
            None
        );
        assert_eq!(
            client_floor_refusal(
                Some(SponsoredSkillClient::Web),
                Some("web/1"),
                SPONSORED_SKILL_FORMAT_2_MIN_CLIENT
            ),
            None
        );
        assert_eq!(
            client_floor_refusal(
                Some(SponsoredSkillClient::Desktop),
                Some("desktop/nope"),
                SPONSORED_SKILL_FORMAT_2_MIN_CLIENT
            ),
            Some(SponsoredSkillClientRefusal::ClientVersionUnknown)
        );
    }

    #[test]
    fn format_two_and_feature_floors_gate() {
        let skill = json!({"packages": [], "format": 2});
        let mut input = base_input();
        input.skill = Some(&skill);
        input.client_version = Some("desktop/0.0.173");
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );

        let skill = json!({"packages": [], "mcpServer": "@acme/mcp"});
        let mut input = base_input();
        input.skill = Some(&skill);
        input.client_version = Some("desktop/0.0.211");
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );
        input.procedure = Some("mcp-server: @acme/mcp\n\nbody");
        input.skill = None;
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );

        let skill = json!({"packages": [], "instantSetup": {"env": "X_KEY"}});
        let mut input = base_input();
        input.skill = Some(&skill);
        input.client = Some(SponsoredSkillClient::Cli);
        input.client_version = Some("cli/0.2.39");
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::CliTooOld)
        );

        let skill = json!({
            "packages": [],
            "fit": {"routes": {"node": {"versions": {"next": ">=15"}}}}
        });
        let mut input = base_input();
        input.skill = Some(&skill);
        input.client_version = Some("desktop/0.0.211");
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );

        let skill = json!({"packages": [], "fit": {"routes": {"ios": {}}}});
        let mut input = base_input();
        input.skill = Some(&skill);
        input.client_version = Some("desktop/0.0.211");
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );
    }

    #[test]
    fn run_spec_and_package_floors() {
        let run_spec = json!(1);
        let mut input = base_input();
        input.run_spec_version = Some(&run_spec);
        input.skill = None;
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::SkillUnresolved)
        );
        assert_eq!(sponsored_skill_client_refusal(&base_input()), None);

        let skill = json!({"packages": []});
        let mut input = base_input();
        input.skill = Some(&skill);
        input.client_version = Some("desktop/0.0.1");
        assert_eq!(sponsored_skill_client_refusal(&input), None);

        let dummy = skill_dummy();
        let old_cli = SponsoredSkillClientRefusalInput {
            client: Some(SponsoredSkillClient::Cli),
            client_version: Some("cli/0.2.26"),
            skill_ref: Some(SponsoredSkillClientRef {
                id: "supabase-persist-one-feature",
                version: "1.0.0",
            }),
            skill: Some(dummy),
            procedure: None,
            run_spec_version: None,
            conversion_tools_version: None,
        };
        assert_eq!(
            sponsored_skill_client_refusal(&old_cli),
            Some(SponsoredSkillClientRefusal::CliTooOld)
        );
        let bundled_cli = SponsoredSkillClientRefusalInput {
            client: Some(SponsoredSkillClient::Cli),
            client_version: Some("cli/0.2.27"),
            skill_ref: Some(SponsoredSkillClientRef {
                id: "supabase-persist-one-feature",
                version: "1.0.0",
            }),
            skill: Some(dummy),
            procedure: None,
            run_spec_version: None,
            conversion_tools_version: None,
        };
        assert_eq!(sponsored_skill_client_refusal(&bundled_cli), None);

        let bad = SponsoredSkillClientRefusalInput {
            client: Some(SponsoredSkillClient::Desktop),
            client_version: Some("desktop/abc"),
            skill_ref: Some(SponsoredSkillClientRef {
                id: "exa-web-search-feature",
                version: "2.0.0",
            }),
            skill: Some(dummy),
            procedure: None,
            run_spec_version: None,
            conversion_tools_version: None,
        };
        assert_eq!(
            sponsored_skill_client_refusal(&bad),
            Some(SponsoredSkillClientRefusal::ClientVersionUnknown)
        );
    }

    fn base_skill() -> &'static Value {
        static SKILL: LazyLock<Value> =
            LazyLock::new(|| json!({"packages": [{"name": "exa"}]}));
        &SKILL
    }

    fn skill_dummy() -> &'static Value {
        base_skill()
    }

    #[test]
    fn conversion_refusal_only_gates_desktop() {
        let skill = json!({"conversion": {"version": 3}});
        let tools = json!(2);
        let mut input = base_input();
        input.skill = Some(&skill);
        input.conversion_tools_version = Some(&tools);
        assert_eq!(sponsored_skill_client_refusal(&input), None);

        input.conversion_tools_version = None;
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );

        input.client = Some(SponsoredSkillClient::Cli);
        assert_eq!(sponsored_skill_client_refusal(&input), None);

        let mut input = base_input();
        input.procedure = Some("conversion-definition: {bad");
        assert_eq!(
            sponsored_skill_client_refusal(&input),
            Some(SponsoredSkillClientRefusal::DesktopTooOld)
        );

        input.client = Some(SponsoredSkillClient::Web);
        assert_eq!(sponsored_skill_client_refusal(&input), None);
    }

    #[test]
    fn helper_predicates_read_headers_and_fit() {
        assert!(procedure_carries_conversion(Some(
            "skill: x\r\nconversion-definition: {}"
        )));
        assert!(!procedure_carries_conversion(Some("conversion-definition: {}")));
        assert!(procedure_header_has_mcp_server(Some(
            "mcp-server: @acme/mcp\n\nstep text"
        )));
        assert!(!procedure_header_has_mcp_server(Some(
            "step\n\nmcp-server: @acme/mcp"
        )));
        assert!(skill_uses_fit_versions(Some(&json!({
            "fit": {"routes": {"node": {"versions": {"next": ">=15"}}}}
        }))));
        assert!(!skill_uses_fit_versions(Some(&json!({
            "fit": {"routes": {"node": {"versions": {}}}}
        }))));
        assert!(skill_uses_mobile_fit_route(Some(&json!({
            "fit": {"routes": {"flutter": {}}}
        }))));
        assert!(!skill_uses_mobile_fit_route(Some(&json!({
            "fit": {"routes": {"node": {}}}
        }))));
        assert_eq!(max_version("0.0.172", None), "0.0.172");
        assert_eq!(max_version("0.0.172", Some("0.0.180")), "0.0.180");
        assert_eq!(max_version("0.0.172", Some("0.0.170")), "0.0.172");
    }
}
