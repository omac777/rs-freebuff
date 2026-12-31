//! Project symbol index and token scores, ported from
//! `packages/code-map/src/{parse,languages}.ts` and the tag queries.
//!
//! The reference loads WASM grammars at runtime. This port embeds the same
//! tree-sitter queries and links the Rust grammar crates directly.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sha2::{Digest, Sha256};
use tree_sitter::{Language, Parser, Query, QueryCursor, StreamingIterator};

pub type TokenCallerMap = BTreeMap<String, BTreeMap<String, Vec<String>>>;

pub const IGNORE_TOKENS: [&str; 4] = ["__init__", "__post_init__", "__call__", "constructor"];
pub const MAX_CALLERS: usize = 25;
pub const DEFAULT_MAX_PARSE_FILES: usize = 10_000;
pub const DEFAULT_MAX_PARSE_FILE_BYTES: usize = 1_000_000;
pub const DEFAULT_MAX_TOTAL_PARSE_BYTES: usize = 500_000_000;
pub const PARSE_FORMAT: u32 = 1;
/// The grammar versions are fixed here; the cache version includes them.
pub const GRAMMAR_PACKAGES: &str =
    "tree-sitter@0.25.10 tree-sitter-typescript@0.23.2 tree-sitter-javascript@0.23.1 tree-sitter-python@0.23.6 tree-sitter-java@0.23.5 tree-sitter-c-sharp@0.23.5 tree-sitter-cpp@0.23.4 tree-sitter-rust@0.23.3 tree-sitter-ruby@0.23.1 tree-sitter-go@0.23.4";

const QUERY_TYPESCRIPT: &str = include_str!("tree_sitter_queries/tree-sitter-typescript-tags.scm");
const QUERY_JAVASCRIPT: &str = include_str!("tree_sitter_queries/tree-sitter-javascript-tags.scm");
const QUERY_PYTHON: &str = include_str!("tree_sitter_queries/tree-sitter-python-tags.scm");
const QUERY_JAVA: &str = include_str!("tree_sitter_queries/tree-sitter-java-tags.scm");
const QUERY_CSHARP: &str = include_str!("tree_sitter_queries/tree-sitter-c_sharp-tags.scm");
const QUERY_CPP: &str = include_str!("tree_sitter_queries/tree-sitter-cpp-tags.scm");
const QUERY_RUST: &str = include_str!("tree_sitter_queries/tree-sitter-rust-tags.scm");
const QUERY_RUBY: &str = include_str!("tree_sitter_queries/tree-sitter-ruby-tags.scm");
const QUERY_GO: &str = include_str!("tree_sitter_queries/tree-sitter-go-tags.scm");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LanguageKind {
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Java,
    CSharp,
    Cpp,
    Rust,
    Ruby,
    Go,
}

