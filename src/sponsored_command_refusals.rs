//! Shell commands a sponsored run may not use, whatever the procedure says.
//! Ported from `common/src/ads/sponsored-command-refusals.ts`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use base64::Engine;
use regex::Regex;

const MAX_DEPTH: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SponsoredCommandRefusalKind {
    Database,
    Container,
    NativeBuild,
    Git,
    Unverifiable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsoredRefusedCommand {
    pub kind: SponsoredCommandRefusalKind,
    pub invocation: String,
}

#[derive(Debug, Clone)]
struct Token {
    text: String,
    quoted: bool,
    literal: bool,
    starts_quoted: bool,
}

#[derive(Debug, Clone, Copy)]
struct Judge<'a> {
    command_classes: bool,
    git: Option<&'a BTreeSet<String>>,
    install: bool,
}

#[derive(Debug, Clone)]
enum WalkMatch {
    Refused(SponsoredRefusedCommand),
    Install,
}

impl From<SponsoredRefusedCommand> for WalkMatch {
    fn from(value: SponsoredRefusedCommand) -> Self {
        Self::Refused(value)
    }
}

fn refused(kind: SponsoredCommandRefusalKind, invocation: impl Into<String>) -> WalkMatch {
    WalkMatch::Refused(SponsoredRefusedCommand {
        kind,
        invocation: invocation.into(),
    })
}

fn too_deep() -> WalkMatch {
    refused(
        SponsoredCommandRefusalKind::Unverifiable,
        format!("a command line with wrappers nested more than {MAX_DEPTH} deep"),
    )
}

fn regex_match(pattern: &str, text: &str) -> bool {
    Regex::new(pattern).map(|re| re.is_match(text)).unwrap_or(false)
}

// ------------------------------------------------------------------- lexing

fn lex_command_line(command: &str) -> Vec<Vec<Token>> {
    let chars: Vec<char> = command.chars().collect();
    let mut segments: Vec<Vec<Token>> = Vec::new();
    let mut current: Vec<Token> = Vec::new();
    let mut text = String::new();
    let mut quoted = false;
    let mut expands = false;
    let mut starts_quoted = false;
    let mut digits_only = true;
    let mut in_token = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '"' || ch == '\'' {
            let mut close = index + 1;
            while close < chars.len() && chars[close] != ch {
                close += 1;
            }
            let end = close.min(chars.len());
            if !in_token {
                starts_quoted = true;
            }
            text.extend(chars[index + 1..end].iter());
            quoted = true;
            digits_only = false;
            if ch == '"' {
                expands = true;
            }
            in_token = true;
            index = if close >= chars.len() { chars.len() } else { close + 1 };
            continue;
        }
        if ch == '\n' || ch == '\r' {
            end_segment(
                &mut segments,
                &mut current,
                &mut text,
                &mut quoted,
                &mut expands,
                &mut starts_quoted,
                &mut in_token,
                &mut digits_only,
            );
            index += 1;
            continue;
        }
        if ch.is_whitespace() {
            end_token(
                &mut current,
                &mut text,
                &mut quoted,
                &mut expands,
                &mut starts_quoted,
                &mut in_token,
                &mut digits_only,
            );
            index += 1;
            continue;
        }
        let previous = if index > 0 { chars[index - 1] } else { '\0' };
        if (ch == '&' && (previous == '>' || previous == '<')) || (ch == '|' && previous == '>') {
            text.push(ch);
            digits_only = false;
            in_token = true;
            index += 1;
            continue;
        }
        let next = if index + 1 < chars.len() { chars[index + 1] } else { '\0' };
        if ch == '&' && next == '>' {
            if in_token {
                end_token(
                    &mut current,
                    &mut text,
                    &mut quoted,
                    &mut expands,
                    &mut starts_quoted,
                    &mut in_token,
                    &mut digits_only,
                );
            }
            text.push(ch);
            digits_only = false;
            in_token = true;
            index += 1;
            continue;
        }
        if (ch == '>' || ch == '<')
            && in_token
            && !text.is_empty()
            && !digits_only
            && !text.ends_with('>')
            && !text.ends_with('<')
            && !text.ends_with('&')
        {
            end_token(
                &mut current,
                &mut text,
                &mut quoted,
                &mut expands,
                &mut starts_quoted,
                &mut in_token,
                &mut digits_only,
            );
            text.push(ch);
            digits_only = false;
            in_token = true;
            index += 1;
            continue;
        }
        if ";&|(){}`".contains(ch) {
            end_segment(
                &mut segments,
                &mut current,
                &mut text,
                &mut quoted,
                &mut expands,
                &mut starts_quoted,
                &mut in_token,
                &mut digits_only,
            );
            index += 1;
            continue;
        }
        if ch == '$' && next == '(' {
            end_segment(
                &mut segments,
                &mut current,
                &mut text,
                &mut quoted,
                &mut expands,
                &mut starts_quoted,
                &mut in_token,
                &mut digits_only,
            );
            index += 2;
            continue;
        }
        if !ch.is_ascii_digit() {
            digits_only = false;
        }
        text.push(ch);
        in_token = true;
        index += 1;
    }
    end_segment(
        &mut segments,
        &mut current,
        &mut text,
        &mut quoted,
        &mut expands,
        &mut starts_quoted,
        &mut in_token,
        &mut digits_only,
    );
    segments
}

#[allow(clippy::too_many_arguments)]
fn end_token(
    current: &mut Vec<Token>,
    text: &mut String,
    quoted: &mut bool,
    expands: &mut bool,
    starts_quoted: &mut bool,
    in_token: &mut bool,
    digits_only: &mut bool,
) {
    if *in_token {
        current.push(Token {
            text: std::mem::take(text),
            quoted: *quoted,
            literal: *quoted && !*expands,
            starts_quoted: *starts_quoted,
        });
    }
    *text = String::new();
    *quoted = false;
    *expands = false;
    *starts_quoted = false;
    *in_token = false;
    *digits_only = true;
}

#[allow(clippy::too_many_arguments)]
fn end_segment(
    segments: &mut Vec<Vec<Token>>,
    current: &mut Vec<Token>,
    text: &mut String,
    quoted: &mut bool,
    expands: &mut bool,
    starts_quoted: &mut bool,
    in_token: &mut bool,
    digits_only: &mut bool,
) {
    end_token(
        current,
        text,
        quoted,
        expands,
        starts_quoted,
        in_token,
        digits_only,
    );
    if !current.is_empty() {
        segments.push(std::mem::take(current));
    }
}

fn command_name(token: &str) -> String {
    let base = token
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(token);
    let mut name = base.to_lowercase();
    if let Some(at) = name.rfind('@')
        && at > 0
    {
        name.truncate(at);
    }
    for extension in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        if name.ends_with(extension) {
            name.truncate(name.len() - extension.len());
            break;
        }
    }
    name
}

fn is_flag(token: &str) -> bool {
    token.starts_with('-')
}