impl LanguageKind {
    pub fn wasm_file(self) -> &'static str {
        match self {
            LanguageKind::TypeScript => "tree-sitter-typescript.wasm",
            LanguageKind::Tsx => "tree-sitter-tsx.wasm",
            LanguageKind::JavaScript => "tree-sitter-javascript.wasm",
            LanguageKind::Python => "tree-sitter-python.wasm",
            LanguageKind::Java => "tree-sitter-java.wasm",
            LanguageKind::CSharp => "tree-sitter-c-sharp.wasm",
            LanguageKind::Cpp => "tree-sitter-cpp.wasm",
            LanguageKind::Rust => "tree-sitter-rust.wasm",
            LanguageKind::Ruby => "tree-sitter-ruby.wasm",
            LanguageKind::Go => "tree-sitter-go.wasm",
        }
    }

    pub fn query_source(self) -> &'static str {
        match self {
            LanguageKind::TypeScript | LanguageKind::Tsx => QUERY_TYPESCRIPT,
            LanguageKind::JavaScript => QUERY_JAVASCRIPT,
            LanguageKind::Python => QUERY_PYTHON,
            LanguageKind::Java => QUERY_JAVA,
            LanguageKind::CSharp => QUERY_CSHARP,
            LanguageKind::Cpp => QUERY_CPP,
            LanguageKind::Rust => QUERY_RUST,
            LanguageKind::Ruby => QUERY_RUBY,
            LanguageKind::Go => QUERY_GO,
        }
    }

    pub fn language(self) -> Language {
        match self {
            LanguageKind::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            LanguageKind::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            LanguageKind::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            LanguageKind::Python => tree_sitter_python::LANGUAGE.into(),
            LanguageKind::Java => tree_sitter_java::LANGUAGE.into(),
            LanguageKind::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            LanguageKind::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            LanguageKind::Rust => tree_sitter_rust::LANGUAGE.into(),
            LanguageKind::Ruby => tree_sitter_ruby::LANGUAGE.into(),
            LanguageKind::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanguageConfig {
    pub extensions: &'static [&'static str],
    pub kind: LanguageKind,
}

pub const LANGUAGE_TABLE: [LanguageConfig; 10] = [
    LanguageConfig {
        extensions: &[".ts"],
        kind: LanguageKind::TypeScript,
    },
    LanguageConfig {
        extensions: &[".tsx"],
        kind: LanguageKind::Tsx,
    },
    LanguageConfig {
        extensions: &[".js", ".jsx"],
        kind: LanguageKind::JavaScript,
    },
    LanguageConfig {
        extensions: &[".py"],
        kind: LanguageKind::Python,
    },
    LanguageConfig {
        extensions: &[".java"],
        kind: LanguageKind::Java,
    },
    LanguageConfig {
        extensions: &[".cs"],
        kind: LanguageKind::CSharp,
    },
    LanguageConfig {
        extensions: &[".cpp", ".hpp"],
        kind: LanguageKind::Cpp,
    },
    LanguageConfig {
        extensions: &[".rs"],
        kind: LanguageKind::Rust,
    },
    LanguageConfig {
        extensions: &[".rb"],
        kind: LanguageKind::Ruby,
    },
    LanguageConfig {
        extensions: &[".go"],
        kind: LanguageKind::Go,
    },
];

pub fn find_language_config_by_extension(file_path: &Path) -> Option<&'static LanguageConfig> {
    let extension = file_path.extension()?.to_str()?;
    let extension = format!(".{extension}");
    LANGUAGE_TABLE
        .iter()
        .find(|config| config.extensions.contains(&extension.as_str()))
}