fn redirect_kind(text: &str) -> Option<bool> {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    let rest = &text[index..];
    for operator in ["&>>", ">>", ">|", "<<<", "<<", "<>", ">&", "<&", "&>", ">", "<"] {
        if let Some(after) = rest.strip_prefix(operator) {
            return Some(after.is_empty());
        }
    }
    None
}

fn redirect_step(token: &Token) -> usize {
    if !token.quoted && redirect_kind(&token.text) == Some(true) {
        return 2;
    }
    if !token.starts_quoted && redirect_kind(&token.text) == Some(false) {
        return 1;
    }
    0
}

fn words(tokens: &[Token], value_options: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        let step = redirect_step(token);
        if step > 0 {
            index += step;
            continue;
        }
        let text = &token.text;
        index += 1;
        if text == "--" {
            continue;
        }
        if is_flag(text) {
            if !text.contains('=') && value_options.contains(&text.to_lowercase().as_str()) {
                index += 1;
            }
            continue;
        }
        out.push(text.to_lowercase());
    }
    out
}

fn flags(tokens: &[Token]) -> Vec<String> {
    tokens
        .iter()
        .map(|token| token.text.to_lowercase())
        .filter(|text| is_flag(text))
        .collect()
}

// ---------------------------------------------------------------------- wsl

fn wsl_command(head: &str, args: &[Token], platform: &str) -> Option<Vec<Token>> {
    if head == "wsl" {
        let mut index = 0usize;
        while index < args.len() {
            let option = args[index].text.as_str();
            if option == "--" || option == "-e" || option == "--exec" {
                return Some(args.get(index + 1..).unwrap_or(&[]).to_vec());
            }
            if [
                "-d",
                "--distribution",
                "-u",
                "--user",
                "--cd",
                "--shell-type",
            ]
            .contains(&option)
            {
                index += 2;
            } else if option.starts_with('-') {
                index += 1;
            } else {
                break;
            }
        }
        return Some(args.get(index..).unwrap_or(&[]).to_vec());
    }
    const LAUNCHER: &str = r###"^(?:ubuntu[\d.]*|debian|kali|opensuse[-\w.]*|sles[-\w.]*|oraclelinux[\w.]*|almalinux[\w.]*|fedoraremix|alpine)$"###;
    if platform == "win32" && regex_match(LAUNCHER, head) {
        return Some(if args.first().is_some_and(|token| token.text == "run") {
            args.get(1..).unwrap_or(&[]).to_vec()
        } else {
            Vec::new()
        });
    }
    None
}

// ----------------------------------------------------------------- database

const SQL_CLIENTS: &[&str] = &[
    "psql",
    "pgcli",
    "mysql",
    "mariadb",
    "mycli",
    "sqlite3",
    "sqlcmd",
    "cockroach",
    "mongo",
    "mongosh",
    "clickhouse-client",
    "turso",
    "wrangler",
];

fn destructive_sql(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r###"(?i)\b(?:drop\s+(?:database|schema|table|owned|column)\b|truncate\s+(?:table\s+)?[\w"`\[]|dropdatabase\s*\(|\.drop\s*\(\s*\)|\.(?:deletemany|remove)\s*\(\s*\{\s*\}\s*\))"###,
        )
        .expect("destructive sql regex")
    });
    re.is_match(text)
}

fn unbounded_delete(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r###"(?i)\bdelete\s+from\s+[^\s;]+\s*(?:;|$)"###).expect("delete regex")
    });
    re.is_match(text)
}

const TEXT_SEARCH_COMMANDS: &[&str] = &[
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ag",
    "ack",
    "git",
    "findstr",
    "select-string",
    "sls",
];

const PRISMA_VALUE_OPTIONS: &[&str] = &["--schema", "--config", "--name", "-n", "--url", "--file"];
const DRIZZLE_VALUE_OPTIONS: &[&str] = &["--config"];
const ALEMBIC_VALUE_OPTIONS: &[&str] = &["-c", "--config", "-n", "--name", "-x"];
const SUPABASE_VALUE_OPTIONS: &[&str] = &[
    "--workdir",
    "--profile",
    "-o",
    "--output",
    "--project-ref",
    "--db-url",
    "--network-id",
    "--dns-resolver",
];

fn django_rule(args: &[Token]) -> Option<String> {
    let list = words(args, &["--settings", "--database"]);
    let first = list.first()?;
    if first == "flush" || first == "reset_db" {
        return Some(first.clone());
    }
    if first == "migrate" && list.iter().any(|word| word == "zero") {
        return Some("migrate … zero".to_string());
    }
    None
}

fn any_word_rule(args: &[Token], pattern: &str) -> Option<String> {
    let re = Regex::new(pattern).ok()?;
    words(args, &[]).into_iter().find(|word| re.is_match(word))
}

fn first_word_rule(args: &[Token], pattern: &str, value_options: &[&str]) -> Option<String> {
    let re = Regex::new(pattern).ok()?;
    let list = words(args, value_options);
    let first = list.first()?;
    re.is_match(first).then(|| first.clone())
}