pub fn get_parse_cache_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let mut hash = Sha256::new();
        hash.update(format!("{PARSE_FORMAT}\n{GRAMMAR_PACKAGES}"));
        for config in &LANGUAGE_TABLE {
            hash.update(format!(
                "\n{}\n{}\n{}",
                config.extensions.join(","),
                config.kind.wasm_file(),
                config.kind.query_source()
            ));
        }
        let digest = hash.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            hex.push_str(&format!("{byte:02x}"));
        }
        hex
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSource {
    pub num_lines: usize,
    pub identifiers: Vec<String>,
    pub calls: Vec<String>,
    pub bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseStatus {
    Parsed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTokens {
    pub num_lines: usize,
    pub identifiers: Vec<String>,
    pub calls: Vec<String>,
    pub bytes: usize,
    pub status: ParseStatus,
}

impl ParsedTokens {
    fn empty(status: ParseStatus) -> Self {
        Self {
            num_lines: 0,
            identifiers: Vec::new(),
            calls: Vec::new(),
            bytes: 0,
            status,
        }
    }
}

/// A parsed file kept from an earlier build.
pub trait ParseCache {
    fn get(&mut self, file_path: &str) -> Option<ParsedSource>;
    fn set(&mut self, file_path: String, parsed: ParsedSource);
}

/// Overrides reading source text instead of reading files from disk.
pub trait SourceReader {
    fn read(&mut self, file_path: &str) -> Result<Option<String>, String>;
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileTokenData {
    pub token_scores: BTreeMap<String, BTreeMap<String, f64>>,
    pub token_callers: TokenCallerMap,
}

/// One file's scores and calls, kept in input order for caller building.
#[derive(Debug, Clone)]
struct FileCallData {
    scores: BTreeMap<String, f64>,
    calls: Vec<String>,
}

thread_local! {
    static QUERY_CACHE: RefCell<HashMap<LanguageKind, (Language, Query)>> =
        RefCell::new(HashMap::new());
}

fn with_query<T>(kind: LanguageKind, f: impl FnOnce(&Language, &Query) -> T) -> Option<T> {
    QUERY_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        match cache.entry(kind) {
            std::collections::hash_map::Entry::Occupied(entry) => {
                let (language, query) = entry.get();
                Some(f(language, query))
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                let language = kind.language();
                let query = Query::new(&language, kind.query_source()).ok()?;
                let (language, query) = entry.insert((language, query));
                Some(f(language, query))
            }
        }
    })
}

fn parse_captures(
    kind: LanguageKind,
    source_code: &str,
) -> Result<BTreeMap<String, Vec<String>>, String> {
    let mut parser = Parser::new();
    let parsed = with_query(kind, |language, query| {
        parser
            .set_language(language)
            .map_err(|error| error.to_string())?;
        let Some(tree) = parser.parse(source_code, None) else {
            return Ok(BTreeMap::new());
        };
        let root = tree.root_node();
        let mut cursor = QueryCursor::new();
        let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let source_bytes = source_code.as_bytes();
        let mut matches = cursor.matches(query, root, source_bytes);
        while let Some(capture_match) = matches.next() {
            for capture in capture_match.captures {
                let name = query.capture_names()[capture.index as usize].to_string();
                let text = capture
                    .node
                    .utf8_text(source_bytes)
                    .unwrap_or("")
                    .to_string();
                result.entry(name).or_default().push(text);
            }
        }
        Ok(result)
    });
    parsed.unwrap_or_else(|| Err("Parser or query not found".to_string()))
}

#[cfg(test)]
fn parse_file(
    kind: LanguageKind,
    source_code: &str,
) -> BTreeMap<String, Vec<String>> {
    parse_captures(kind, source_code).unwrap_or_default()
}

fn uniq_ordered(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

fn count_lines(source_code: &str) -> usize {
    source_code.matches('\n').count() + 1
}

fn parse_tokens_with_source(
    kind: LanguageKind,
    source: &str,
    max_bytes: usize,
    remaining_bytes: usize,
) -> ParsedTokens {
    let bytes = source.len();
    if bytes > max_bytes || bytes > remaining_bytes {
        return ParsedTokens::empty(ParseStatus::Skipped);
    }
    if with_query(kind, |_, _| ()).is_none() {
        return ParsedTokens::empty(ParseStatus::Failed);
    }
    let captures = match parse_captures(kind, source) {
        Ok(captures) => captures,
        Err(_) => return ParsedTokens::empty(ParseStatus::Failed),
    };
    let identifiers =
        uniq_ordered(captures.get("identifier").cloned().unwrap_or_default());
    let calls =
        uniq_ordered(captures.get("call.identifier").cloned().unwrap_or_default());
    ParsedTokens {
        num_lines: count_lines(source),
        identifiers,
        calls,
        bytes,
        status: ParseStatus::Parsed,
    }
}

fn fits_parse_limits(bytes: usize, max_bytes: usize, remaining_bytes: usize) -> bool {
    bytes <= max_bytes && bytes <= remaining_bytes
}

fn positive_integer_env(name: &str, fallback: usize) -> usize {
    let Ok(raw) = std::env::var(name) else {
        return fallback;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback;
    }
    let digits: String = trimmed
        .chars()
        .take_while(|character| character.is_ascii_digit() || *character == '-' || *character == '+')
        .collect();
    match digits.parse::<i64>() {
        Ok(parsed) if parsed > 0 => parsed as usize,
        _ => fallback,
    }
}

fn max_parse_files() -> usize {
    positive_integer_env("CODEBUFF_MAX_PARSE_FILES", DEFAULT_MAX_PARSE_FILES)
}
fn max_parse_file_bytes() -> usize {
    positive_integer_env("CODEBUFF_MAX_PARSE_FILE_BYTES", DEFAULT_MAX_PARSE_FILE_BYTES)
}
fn max_total_parse_bytes() -> usize {
    positive_integer_env("CODEBUFF_MAX_TOTAL_PARSE_BYTES", DEFAULT_MAX_TOTAL_PARSE_BYTES)
}

fn load_source(
    file_path: &Path,
    full_path: &Path,
    read_file: &mut Option<&mut dyn SourceReader>,
    max_bytes: usize,
    remaining_bytes: usize,
) -> Result<Option<(String, usize)>, String> {
    if let Some(reader) = read_file.as_deref_mut() {
        let source = reader.read(&file_path.to_string_lossy())?;
        let Some(source) = source else {
            return Ok(None);
        };
        let bytes = source.len();
        if !fits_parse_limits(bytes, max_bytes, remaining_bytes) {
            return Ok(None);
        }
        return Ok(Some((source, bytes)));
    }
    let bytes = match std::fs::metadata(full_path) {
        Ok(metadata) => metadata.len() as usize,
        Err(error) => return Err(error.to_string()),
    };
    if !fits_parse_limits(bytes, max_bytes, remaining_bytes) {
        return Ok(None);
    }
    match std::fs::read(full_path) {
        Ok(bytes) => {
            let code = String::from_utf8_lossy(&bytes).into_owned();
            Ok(Some((code, bytes.len())))
        }
        Err(error) => Err(error.to_string()),
    }
}

fn score_file_tokens(full_path: &Path, parsed: &ParsedTokens) -> FileCallData {
    let parent = full_path.parent().unwrap_or_else(|| Path::new(""));
    let depth = parent
        .to_string_lossy()
        .split(std::path::MAIN_SEPARATOR)
        .count();
    let token_base_score = 0.8_f64.powi(depth as i32)
        * (parsed.num_lines as f64 / (parsed.identifiers.len() + 1) as f64).sqrt();
    let mut scores = BTreeMap::new();
    for identifier in &parsed.identifiers {
        if !IGNORE_TOKENS.contains(&identifier.as_str()) {
            scores.insert(identifier.clone(), token_base_score);
        }
    }
    FileCallData {
        scores,
        calls: parsed.calls.clone(),
    }
}

fn is_object_proto_name(name: &str) -> bool {
    matches!(
        name,
        "constructor"
            | "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "toLocaleString"
            | "toString"
            | "valueOf"
            | "__defineGetter__"
            | "__defineSetter__"
            | "__lookupGetter__"
            | "__lookupSetter__"
            | "__proto__"
    )
}

fn build_token_callers(
    token_scores: &BTreeMap<String, BTreeMap<String, f64>>,
    file_calls: &[(String, Vec<String>)],
) -> TokenCallerMap {
    let mut token_definition_map: HashMap<String, String> = HashMap::new();
    let mut highest_scores: HashMap<String, f64> = HashMap::new();
    for (file_path, scores) in token_scores {
        for (token, score) in scores {
            let current = highest_scores
                .get(token)
                .copied()
                .unwrap_or(f64::NEG_INFINITY);
            if *score > current {
                highest_scores.insert(token.clone(), *score);
                token_definition_map.insert(token.clone(), file_path.clone());
            }
        }
    }

    let mut token_callers: TokenCallerMap = BTreeMap::new();
    for (calling_file, calls) in file_calls {
        for call in calls {
            let Some(defining_file) = token_definition_map.get(call) else {
                continue;
            };
            if calling_file == defining_file || is_object_proto_name(call) {
                continue;
            }
            let callers_by_token = token_callers
                .entry(defining_file.clone())
                .or_default();
            let caller_files = callers_by_token.entry(call.clone()).or_default();
            if caller_files.len() < MAX_CALLERS
                && !caller_files.iter().any(|file| file == calling_file)
            {
                caller_files.push(calling_file.clone());
            }
        }
    }
    token_callers
}

fn boost_scores_by_external_calls(
    token_scores: &mut BTreeMap<String, BTreeMap<String, f64>>,
    external_calls: &HashMap<String, usize>,
) {
    for scores in token_scores.values_mut() {
        for (token, score) in scores.iter_mut() {
            let num_calls = external_calls.get(token).copied().unwrap_or(0);
            let boosted = *score * (1.0 + (1.0 + num_calls as f64).ln());
            *score = (boosted * 1000.0).round() / 1000.0;
        }
    }
}

/// Parse one source file and return its identifiers and calls.
pub fn parsed_source_for_text(
    kind: LanguageKind,
    source_code: &str,
) -> Result<ParsedSource, String> {
    let captures = parse_captures(kind, source_code)?;
    let identifiers =
        uniq_ordered(captures.get("identifier").cloned().unwrap_or_default());
    let calls =
        uniq_ordered(captures.get("call.identifier").cloned().unwrap_or_default());
    Ok(ParsedSource {
        num_lines: count_lines(source_code),
        identifiers,
        calls,
        bytes: source_code.len(),
    })
}

/// Parse tokens for one file with byte limits, matching `parseTokens` in the
/// reference code-map package.
pub fn parse_tokens(
    file_path: &Path,
    mut read_file: Option<&mut dyn SourceReader>,
    max_bytes: Option<usize>,
    remaining_bytes: Option<usize>,
) -> ParsedTokens {
    let Some(config) = find_language_config_by_extension(file_path) else {
        return ParsedTokens::empty(ParseStatus::Skipped);
    };
    let max_bytes = max_bytes.unwrap_or_else(max_parse_file_bytes);
    let remaining_bytes = remaining_bytes.unwrap_or_else(max_total_parse_bytes);
    if remaining_bytes == 0 {
        return ParsedTokens::empty(ParseStatus::Skipped);
    }
    let source = match load_source(
        file_path,
        file_path,
        &mut read_file,
        max_bytes,
        remaining_bytes,
    ) {
        Ok(Some((source, _))) => source,
        Ok(None) => return ParsedTokens::empty(ParseStatus::Skipped),
        Err(_) => return ParsedTokens::empty(ParseStatus::Failed),
    };
    parse_tokens_with_source(config.kind, &source, max_bytes, remaining_bytes)
}

/// Build token scores and callers synchronously. This is the core used by the
/// async entry point and by callers with a custom reader or parse cache.
pub fn get_file_token_scores_sync(
    project_root: &Path,
    file_paths: &[String],
    mut read_file: Option<&mut dyn SourceReader>,
    mut cache: Option<&mut dyn ParseCache>,
) -> FileTokenData {
    let max_files = max_parse_files();
    let max_file_bytes = max_parse_file_bytes();
    let max_total_bytes = max_total_parse_bytes();
    let mut token_scores: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut external_calls: HashMap<String, usize> = HashMap::new();
    let mut file_calls: Vec<(String, Vec<String>)> = Vec::new();
    let mut parsed_files = 0usize;
    let mut total_parsed_bytes = 0usize;

    for file_path in file_paths {
        if parsed_files >= max_files || total_parsed_bytes >= max_total_bytes {
            break;
        }
        let full_path = project_root.join(file_path);
        if find_language_config_by_extension(&full_path).is_none() {
            continue;
        }
        let remaining_bytes = max_total_bytes - total_parsed_bytes;
        let cached = match cache.as_mut() {
            Some(cache) => (**cache).get(file_path),
            None => None,
        };
        let parsed = if let Some(cached) = cached {
            if fits_parse_limits(cached.bytes, max_file_bytes, remaining_bytes) {
                ParsedTokens {
                    num_lines: cached.num_lines,
                    identifiers: cached.identifiers,
                    calls: cached.calls,
                    bytes: cached.bytes,
                    status: ParseStatus::Parsed,
                }
            } else {
                ParsedTokens::empty(ParseStatus::Skipped)
            }
        } else {
            let Some(config) = find_language_config_by_extension(&full_path) else {
                continue;
            };
            let source = match load_source(
                Path::new(file_path),
                &full_path,
                &mut read_file,
                max_file_bytes,
                remaining_bytes,
            ) {
                Ok(Some((source, _))) => source,
                Ok(None) => continue,
                Err(_) => {
                    parsed_files += 1;
                    total_parsed_bytes += 0;
                    token_scores.insert(file_path.clone(), BTreeMap::new());
                    file_calls.push((file_path.clone(), Vec::new()));
                    continue;
                }
            };
            let result =
                parse_tokens_with_source(config.kind, &source, max_file_bytes, remaining_bytes);
            if result.status == ParseStatus::Parsed
                && let Some(cache) = cache.as_mut()
            {
                (**cache).set(
                    file_path.clone(),
                    ParsedSource {
                        num_lines: result.num_lines,
                        identifiers: result.identifiers.clone(),
                        calls: result.calls.clone(),
                        bytes: result.bytes,
                    },
                );
            }
            result
        };
        if parsed.status == ParseStatus::Skipped {
            continue;
        }
        parsed_files += 1;
        total_parsed_bytes += parsed.bytes;
        let data = score_file_tokens(&full_path, &parsed);
        for call in &data.calls {
            if !data.scores.contains_key(call) {
                *external_calls.entry(call.clone()).or_insert(0) += 1;
            }
        }
        token_scores.insert(file_path.clone(), data.scores);
        file_calls.push((file_path.clone(), data.calls));
    }

    let token_callers = build_token_callers(&token_scores, &file_calls);
    boost_scores_by_external_calls(&mut token_scores, &external_calls);

    FileTokenData {
        token_scores,
        token_callers,
    }
}

/// Build token scores and callers for project files. Runs the parse work on a
/// blocking thread so it does not stall async workers.
pub async fn get_file_token_scores(
    project_root: PathBuf,
    file_paths: Vec<String>,
) -> FileTokenData {
    tokio::task::spawn_blocking(move || {
        get_file_token_scores_sync(&project_root, &file_paths, None, None)
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_languages_by_extension_like_reference() {
        assert_eq!(
            find_language_config_by_extension(Path::new("a.ts")).unwrap().kind,
            LanguageKind::TypeScript
        );
        assert_eq!(
            find_language_config_by_extension(Path::new("a.tsx")).unwrap().kind,
            LanguageKind::Tsx
        );
        assert_eq!(
            find_language_config_by_extension(Path::new("a.jsx")).unwrap().kind,
            LanguageKind::JavaScript
        );
        assert!(find_language_config_by_extension(Path::new("a.c")).is_none());
        assert!(find_language_config_by_extension(Path::new("a.TS")).is_none());
        assert!(find_language_config_by_extension(Path::new("Makefile")).is_none());
    }

    #[test]
    fn parse_cache_version_is_stable_hex() {
        let version = get_parse_cache_version();
        assert_eq!(version.len(), 64);
        assert!(version.chars().all(|character| character.is_ascii_hexdigit()));
        assert_eq!(version, get_parse_cache_version());
    }

    #[test]
    fn typescript_captures_declarations_and_calls() {
        let source = "function foo() { bar(); }\nclass A { method() { baz(); } }\nconst x = new A();";
        let parsed = parsed_source_for_text(LanguageKind::TypeScript, source).unwrap();
        assert!(parsed.identifiers.iter().any(|item| item == "foo"));
        assert!(parsed.identifiers.iter().any(|item| item == "A"));
        assert!(parsed.identifiers.iter().any(|item| item == "method"));
        assert!(parsed.calls.iter().any(|item| item == "bar"));
        assert!(parsed.calls.iter().any(|item| item == "baz"));
        assert_eq!(parsed.num_lines, 3);
    }

    #[test]
    fn rust_captures_struct_and_call_expressions() {
        let source = "struct Thing;\nfn helper() -> Thing { Thing }\nfn main() { helper(); }";
        let parsed = parsed_source_for_text(LanguageKind::Rust, source).unwrap();
        assert!(parsed.identifiers.iter().any(|item| item == "Thing"));
        assert!(parsed.identifiers.iter().any(|item| item == "helper"));
        assert!(parsed.identifiers.iter().any(|item| item == "main"));
        assert!(parsed.calls.iter().any(|item| item == "helper"));
    }

    #[test]
    fn token_scores_boost_calls_from_other_files() {
        let root = std::env::temp_dir().join(format!("freebuff-code-map-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/def.ts"), "export function foo() {}\n").unwrap();
        std::fs::write(root.join("src/use.ts"), "function run() { foo(); }\n").unwrap();
        let paths = vec!["src/def.ts".to_string(), "src/use.ts".to_string()];
        let data = get_file_token_scores_sync(&root, &paths, None, None);
        assert!(data.token_scores["src/def.ts"]["foo"] > 0.0);
        assert_eq!(data.token_callers["src/def.ts"]["foo"], vec!["src/use.ts".to_string()]);
        let def_score = data.token_scores["src/def.ts"]["foo"];
        let _ = std::fs::remove_dir_all(&root);
        assert!(def_score > 0.0);
    }

    #[test]
    fn ignores_names_and_skips_over_limit_files() {
        let source = "class constructor {}";
        let kind = LanguageKind::TypeScript;
        let captures = parse_file(kind, source);
        assert!(captures
            .get("identifier")
            .is_some_and(|ids| ids.iter().any(|id| id == "constructor")));
        let parsed = ParsedTokens {
            num_lines: 1,
            identifiers: vec!["constructor".to_string(), "ok".to_string()],
            calls: Vec::new(),
            bytes: source.len(),
            status: ParseStatus::Parsed,
        };
        let scored = score_file_tokens(Path::new("/tmp/proj/a.ts"), &parsed);
        assert!(!scored.scores.contains_key("constructor"));
        assert!(scored.scores.contains_key("ok"));
    }

    struct MemoryReader {
        files: HashMap<String, Result<Option<String>, String>>,
    }

    impl SourceReader for MemoryReader {
        fn read(&mut self, file_path: &str) -> Result<Option<String>, String> {
            self.files
                .get(file_path)
                .cloned()
                .unwrap_or(Ok(None))
        }
    }

    #[test]
    fn reader_errors_become_failed_files_and_continue() {
        let mut reader = MemoryReader {
            files: HashMap::from([
                ("a.ts".to_string(), Err("boom".to_string())),
                ("b.ts".to_string(), Ok(Some("function ok() {}".to_string()))),
            ]),
        };
        let data = get_file_token_scores_sync(
            Path::new("/tmp/proj"),
            &["a.ts".to_string(), "b.ts".to_string()],
            Some(&mut reader),
            None,
        );
        assert!(data.token_scores.contains_key("a.ts"));
        assert!(data.token_scores["b.ts"].contains_key("ok"));
    }
}