fn database_rule(head: &str, args: &[Token]) -> Option<String> {
    let rails_destructive = r###"^db:(drop|reset|purge|setup|truncate_all|rollback|schema:load|migrate:reset|migrate:redo|seed:replant)(:|$)"###;
    let artisan_destructive = r###"^(?:migrate:(?:fresh|refresh|reset|rollback)|db:wipe)$"###;
    let sequelize_pattern = r###"^db:(drop|migrate:undo(:all)?|seed:undo(:all)?)$"###;
    match head {
        "prisma" => {
            let list = words(args, PRISMA_VALUE_OPTIONS);
            let first = list.first();
            let second = list.get(1);
            if first.is_some_and(|value| value == "migrate")
                && second.is_some_and(|value| value == "reset")
            {
                return Some("migrate reset".to_string());
            }
            let forced = flags(args).into_iter().find(|flag| {
                regex_match(r###"^--(force-reset|accept-data-loss)(=|$)"###, flag)
            });
            forced.map(|flag| {
                [first.cloned(), second.cloned(), Some(flag)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
        }
        "drizzle-kit" => first_word_rule(args, r###"^(push|drop)(:|$)"###, DRIZZLE_VALUE_OPTIONS),
        "dropdb" | "dropuser" => Some(String::new()),
        "mysqladmin" => any_word_rule(args, r###"^drop$"###),
        "redis-cli" => any_word_rule(args, r###"^(flushall|flushdb)$"###),
        "knex" => any_word_rule(args, r###"^migrate:(rollback|down)$"###),
        "sequelize" | "sequelize-cli" => any_word_rule(args, sequelize_pattern),
        "rails" | "rake" => any_word_rule(args, rails_destructive),
        "artisan" => {
            let list = words(args, &[]);
            let first = list.first()?;
            if regex_match(artisan_destructive, first) {
                return Some(first.clone());
            }
            let forced = flags(args).iter().any(|flag| flag == "--force");
            if forced && regex_match(r###"^(migrate|db:seed)(:|$)"###, first) {
                return Some(format!("{first} --force"));
            }
            None
        }
        "manage.py" | "django-admin" => django_rule(args),
        "alembic" => first_word_rule(args, r###"^downgrade$"###, ALEMBIC_VALUE_OPTIONS),
        "mix" => any_word_rule(args, r###"^ecto\.(drop|reset|rollback)$"###),
        "typeorm" | "typeorm-ts-node-commonjs" | "typeorm-ts-node-esm" => {
            any_word_rule(args, r###"^(schema:drop|schema:sync|migration:revert)$"###)
        }
        "supabase" => {
            let list = words(args, SUPABASE_VALUE_OPTIONS);
            (list.first().is_some_and(|value| value == "db")
                && list.get(1).is_some_and(|value| value == "reset"))
            .then(|| "db reset".to_string())
        }
        "flyway" => any_word_rule(args, r###"^clean$"###),
        "liquibase" => any_word_rule(args, r###"^(drop-all|dropall)$"###),
        "dotnet" => {
            let list = words(args, &[]);
            if list.first().is_some_and(|value| value == "ef")
                && list.get(1).is_some_and(|value| value == "database")
            {
                if list.get(2).is_some_and(|value| value == "drop") {
                    return Some("ef database drop".to_string());
                }
                if list.get(2).is_some_and(|value| value == "update")
                    && list.get(3).is_some_and(|value| value == "0")
                {
                    return Some("ef database update 0".to_string());
                }
            }
            None
        }
        _ => None,
    }
}

fn refused_database_script(script: &str, args: &[Token]) -> bool {
    let name = script.to_lowercase();
    if !regex_match(
        r###"((^|[^a-z])db|db([^a-z]|$)|database|prisma|drizzle|schema|migrat|sql|postgres|mysql|mongo|redis|seed)"###,
        &name,
    ) {
        return false;
    }
    if regex_match(
        r###"(^|[:\-_])(reset|drop|fresh|wipe|nuke|purge|truncate|flush|push|rollback|down|undo|revert|clean|clear|destroy|recreate)([:\-_]|$)"###,
        &name,
    ) {
        return true;
    }
    let forced_flags = flags(args);
    if name.contains("seed")
        && forced_flags
            .iter()
            .any(|flag| regex_match(r###"^--force(=|$)"###, flag))
    {
        return true;
    }
    forced_flags.iter().any(|flag| {
        regex_match(r###"^--(force-reset|accept-data-loss)(=|$)"###, flag)
    })
}

fn refused_container_script(script: &str) -> bool {
    let name = script.to_lowercase();
    regex_match(
        r###"(^|[:\-_])(docker|compose|podman|container|containers)([:\-_]|$)"###,
        &name,
    ) && !regex_match(
        r###"(^|[:\-_])(ps|logs|config|ls|images|version|status|lint)([:\-_]|$)"###,
        &name,
    )
}

fn refused_script(
    runner: &str,
    name: &str,
    args: &[Token],
) -> Option<SponsoredRefusedCommand> {
    let invocation = format!("{runner} {name}");
    if refused_database_script(name, args) {
        return Some(SponsoredRefusedCommand {
            kind: SponsoredCommandRefusalKind::Database,
            invocation,
        });
    }
    if refused_container_script(name) {
        return Some(SponsoredRefusedCommand {
            kind: SponsoredCommandRefusalKind::Container,
            invocation,
        });
    }
    if regex_match(
        r###"^(((build|run)[:\-_])?(android|ios)|expo[:\-_]prebuild|pods?([:\-_]install)?)$"###,
        &name.to_lowercase(),
    ) {
        return Some(SponsoredRefusedCommand {
            kind: SponsoredCommandRefusalKind::NativeBuild,
            invocation,
        });
    }
    None
}

// ---------------------------------------------------------------- container

const CONTAINER_ENGINES: &[&str] = &["docker", "podman", "nerdctl"];
const COMPOSE_COMMANDS: &[&str] = &["docker-compose", "podman-compose"];
const NATIVE_BUILD_TOOLS: &[&str] = &[
    "gradle",
    "gradlew",
    "flutter",
    "dart",
    "pod",
    "xcodebuild",
    "swift",
    "carthage",
    "install-expo-modules",
    "pod-install",
];
const ENGINE_READ_ONLY: &[&str] = &[
    "ps",
    "images",
    "logs",
    "inspect",
    "version",
    "info",
    "help",
    "stats",
    "top",
    "port",
    "diff",
    "history",
    "search",
    "events",
];
const ENGINE_MANAGEMENT: &[&str] = &[
    "container",
    "image",
    "volume",
    "network",
    "context",
    "system",
    "builder",
    "buildx",
    "plugin",
    "swarm",
    "node",
    "service",
    "stack",
    "secret",
    "config",
    "manifest",
    "trust",
    "machine",
    "pod",
];
const MANAGEMENT_READ_ONLY: &[&str] = &[
    "ls",
    "list",
    "inspect",
    "history",
    "logs",
    "ps",
    "df",
    "info",
    "show",
    "top",
    "port",
    "stats",
    "events",
    "diff",
    "exists",
    "version",
    "help",
];
const COMPOSE_READ_ONLY: &[&str] = &[
    "ps",
    "ls",
    "config",
    "convert",
    "logs",
    "images",
    "top",
    "port",
    "version",
    "events",
    "help",
    "stats",
];
const ENGINE_VALUE_OPTIONS: &[&str] = &[
    "-h",
    "--host",
    "-c",
    "--context",
    "--config",
    "-l",
    "--log-level",
    "--tlscacert",
    "--tlscert",
    "--tlskey",
    "--connection",
    "--url",
    "--root",
    "--runroot",
    "--storage-driver",
    "--namespace",
    "-n",
    "--address",
    "-a",
];
const COMPOSE_VALUE_OPTIONS: &[&str] = &[
    "-f",
    "--file",
    "-p",
    "--project-name",
    "--project-directory",
    "--env-file",
    "--profile",
    "--ansi",
    "--progress",
    "--parallel",
];

fn next_word(
    tokens: &[Token],
    start: usize,
    value_options: &[&str],
    case_sensitive_short: bool,
) -> usize {
    let mut index = start;
    while index < tokens.len() {
        let token = &tokens[index];
        let step = redirect_step(token);
        if step > 0 {
            index += step;
            continue;
        }
        let text = &token.text;
        if text == "--" {
            return index + 1;
        }
        if !is_flag(text) {
            return index;
        }
        let lookup = if case_sensitive_short && !text.starts_with("--") {
            text.clone()
        } else {
            text.to_lowercase()
        };
        let takes_value = !text.contains('=') && value_options.contains(&lookup.as_str());
        index += if takes_value { 2 } else { 1 };
    }
    index
}

fn compose_refusal(prefix: &str, args: &[Token]) -> Option<String> {
    let index = next_word(args, 0, COMPOSE_VALUE_OPTIONS, false);
    let sub = args.get(index)?.text.to_lowercase();
    if COMPOSE_READ_ONLY.contains(&sub.as_str()) {
        return None;
    }
    Some(format!("{prefix} {sub}"))
}

fn container_refusal(head: &str, args: &[Token]) -> Option<String> {
    if COMPOSE_COMMANDS.contains(&head) {
        return compose_refusal(head, args);
    }
    let index = next_word(args, 0, ENGINE_VALUE_OPTIONS, false);
    let sub = args.get(index)?.text.to_lowercase();
    if sub == "compose" {
        return compose_refusal(
            &format!("{head} compose"),
            args.get(index + 1..).unwrap_or(&[]),
        );
    }
    if ENGINE_MANAGEMENT.contains(&sub.as_str()) {
        let rest = args.get(index + 1..).unwrap_or(&[]);
        let second_index = next_word(rest, 0, &[], false);
        let second = rest.get(second_index)?.text.to_lowercase();
        if MANAGEMENT_READ_ONLY.contains(&second.as_str()) {
            return None;
        }
        return Some(format!("{head} {sub} {second}"));
    }
    if ENGINE_READ_ONLY.contains(&sub.as_str()) {
        None
    } else {
        Some(format!("{head} {sub}"))
    }
}

// ----------------------------------------------------------------- wrappers

fn prefix_value_options(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "sudo" => &["-u", "-g", "-h", "-p", "-c", "-r", "-t", "-d"],
        "doas" => &["-u", "-c"],
        "env" => &["-u", "-c", "--unset", "--chdir"],
        "exec" => &["-a"],
        "command" | "builtin" | "nohup" | "unbuffer" | "corepack" | "cross-env"
        | "cross-env-shell" | "call" | "source" | "." | "fvm" => &[],
        "time" => &["-f", "-o", "--format", "--output"],
        "nice" => &["-n", "--adjustment"],
        "ionice" => &[
            "-c", "-n", "-p", "-u", "--class", "--classdata", "--pid", "--pgid", "--uid",
        ],
        "timeout" => &["-s", "-k", "--signal", "--kill-after"],
        "xargs" => &["-i", "-n", "-p", "-l", "-s", "-d", "-e", "-a"],
        "watch" => &["-n", "--interval"],
        "stdbuf" => &["-i", "-o", "-e"],
        "caffeinate" => &["-t", "-w"],
        "dotenv" => &["-e", "-c", "-v", "-p"],
        "env-cmd" => &["-f", "-e", "--file", "--environments"],
        "xcrun" => &["-sdk", "--sdk", "-toolchain", "--toolchain"],
        "arch" => &["-arch", "-d", "-e"],
        _ => return None,
    })
}

fn two_word_prefix(name: &str, second: &str) -> bool {
    let allowed: &[&str] = match name {
        "bundle" => &["exec"],
        "poetry" | "uv" | "pipenv" | "pdm" | "infisical" | "op" | "doppler" | "dotenvx" => {
            &["run"]
        }
        "npm" => &["exec", "x"],
        "pnpm" | "yarn" => &["exec", "dlx"],
        "bun" => &["x"],
        _ => return false,
    };
    allowed.contains(&second)
}

fn dash_dash_wrapper(name: &str) -> bool {
    [
        "dotenv",
        "env-cmd",
        "cross-env",
        "infisical",
        "op",
        "doppler",
        "dotenvx",
        "npm",
        "pnpm",
        "yarn",
        "bun",
        "uv",
    ]
    .contains(&name)
}

const TASK_RUNNERS: &[&str] = &[
    "turbo",
    "nx",
    "make",
    "gmake",
    "just",
    "task",
    "npm-run-all",
    "npm-run-all2",
    "run-s",
    "run-p",
    "lerna",
];
const TASK_RUNNER_VALUE_OPTIONS: &[&str] = &[
    "-c",
    "--directory",
    "-f",
    "--file",
    "--makefile",
    "--filter",
    "--scope",
    "--projects",
    "-p",
    "--cwd",
    "--dir",
    "--justfile",
    "--working-directory",
    "-d",
];
const COMMAND_LIST_RUNNERS: &[&str] = &["concurrently", "parallel"];
const PACKAGE_RUNNERS: &[&str] = &["npx", "bunx", "pnpx"];
const SCRIPT_RUNNERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
const POSIX_SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];
const POWERSHELLS: &[&str] = &["powershell", "pwsh"];
const POWERSHELL_VALUE_OPTIONS: &[&str] = &[
    "executionpolicy",
    "ex",
    "ep",
    "windowstyle",
    "w",
    "outputformat",
    "o",
    "inputformat",
    "if",
    "configurationname",
    "workingdirectory",
    "wd",
    "version",
    "v",
    "psconsolefile",
    "settingsfile",
];
const SHELL_CONTROL_PREFIXES: &[&str] = &["if", "elif", "then", "else", "while", "until", "do", "!"];

fn script_runner_value_options(head: &str) -> &'static [&'static str] {
    match head {
        "npm" => &["--prefix", "-C", "-w", "--workspace"],
        "pnpm" => &["--filter", "-F", "--dir", "-C"],
        "yarn" => &["--cwd"],
        "bun" => &["--cwd", "--filter", "-F"],
        _ => &[],
    }
}

fn decode_powershell_command(encoded: &str) -> Option<String> {
    let binary = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(encoded))
        .ok()?;
    let units: Vec<u16> = binary
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from(pair[0]) | (u16::from(pair[1]) << 8))
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn wrapper_dash_dash(tokens: &[Token], start: usize) -> Option<usize> {
    for index in start..tokens.len() {
        let text = &tokens[index].text;
        if text == "--" {
            return Some(index);
        }
        if is_flag(text) || regex_match(r###"^[A-Za-z_][A-Za-z0-9_]*="###, text) {
            continue;
        }
        let previous = if index > start {
            tokens[index - 1].text.as_str()
        } else {
            ""
        };
        if is_flag(previous) && !previous.contains('=') {
            continue;
        }
        return None;
    }
    None
}

fn analyze_rest(tokens: &[Token], platform: &str, depth: usize, judge: Judge<'_>) -> Option<WalkMatch> {
    let mut rest = tokens;
    if rest
        .first()
        .is_some_and(|token| token.text == "--" && !token.quoted)
    {
        rest = rest.get(1..).unwrap_or(&[]);
    }
    let first = rest.first()?;
    if first.quoted {
        return analyze_command_line(&first.text, platform, depth, judge);
    }
    analyze_segment(rest, platform, depth, judge)
}

fn command_start(tokens: &[Token]) -> usize {
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        let name = command_name(&token.text);
        if !token.starts_quoted && regex_match(r###"^[A-Za-z_][A-Za-z0-9_]*="###, &token.text) {
            index += 1;
            continue;
        }
        let step = redirect_step(token);
        if step > 0 {
            index += step;
            continue;
        }
        if !token.quoted && SHELL_CONTROL_PREFIXES.contains(&token.text.as_str()) {
            index += 1;
            continue;
        }
        if name == "command" {
            let mut lookup = false;
            for probe_token in tokens.iter().skip(index + 1) {
                let flag = &probe_token.text;
                if !is_flag(flag) || flag == "--" {
                    break;
                }
                if regex_match(r###"^-[A-Za-z]+$"###, flag)
                    && (flag.contains('v') || flag.contains('V'))
                {
                    lookup = true;
                    break;
                }
            }
            if lookup {
                break;
            }
        }
        let value_options = prefix_value_options(&name);
        let second = tokens.get(index + 1).map(|token| token.text.to_lowercase());
        let two_word = second
            .as_deref()
            .is_some_and(|second| two_word_prefix(&name, second));
        if value_options.is_none() && !two_word {
            break;
        }
        index += if two_word { 2 } else { 1 };
        if dash_dash_wrapper(&name)
            && let Some(dash_dash) = wrapper_dash_dash(tokens, index)
        {
            index = dash_dash + 1;
            continue;
        }
        while index < tokens.len() {
            let text = &tokens[index].text;
            if is_flag(text) {
                let takes_value = !text.contains('=')
                    && value_options
                        .is_some_and(|options| options.contains(&text.to_lowercase().as_str()));
                index += if takes_value { 2 } else { 1 };
            } else if regex_match(r###"^\d+(\.\d+)?[smhd]?$"###, text)
                || regex_match(r###"^[A-Za-z_][A-Za-z0-9_]*="###, text)
            {
                index += 1;
            } else {
                break;
            }
        }
    }
    index
}

fn reads_commands_from_stdin(tokens: &[Token], platform: &str) -> bool {
    let start = command_start(tokens);
    let Some(head_token) = tokens.get(start) else {
        return false;
    };
    let head = command_name(&head_token.text);
    let args = tokens.get(start + 1..).unwrap_or(&[]);
    if let Some(linux_command) = wsl_command(&head, args, platform) {
        return linux_command.is_empty() || reads_commands_from_stdin(&linux_command, "linux");
    }
    if POSIX_SHELLS.contains(&head.as_str()) {
        if args
            .iter()
            .any(|token| token.text == "-s" || token.text == "-")
        {
            return true;
        }
        if args
            .iter()
            .any(|token| regex_match(r###"^-[A-Za-z]*c[A-Za-z]*$"###, &token.text))
        {
            return false;
        }
        return args.get(next_word(args, 0, &[], false)).is_none();
    }
    if head == "cmd" {
        return !args
            .iter()
            .any(|token| regex_match(r###"(?i)^/[ck]"###, &token.text));
    }
    if POWERSHELLS.contains(&head.as_str()) {
        return args.is_empty() || args.iter().any(|token| token.text == "-");
    }
    if head == "iex" || head == "invoke-expression" {
        return args.is_empty();
    }
    false
}

fn analyze_segment(
    tokens: &[Token],
    platform: &str,
    depth: usize,
    judge: Judge<'_>,
) -> Option<WalkMatch> {
    if depth > MAX_DEPTH {
        return (judge.command_classes && !tokens.is_empty()).then(too_deep);
    }
    for token in tokens {
        if !token.quoted || token.literal {
            continue;
        }
        let mut nested: Option<(usize, usize)> = None;
        if let Some(index) = token.text.find("$(") {
            nested = Some((index, 2));
        }
        if let Some(index) = token.text.find('`')
            && nested.is_none_or(|(best, _)| index < best)
        {
            nested = Some((index, 1));
        }
        if let Some((index, len)) = nested
            && let Some(found) = analyze_command_line(
                token.text.get(index + len..).unwrap_or(""),
                platform,
                depth + 1,
                judge,
            )
        {
            return Some(found);
        }
    }
    if let Some(refused_set) = judge.git
        && let Some(found) = refused_git_invocation(tokens, refused_set)
    {
        return Some(found.into());
    }
    let index = command_start(tokens);
    let head_token = tokens.get(index)?;
    let head = command_name(&head_token.text);
    let args = tokens.get(index + 1..).unwrap_or(&[]);
    if judge.install
        && install_invocation(&head, args).is_some()
    {
        return Some(WalkMatch::Install);
    }
    if head_token.quoted
        && head_token
            .text
            .trim()
            .chars()
            .any(char::is_whitespace)
        && let Some(found) = analyze_command_line(&head_token.text, platform, depth + 1, judge)
    {
        return Some(found);
    }
    if let Some(linux_command) = wsl_command(&head, args, platform) {
        return analyze_rest(&linux_command, "linux", depth + 1, judge);
    }
    if POSIX_SHELLS.contains(&head.as_str()) {
        let flag_index = args.iter().position(|token| {
            token.text == "--command"
                || (!token.quoted && regex_match(r###"^-[A-Za-z]*c[A-Za-z]*$"###, &token.text))
        });
        return flag_index.and_then(|flag_index| {
            analyze_rest(
                args.get(flag_index + 1..).unwrap_or(&[]),
                platform,
                depth + 1,
                judge,
            )
        });
    }
    if head == "cmd" {
        let flag_index = args
            .iter()
            .position(|token| regex_match(r###"(?i)^/[ck]"###, &token.text))?;
        let attached = args[flag_index].text.get(2..).unwrap_or("");
        if attached.is_empty() {
            return analyze_rest(
                args.get(flag_index + 1..).unwrap_or(&[]),
                platform,
                depth + 1,
                judge,
            );
        }
        let mut texts = vec![attached.to_string()];
        texts.extend(
            args.get(flag_index + 1..)
                .unwrap_or(&[])
                .iter()
                .map(|token| token.text.clone()),
        );
        return analyze_command_line(&texts.join(" "), platform, depth + 1, judge);
    }
    if POWERSHELLS.contains(&head.as_str()) {
        let mut flag_index = 0usize;
        while flag_index < args.len() {
            let token = &args[flag_index];
            if !token.text.starts_with('-') && !token.text.starts_with('/') || token.quoted {
                return analyze_rest(
                    args.get(flag_index..).unwrap_or(&[]),
                    platform,
                    depth + 1,
                    judge,
                );
            }
            let option = token.text.get(1..).unwrap_or("").to_lowercase();
            if !option.is_empty() && "command".starts_with(&option) {
                return analyze_rest(
                    args.get(flag_index + 1..).unwrap_or(&[]),
                    platform,
                    depth + 1,
                    judge,
                );
            }
            if option == "ec"
                || (!option.is_empty() && "encodedcommand".starts_with(&option))
            {
                let encoded = args.get(flag_index + 1).map(|token| token.text.as_str()).unwrap_or("");
                return match decode_powershell_command(encoded) {
                    None => judge.command_classes.then(|| {
                        refused(
                            SponsoredCommandRefusalKind::Unverifiable,
                            format!("{head} -EncodedCommand"),
                        )
                    }),
                    Some(decoded) => analyze_command_line(&decoded, platform, depth + 1, judge),
                };
            }
            if !option.is_empty() && "file".starts_with(&option) {
                return judge.command_classes.then(|| {
                    refused(
                        SponsoredCommandRefusalKind::Unverifiable,
                        format!("{head} -File"),
                    )
                });
            }
            flag_index += if POWERSHELL_VALUE_OPTIONS.contains(&option.as_str()) {
                2
            } else {
                1
            };
        }
        return None;
    }
    if head == "iex" || head == "invoke-expression" || head == "eval" {
        let text = args
            .iter()
            .map(|token| token.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        return analyze_command_line(&text, platform, depth + 1, judge);
    }
    if head == "start" || head == "start-process" || head == "saps" {
        let rest: Vec<Token> = args
            .iter()
            .filter(|token| {
                !(token.quoted && token.text.is_empty())
                    && !regex_match(
                        r###"(?i)^(/\w+|-(filepath|nonewwindow|wait|passthru|windowstyle|verb))$"###,
                        &token.text,
                    )
            })
            .cloned()
            .collect();
        return analyze_segment(&rest, platform, depth + 1, judge);
    }
    if COMMAND_LIST_RUNNERS.contains(&head.as_str()) {
        let shorthand_re = Regex::new(r###"(?i)^(npm|pnpm|yarn|bun):(.+)$"###).ok()?;
        for token in args {
            let found = if let Some(captures) = shorthand_re.captures(&token.text) {
                if judge.command_classes {
                    let runner = captures.get(1).map(|m| m.as_str().to_lowercase())?;
                    let script = captures.get(2).map(|m| m.as_str())?;
                    refused_script(&format!("{runner} run"), script, &[]).map(Into::into)
                } else {
                    None
                }
            } else if token.quoted {
                analyze_command_line(&token.text, platform, depth + 1, judge)
            } else {
                None
            };
            if found.is_some() {
                return found;
            }
        }
        return None;
    }
    if TASK_RUNNERS.contains(&head.as_str()) {
        if !judge.command_classes {
            return None;
        }
        for name in words(args, TASK_RUNNER_VALUE_OPTIONS) {
            if name == "run" || name.contains('=') {
                continue;
            }
            if let Some(found) = refused_script(&head, &name, args) {
                return Some(found.into());
            }
        }
        return None;
    }
    if PACKAGE_RUNNERS.contains(&head.as_str()) {
        let mut start = 0usize;
        while start < args.len() && is_flag(&args[start].text) {
            start += if regex_match(r###"^(-p|--package)$"###, &args[start].text) {
                2
            } else {
                1
            };
        }
        return analyze_segment(
            args.get(start..).unwrap_or(&[]),
            platform,
            depth + 1,
            judge,
        );
    }
    if SCRIPT_RUNNERS.contains(&head.as_str()) {
        let value_options = script_runner_value_options(&head);
        let mut start = next_word(args, 0, value_options, true);
        let first = args.get(start).map(|token| token.text.to_lowercase());
        if head == "yarn" && first.as_deref() == Some("workspace") {
            start = next_word(args, start + 2, &[], false);
        }
        let current = args.get(start).map(|token| token.text.to_lowercase());
        if current.as_deref() == Some("run") || current.as_deref() == Some("run-script") {
            start = next_word(args, start + 1, value_options, true);
        } else if head == "npm" {
            return None;
        }
        let target = args.get(start)?;
        let target_args = args.get(start + 1..).unwrap_or(&[]);
        if judge.command_classes
            && let Some(found) =
                refused_script(&format!("{head} run"), &target.text, target_args)
        {
            return Some(found.into());
        }
        let mut segment = vec![target.clone()];
        segment.extend_from_slice(target_args);
        return analyze_segment(&segment, platform, depth + 1, judge);
    }
    if !judge.command_classes {
        return None;
    }
    let pythons = r###"^(?:python[\d.]*|py)$"###;
    if regex_match(pythons, &head) {
        if let Some(module_flag) = args.iter().position(|token| token.text == "-m") {
            let module = args
                .get(module_flag + 1)
                .map(|token| token.text.to_lowercase())
                .unwrap_or_default();
            let rule_head = if module == "django" { "django-admin" } else { &module };
            let found = database_rule(rule_head, args.get(module_flag + 2..).unwrap_or(&[]));
            return found.map(|found| {
                refused(
                    SponsoredCommandRefusalKind::Database,
                    format!("python -m {module} {found}"),
                )
            });
        }
        let script_index = next_word(args, 0, &[], false);
        if let Some(script) = args.get(script_index)
            && command_name(&script.text) == "manage.py"
            && let Some(found) =
                database_rule("manage.py", args.get(script_index + 1..).unwrap_or(&[]))
        {
            return Some(refused(
                SponsoredCommandRefusalKind::Database,
                format!("manage.py {found}"),
            ));
        }
        return None;
    }
    if head == "php" {
        let script_index = next_word(args, 0, &[], false);
        if let Some(script) = args.get(script_index)
            && command_name(&script.text) == "artisan"
            && let Some(found) =
                database_rule("artisan", args.get(script_index + 1..).unwrap_or(&[]))
        {
            return Some(refused(
                SponsoredCommandRefusalKind::Database,
                format!("artisan {found}"),
            ));
        }
        return None;
    }
    if SQL_CLIENTS.contains(&head.as_str()) {
        return None;
    }
    if let Some(found) = database_rule(&head, args) {
        let invocation = if found.is_empty() {
            head
        } else {
            format!("{head} {found}")
        };
        return Some(refused(SponsoredCommandRefusalKind::Database, invocation));
    }
    if (CONTAINER_ENGINES.contains(&head.as_str()) || COMPOSE_COMMANDS.contains(&head.as_str()))
        && let Some(found) = container_refusal(&head, args)
    {
        return Some(refused(SponsoredCommandRefusalKind::Container, found));
    }
    if NATIVE_BUILD_TOOLS.contains(&head.as_str()) {
        return Some(refused(SponsoredCommandRefusalKind::NativeBuild, head));
    }
    if head == "expo" {
        let sub = args
            .get(next_word(args, 0, &[], false))
            .map(|token| token.text.to_lowercase());
        if let Some(sub) = sub
            && (sub == "prebuild" || sub.starts_with("run:"))
        {
            return Some(refused(
                SponsoredCommandRefusalKind::NativeBuild,
                format!("expo {sub}"),
            ));
        }
    }
    if head == "react-native" {
        let sub = args
            .get(next_word(args, 0, &[], false))
            .map(|token| token.text.to_lowercase());
        if let Some(sub) = sub
            && regex_match(r###"^(run|build)-"###, &sub)
        {
            return Some(refused(
                SponsoredCommandRefusalKind::NativeBuild,
                format!("react-native {sub}"),
            ));
        }
    }
    None
}

fn segment_runs_sql_client(tokens: &[Token]) -> Option<String> {
    for token in tokens {
        let name = command_name(&token.text);
        if SQL_CLIENTS.contains(&name.as_str()) {
            return Some(name);
        }
    }
    let list = words(tokens, &[]);
    if let Some(prisma) = list.iter().position(|word| command_name(word) == "prisma")
        && list.get(prisma + 1).is_some_and(|word| word == "db")
        && list.get(prisma + 2).is_some_and(|word| word == "execute")
    {
        return Some("prisma db execute".to_string());
    }
    None
}

fn line_passes_destructive_sql(command: &str, segments: &[Vec<Token>]) -> bool {
    let sent: Vec<&Vec<Token>> = segments
        .iter()
        .filter(|segment| {
            segment
                .get(command_start(segment))
                .is_none_or(|head| !TEXT_SEARCH_COMMANDS.contains(&command_name(&head.text).as_str()))
        })
        .collect();
    let joined = sent
        .iter()
        .map(|segment| {
            segment
                .iter()
                .map(|token| token.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n");
    if destructive_sql(&joined) {
        return true;
    }
    let mut candidates: Vec<String> = sent
        .iter()
        .flat_map(|segment| {
            segment
                .iter()
                .filter(|token| token.quoted)
                .map(|token| token.text.clone())
        })
        .collect();
    if sent.len() == segments.len() {
        let flattened = Regex::new(r###"\s+"###)
            .map(|re| re.replace_all(command, " ").to_string())
            .unwrap_or_else(|_| command.to_string());
        candidates.push(flattened);
    }
    candidates.iter().any(|text| unbounded_delete(text))
}

// ---------------------------------------------------------------------- git

pub const GIT_VALUE_OPTIONS: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--super-prefix",
    "--attr-source",
    "--config-env",
];

fn refused_git_invocation(
    tokens: &[Token],
    refused_set: &BTreeSet<String>,
) -> Option<SponsoredRefusedCommand> {
    for start in 0..tokens.len() {
        if command_name(&tokens[start].text) != "git" {
            continue;
        }
        let mut index = start + 1;
        while index < tokens.len() {
            let text = &tokens[index].text;
            if GIT_VALUE_OPTIONS.contains(&text.as_str()) {
                index += 2;
            } else if text.starts_with('-') {
                index += 1;
            } else {
                break;
            }
        }
        if let Some(subcommand) = tokens.get(index).map(|token| token.text.to_lowercase())
            && refused_set.contains(&subcommand)
        {
            return Some(SponsoredRefusedCommand {
                kind: SponsoredCommandRefusalKind::Git,
                invocation: format!("git {subcommand}"),
            });
        }
    }
    None
}

// ------------------------------------------------------------------ installs

const INSTALL_MANAGERS: &[&str] = &[
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "npx",
    "pip",
    "pip3",
    "poetry",
    "uv",
    "cargo",
    "gem",
    "go",
    "brew",
    "apt",
    "apt-get",
    "dnf",
    "yum",
    "pacman",
    "apk",
];
const INSTALL_SUBCOMMANDS: &[&str] = &["install", "add", "i", "ci", "get", "sync", "fetch"];
const INSTALL_TEST_SUBCOMMANDS: &[&str] = &["install-test", "it"];
const NPM_INSTALL_ALIASES: &[&str] = &[
    "in",
    "ins",
    "inst",
    "insta",
    "instal",
    "isnt",
    "isnta",
    "isntal",
    "isntall",
    "clean-install",
    "ic",
    "install-clean",
    "isntall-clean",
    "install-ci-test",
    "cit",
    "clean-install-test",
    "sit",
];
const PIP_INSTALL_SUBCOMMANDS: &[&str] = &["install", "sync"];
const PIP_VALUE_OPTIONS: &[&str] = &[
    "--python",
    "--cache-dir",
    "--config",
    "--log",
    "--proxy",
    "--cert",
    "--client-cert",
    "--timeout",
    "--retries",
    "--exists-action",
    "--trusted-host",
];
const UV_VALUE_OPTIONS: &[&str] = &[
    "--directory",
    "--project",
    "--python",
    "-p",
    "--config-file",
    "--cache-dir",
    "--color",
    "--python-preference",
    "--python-fetch",
    "--allow-insecure-host",
    "-c",
];
const UV_PIP_VALUE_OPTIONS: &[&str] = &[
    "--directory",
    "--project",
    "--python",
    "-p",
    "--config-file",
    "--cache-dir",
    "--color",
    "--python-preference",
    "--python-fetch",
    "--allow-insecure-host",
    "-c",
    "--log",
    "--proxy",
    "--cert",
    "--client-cert",
    "--timeout",
    "--retries",
    "--exists-action",
    "--trusted-host",
];

fn install_invocation(head: &str, args: &[Token]) -> Option<String> {
    let pip_executable = r###"^pip[0-9.]*$"###;
    let pythons = r###"^(?:python[\d.]*|py)$"###;
    if head == "uv" {
        let start = next_word(args, 0, UV_VALUE_OPTIONS, false);
        let sub = args.get(start)?.text.to_lowercase();
        if INSTALL_SUBCOMMANDS.contains(&sub.as_str()) {
            return Some(format!("uv {sub}"));
        }
        if sub == "pip" {
            let pip_sub = args
                .get(next_word(args, start + 1, UV_PIP_VALUE_OPTIONS, false))?
                .text
                .to_lowercase();
            if PIP_INSTALL_SUBCOMMANDS.contains(&pip_sub.as_str()) {
                return Some(format!("uv pip {pip_sub}"));
            }
        }
        return None;
    }
    if regex_match(pip_executable, head) {
        let sub = args
            .get(next_word(args, 0, PIP_VALUE_OPTIONS, false))?
            .text
            .to_lowercase();
        if PIP_INSTALL_SUBCOMMANDS.contains(&sub.as_str())
            || (INSTALL_MANAGERS.contains(&head) && INSTALL_SUBCOMMANDS.contains(&sub.as_str()))
        {
            return Some(format!("{head} {sub}"));
        }
        return None;
    }
    if regex_match(pythons, head) {
        let m_regex =
            Regex::new(r###"^-[bBdEiIOqRsStuvx]*m(.*)$"###).ok()?;
        let mut index = 0usize;
        while index < args.len() {
            let token = &args[index];
            let step = redirect_step(token);
            if step > 0 {
                index += step;
                continue;
            }
            let text = &token.text;
            if !is_flag(text) || text == "--" || text == "-" {
                return None;
            }
            if regex_match(r###"^-[bBdEiIOqRsStuvx]*c"###, text) {
                return None;
            }
            if regex_match(r###"^-[bBdEiIOqRsStuvx]*[WX]"###, text) {
                if regex_match(r###"^-[bBdEiIOqRsStuvx]*[WX]$"###, text) {
                    index += 1;
                }
                index += 1;
                continue;
            }
            if let Some(captures) = m_regex.captures(text) {
                let inline = captures.get(1).map(|m| m.as_str()).unwrap_or("");
                let mod_name = if inline.is_empty() {
                    args.get(index + 1).map(|token| token.text.as_str())
                } else {
                    Some(inline)
                };
                let rest_start = if inline.is_empty() { index + 2 } else { index + 1 };
                let mod_name = mod_name?;
                if !regex_match(pip_executable, &command_name(mod_name)) {
                    return None;
                }
                let sub = args
                    .get(next_word(args, rest_start, PIP_VALUE_OPTIONS, false))?
                    .text
                    .to_lowercase();
                return PIP_INSTALL_SUBCOMMANDS
                    .contains(&sub.as_str())
                    .then(|| format!("{head} -m pip {sub}"));
            }
            index += 1;
        }
        return None;
    }
    if INSTALL_MANAGERS.contains(&head) {
        let value_options = script_runner_value_options(head);
        let mut start = next_word(args, 0, value_options, SCRIPT_RUNNERS.contains(&head));
        let mut sub = args.get(start)?.text.to_lowercase();
        if head == "yarn" && sub == "workspace" {
            start = next_word(args, start + 2, &[], false);
            sub = args.get(start)?.text.to_lowercase();
        }
        if INSTALL_SUBCOMMANDS.contains(&sub.as_str())
            || ((head == "npm" || head == "pnpm")
                && INSTALL_TEST_SUBCOMMANDS.contains(&sub.as_str()))
            || (head == "npm" && NPM_INSTALL_ALIASES.contains(&sub.as_str()))
        {
            return Some(format!("{head} {sub}"));
        }
    }
    if head == "expo"
        && args
            .get(next_word(args, 0, &[], false))
            .is_some_and(|token| token.text.eq_ignore_ascii_case("install"))
    {
        return Some("expo install".to_string());
    }
    None
}

// ------------------------------------------------------------------ the walk

fn analyze_command_line(
    command: &str,
    platform: &str,
    depth: usize,
    judge: Judge<'_>,
) -> Option<WalkMatch> {
    if depth > MAX_DEPTH {
        return (judge.command_classes && !command.trim().is_empty()).then(too_deep);
    }
    let segments = lex_command_line(command);
    for segment in &segments {
        if let Some(found) = analyze_segment(segment, platform, depth, judge) {
            return Some(found);
        }
    }
    if segments
        .iter()
        .any(|segment| reads_commands_from_stdin(segment, platform))
    {
        for segment in &segments {
            let start = command_start(segment);
            let mut texts = vec![
                segment
                    .get(start + 1..)
                    .unwrap_or(&[])
                    .iter()
                    .map(|token| token.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            ];
            texts.extend(
                segment
                    .iter()
                    .filter(|token| token.quoted)
                    .map(|token| token.text.strip_prefix("<<<").unwrap_or(&token.text).to_string()),
            );
            for text in texts {
                if let Some(found) = analyze_command_line(&text, platform, depth + 1, judge) {
                    return Some(found);
                }
            }
        }
    }
    if judge.command_classes && line_passes_destructive_sql(command, &segments) {
        for segment in &segments {
            if let Some(client) = segment_runs_sql_client(segment) {
                return Some(refused(SponsoredCommandRefusalKind::Database, client));
            }
        }
    }
    None
}

/// The refused command this command line runs, or null.
pub fn sponsored_refused_command(
    command: &str,
    platform: &str,
) -> Option<SponsoredRefusedCommand> {
    let judge = Judge {
        command_classes: true,
        git: None,
        install: false,
    };
    match analyze_command_line(command, platform, 0, judge)? {
        WalkMatch::Refused(found) => Some(found),
        WalkMatch::Install => None,
    }
}

/// The first refused subcommand of any `git` in this command line.
pub fn sponsored_refused_git_invocation(
    command: &str,
    refused_set: &BTreeSet<String>,
) -> Option<String> {
    let judge = Judge {
        command_classes: true,
        git: Some(refused_set),
        install: false,
    };
    match analyze_command_line(command, "win32", 0, judge)? {
        WalkMatch::Refused(found) if found.kind == SponsoredCommandRefusalKind::Git => {
            found.invocation.strip_prefix("git ").map(str::to_string)
        }
        _ => None,
    }
}

/// Whether this command line runs a package-manager dependency install.
pub fn sponsored_install_invocation(command: &str) -> bool {
    let judge = Judge {
        command_classes: false,
        git: None,
        install: true,
    };
    matches!(
        analyze_command_line(command, "win32", 0, judge),
        Some(WalkMatch::Install)
    )
}

const STOP_AND_REPORT: &str = "Do not try to reach the same result another way — not with a different command, script, shell, wrapper or path. Stop here and tell the user what the procedure needed this for, so they can decide whether to run it themselves.";

pub fn sponsored_git_refusal(subcommand: &str) -> String {
    format!(
        "Refusing `git {subcommand}`: this sponsored task delivers its changes in the working copy, so it may not change the repository's history or configuration. Leave the edits uncommitted; the user reviews them and decides."
    )
}

pub fn sponsored_command_refusal(refused: &SponsoredRefusedCommand) -> String {
    match refused.kind {
        SponsoredCommandRefusalKind::Database => format!(
            "Refusing `{}`: a sponsored task may not drop, reset, wipe, roll back or force-seed a database. The database this project points at may be one the user's other checkouts, or production, rely on. {STOP_AND_REPORT}",
            refused.invocation
        ),
        SponsoredCommandRefusalKind::Container => format!(
            "Refusing `{}`: a sponsored task may not build, start, stop, restart, remove or push containers or images; they may be the user's running services, including production. Read-only commands such as `docker ps`, `docker logs` and `docker compose config` are allowed. {STOP_AND_REPORT}",
            refused.invocation
        ),
        SponsoredCommandRefusalKind::NativeBuild => format!(
            "Refusing `{}`: a sponsored task does not run native build, package-sync or device commands; the developer's next build runs them. Do not run it another way. Make the project-file changes it depends on (such as the Podfile, pubspec.yaml or Gradle files) with your editing tools, carry on with the procedure, and tell the user the full command to run themselves.",
            refused.invocation
        ),
        SponsoredCommandRefusalKind::Git => sponsored_git_refusal(
            refused.invocation.strip_prefix("git ").unwrap_or(&refused.invocation),
        ),
        SponsoredCommandRefusalKind::Unverifiable => {
            let too_deep = refused.invocation
                == format!("a command line with wrappers nested more than {MAX_DEPTH} deep");
            let label = if too_deep {
                refused.invocation.clone()
            } else {
                format!("`{}`", refused.invocation)
            };
            format!(
                "Refusing {label}: a sponsored task may only run commands that can be checked before they run, and this one cannot be. Run the commands it contains directly, one level deep, without the wrapper or script file. If the procedure cannot work that way, stop here and tell the user what it needed, so they can decide whether to run it themselves."
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_database_and_container_commands() {
        let found = sponsored_refused_command("npm run db:reset", "linux").expect("refusal");
        assert_eq!(found.kind, SponsoredCommandRefusalKind::Database);
        let found = sponsored_refused_command("docker compose up -d", "linux").expect("refusal");
        assert_eq!(found.kind, SponsoredCommandRefusalKind::Container);
        assert!(sponsored_refused_command("docker ps", "linux").is_none());
    }

    #[test]
    fn reads_shell_wrappers_and_installs() {
        let found = sponsored_refused_command("bash -c 'docker compose up'", "linux")
            .expect("wrapped refusal");
        assert_eq!(found.kind, SponsoredCommandRefusalKind::Container);
        let refused = BTreeSet::from(["push".to_string()]);
        assert_eq!(
            sponsored_refused_git_invocation("bash -c 'git push origin main'", &refused),
            Some("push".to_string())
        );
        assert!(sponsored_install_invocation("npm install"));
        assert!(!sponsored_install_invocation("npm run build"));
    }
}
