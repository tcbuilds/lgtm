//! Frontmatter-backed rule files.
//!
//! Rule files carry a JSON-compatible YAML frontmatter object so the same
//! document can be consumed by Claude Code and by the embedded policy loader.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use thiserror::Error;

use super::{Rule, load_and_validate};

pub use super::frontmatter_sources::RULE_DOCUMENT_SOURCES;

/// Rule files compiled into the enforcement binary.
pub const RULE_FILE_SOURCES: &[(&str, &str)] = RULE_DOCUMENT_SOURCES;

/// Preserve the registry order that callers use for stable packet output.
pub(super) const RULE_ORDER: &[&str] = &[
    "no-committed-secrets",
    "no-swallowed-errors",
    "no-broad-exception-handling",
    "external-call-timeout",
    "public-input-validation",
    "sql-parameterization",
    "bounded-retries-loops",
    "destructive-operation-safeguards",
    "regression-test-required",
    "new-behavior-tests-required",
    "preserve-unrelated-user-changes",
    "new-dependency-review",
    "auth-change-security-review",
    "required-repository-commands",
    "evidence-claims-honest",
    "rust-no-unsafe",
    "rust-no-unwrap-expect",
    "typescript-no-any",
    "react-no-state-mutation",
    "react-unstable-key",
    "typescript-unsafe-unknown",
    "typescript-api-response-validation",
    "rust-spawn-cancellation",
    "rust-no-mutable-global",
    "react-effect-cleanup",
    "react-error-loading-states",
    "react-accessibility-review",
    "rust-async-timeout-review",
    "rust-id-unit-newtype-review",
    "go-ignored-error",
    "go-goroutine-cancellation",
    "go-mutable-global",
    "go-error-wrapping",
    "go-context-first-review",
    "function-size",
    "file-size",
    "function-complexity",
    "shell-safety-review",
    "shell-idempotency-review",
    "iac-validation-review",
    "config-schema-review",
    "ai-assisted-discipline",
    "commit-pr-evidence",
    "refactor-discipline-review",
    "documentation-change-review",
    "dependency-change-review",
    "performance-review",
    "endpoint-controls-review",
    "auth-input-enforcement",
    "public-endpoint-review",
    "safe-construction-review",
    "justification-metadata",
    "sql-migration-review",
    "cpp-review",
    "csharp-review",
    "jvm-review",
    "ui-accessibility-review",
    "ui-responsive-review",
    "test-naming-review",
    "determinism-review",
    "behavior-test-quality",
    "test-quality-guidance",
    "debugging-protocol",
    "sensitive-logging-review",
    "structured-observability-review",
    "boundary-error-review",
    "contextual-design-guidance",
    "naming-review",
    "module-boundary-review",
    "error-contract-review",
    "anti-slop-checklist",
    "state-machine-review",
    "check-then-act-atomicity",
    "cross-system-idempotency",
    "lease-fencing-review",
    "business-rule-authority-review",
    "event-ordering-duplicates",
    "state-failure-path-tests",
];

/// The machine-readable portion of a rule file.
#[derive(Debug, Clone, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RuleFrontmatter {
    pub description: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub globs: Option<String>,
    #[serde(default)]
    pub headings: Vec<String>,
    #[serde(default)]
    pub rules: Vec<Rule>,
}

/// Errors raised while loading rule-file frontmatter.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrontmatterError {
    #[error("rule file `{path}` has malformed frontmatter: {reason}")]
    Malformed { path: String, reason: String },
    #[error("rule file `{path}` has invalid rule data: {reason}")]
    InvalidRule { path: String, reason: String },
    #[error("duplicate rule id `{id}` in rule files `{first_path}` and `{duplicate_path}`")]
    DuplicateId {
        id: String,
        first_path: String,
        duplicate_path: String,
    },
    #[error(
        "normative heading `{heading}` appears in rule files `{first_path}` and `{duplicate_path}`"
    )]
    DuplicateHeading {
        heading: String,
        first_path: String,
        duplicate_path: String,
    },
    #[error("frontmatter registry differs from JSON registry: {details}")]
    RegistryMismatch { details: String },
    #[error(
        "frontmatter rule ids differ from RULE_ORDER: missing from rule files {missing:?}, unknown to RULE_ORDER {unknown:?}"
    )]
    RuleOrderMismatch {
        missing: Vec<String>,
        unknown: Vec<String>,
    },
    #[error("RULE_ORDER lists rule id `{id}` more than once")]
    DuplicateRuleOrderId { id: String },
    #[error("frontmatter schema is invalid: {0}")]
    Schema(String),
}

/// Load every rule declared in the embedded rule-file frontmatter.
pub fn load_registry() -> Result<Vec<Rule>, FrontmatterError> {
    order_rules(load_rule_files(RULE_FILE_SOURCES)?, RULE_ORDER)
}

/// Sort rules into `order`, rejecting any id absent from either side so a rule
/// renamed in its file cannot silently sort last, and rejecting ids listed
/// twice in `order` because set equality alone would accept them.
fn order_rules(mut rules: Vec<Rule>, order: &[&str]) -> Result<Vec<Rule>, FrontmatterError> {
    let loaded: BTreeSet<&str> = rules.iter().map(|rule| rule.id.as_str()).collect();
    let mut expected = BTreeSet::new();
    if let Some(id) = order.iter().find(|id| !expected.insert(**id)) {
        return Err(FrontmatterError::DuplicateRuleOrderId { id: id.to_string() });
    }
    if loaded != expected {
        return Err(FrontmatterError::RuleOrderMismatch {
            missing: expected
                .difference(&loaded)
                .map(|id| id.to_string())
                .collect(),
            unknown: loaded
                .difference(&expected)
                .map(|id| id.to_string())
                .collect(),
        });
    }
    rules.sort_by_key(|rule| order.iter().position(|candidate| *candidate == rule.id));
    Ok(rules)
}

/// Load a caller-supplied set of rule files, retaining path-specific errors for
/// malformed metadata and duplicate IDs.
pub fn load_rule_files(sources: &[(&str, &str)]) -> Result<Vec<Rule>, FrontmatterError> {
    let mut rules = Vec::new();
    let mut paths_by_id = BTreeMap::new();
    for (path, contents) in sources {
        let Some(frontmatter) = parse_file(path, contents)? else {
            continue;
        };
        for rule in frontmatter.rules {
            if let Some(first_path) = paths_by_id.insert(rule.id.clone(), (*path).to_string()) {
                return Err(FrontmatterError::DuplicateId {
                    id: rule.id,
                    first_path,
                    duplicate_path: (*path).to_string(),
                });
            }
            rules.push(rule);
        }
    }
    Ok(rules)
}

/// Return the normative headings declared by the embedded rule documents.
pub fn normative_headings() -> Result<std::collections::BTreeSet<String>, FrontmatterError> {
    let mut headings = std::collections::BTreeSet::new();
    let mut paths_by_heading = BTreeMap::new();
    for (path, contents) in RULE_DOCUMENT_SOURCES {
        if let Some(document) = parse_file(path, contents)? {
            for heading in document.headings {
                if let Some(first_path) = paths_by_heading.insert(heading.clone(), *path) {
                    return Err(FrontmatterError::DuplicateHeading {
                        heading,
                        first_path: first_path.to_string(),
                        duplicate_path: (*path).to_string(),
                    });
                }
                headings.insert(heading);
            }
        }
        if *path == "templates/claude-rules/CLAUDE.md" {
            for heading in marked_headings(contents) {
                if let Some(first_path) = paths_by_heading.insert(heading.clone(), *path) {
                    return Err(FrontmatterError::DuplicateHeading {
                        heading,
                        first_path: first_path.to_string(),
                        duplicate_path: (*path).to_string(),
                    });
                }
                headings.insert(heading);
            }
        }
    }
    Ok(headings)
}

/// Return the body Claude Code hands to a consumer after stripping metadata.
pub fn body(contents: &str) -> Result<&str, FrontmatterError> {
    split_frontmatter("<inline>", contents).map(|parts| parts.map_or(contents, |(_, body)| body))
}

pub(crate) fn parse_file(
    path: &str,
    contents: &str,
) -> Result<Option<RuleFrontmatter>, FrontmatterError> {
    let Some((raw, _)) = split_frontmatter(path, contents)? else {
        return Ok(None);
    };
    let (document, value) = parse_document(path, raw)?;
    super::frontmatter_schema::validate(path, &value)?;
    if !document.rules.is_empty() {
        let serialized = serde_json::to_string(&document.rules).map_err(|error| {
            FrontmatterError::InvalidRule {
                path: path.to_string(),
                reason: error.to_string(),
            }
        })?;
        load_and_validate(&serialized).map_err(|error| FrontmatterError::InvalidRule {
            path: path.to_string(),
            reason: error.to_string(),
        })?;
    }
    Ok(Some(document))
}

fn parse_document(
    path: &str,
    raw: &str,
) -> Result<(RuleFrontmatter, serde_json::Value), FrontmatterError> {
    if let Ok(value) = serde_json::from_str(raw) {
        serde_json::from_str::<UniqueKeys>(raw).map_err(|error| FrontmatterError::Malformed {
            path: path.to_string(),
            reason: error.to_string(),
        })?;
        return parse_value(path, value);
    }
    parse_yaml_shell(path, raw)
}

/// Proof that no JSON object at any depth repeats a key, which
/// `serde_json::Value` would otherwise resolve silently to the last entry.
struct UniqueKeys;

impl<'de> Deserialize<'de> for UniqueKeys {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueKeysVisitor)
    }
}

struct UniqueKeysVisitor;

impl<'de> Visitor<'de> for UniqueKeysVisitor {
    type Value = UniqueKeys;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value without duplicate object keys")
    }

    fn visit_unit<E>(self) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_bool<E>(self, _: bool) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_i64<E>(self, _: i64) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_u64<E>(self, _: u64) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_f64<E>(self, _: f64) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_str<E>(self, _: &str) -> Result<UniqueKeys, E> {
        Ok(UniqueKeys)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<UniqueKeys, A::Error> {
        while items.next_element::<UniqueKeys>()?.is_some() {}
        Ok(UniqueKeys)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<UniqueKeys, A::Error> {
        let mut seen = BTreeSet::new();
        while let Some(key) = entries.next_key::<String>()? {
            if seen.contains(&key) {
                return Err(A::Error::custom(format!(
                    "duplicate frontmatter key `{key}`"
                )));
            }
            seen.insert(key);
            entries.next_value::<UniqueKeys>()?;
        }
        Ok(UniqueKeys)
    }
}

fn parse_value(
    path: &str,
    value: serde_json::Value,
) -> Result<(RuleFrontmatter, serde_json::Value), FrontmatterError> {
    let document =
        serde_json::from_value(value.clone()).map_err(|error| FrontmatterError::Malformed {
            path: path.to_string(),
            reason: error.to_string(),
        })?;
    Ok((document, value))
}

/// Parse a closed YAML subset in which one forward cursor gives every line
/// exactly one owner, so no line is skipped.
fn parse_yaml_shell(
    path: &str,
    raw: &str,
) -> Result<(RuleFrontmatter, serde_json::Value), FrontmatterError> {
    let mut cursor = YamlCursor::new(path, raw);
    let mut object = serde_json::Map::new();
    loop {
        let unread = cursor.rest;
        let Some(line) = cursor.next_line() else {
            break;
        };
        if is_trivia(line) {
            cursor.require_source_text(line)?;
            continue;
        }
        let (key, value) = yaml_entry(line).map_err(|reason| cursor.malformed(reason))?;
        if object.contains_key(key) {
            return Err(cursor.malformed(format!("duplicate frontmatter key `{key}`")));
        }
        let parsed = if key == "rules" {
            cursor.rest = "";
            yaml_rules(&cursor, &unread[line.len() - value.len()..])?
        } else {
            cursor.require_source_text(line)?;
            yaml_field(&mut cursor, key, value.trim_matches(BLANKS))?
        };
        object.insert(key.to_string(), parsed);
    }
    if object.is_empty() {
        return Err(cursor.malformed(
            "expected description, paths, trigger, globs, headings, or rules metadata",
        ));
    }
    parse_value(path, serde_json::Value::Object(object))
}

/// The only characters YAML treats as separation within a line.
const BLANKS: [char; 2] = [' ', '\t'];

/// Forward-only reader over the frontmatter payload.
struct YamlCursor<'a> {
    path: &'a str,
    rest: &'a str,
    /// File line of the last consumed line; the opening `---` is line 1.
    line: usize,
}

impl<'a> YamlCursor<'a> {
    fn new(path: &'a str, raw: &'a str) -> Self {
        Self {
            path,
            rest: raw,
            line: 1,
        }
    }

    fn peek(&self) -> Option<&'a str> {
        if self.rest.is_empty() {
            return None;
        }
        let line = self
            .rest
            .split_once('\n')
            .map_or(self.rest, |(line, _)| line);
        Some(line.strip_suffix('\r').unwrap_or(line))
    }

    fn next_line(&mut self) -> Option<&'a str> {
        let line = self.peek()?;
        self.rest = self.rest.split_once('\n').map_or("", |(_, rest)| rest);
        self.line += 1;
        Some(line)
    }

    fn malformed(&self, reason: impl std::fmt::Display) -> FrontmatterError {
        FrontmatterError::Malformed {
            path: self.path.to_string(),
            reason: format!("line {}: {reason}", self.line),
        }
    }

    /// Reject characters outside YAML's printable set, and the raw line breaks
    /// that some YAML readers would split on.
    fn require_source_text(&self, line: &str) -> Result<(), FrontmatterError> {
        let is_source = |character| {
            matches!(
                character,
                '\t' | ' '..='~' | '\u{a0}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..
            ) && !matches!(character, '\u{2028}' | '\u{2029}')
        };
        if line.chars().all(is_source) {
            return Ok(());
        }
        Err(self.malformed("contains a character that YAML text does not allow unescaped"))
    }
}

/// Match a blank line or a whole-line comment.
fn is_trivia(line: &str) -> bool {
    let content = line.trim_start_matches(BLANKS);
    content.is_empty() || content.starts_with('#')
}

/// Split a column-zero `key: value` line, returning the text after the colon.
fn yaml_entry(line: &str) -> Result<(&str, &str), String> {
    if line.starts_with(BLANKS) {
        return Err("unexpected indented line; continuation lines are not supported".to_string());
    }
    let (raw_key, value) = line
        .split_once(':')
        .ok_or("expected a `key: value` field")?;
    let key =
        yaml_key(raw_key).ok_or_else(|| format!("invalid frontmatter key syntax `{raw_key}`"))?;
    if !matches!(
        key,
        "description" | "paths" | "trigger" | "globs" | "headings" | "rules"
    ) {
        return Err(format!("unknown frontmatter key `{key}`"));
    }
    if !value.is_empty() && !value.starts_with(BLANKS) {
        return Err(format!("{key} must have a space between `:` and its value"));
    }
    Ok((key, value))
}

/// Normalize a bare identifier or an identifier in one pair of matching quotes.
fn yaml_key(raw_key: &str) -> Option<&str> {
    let raw_key = raw_key.trim_end_matches(BLANKS);
    let key = match raw_key.chars().next()? {
        quote @ ('"' | '\'') => raw_key.strip_prefix(quote)?.strip_suffix(quote)?,
        _ => raw_key,
    };
    let is_identifier = !key.is_empty()
        && key
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'));
    is_identifier.then_some(key)
}

/// Parse one field other than `rules`, consuming the block lines it owns.
fn yaml_field(
    cursor: &mut YamlCursor,
    key: &str,
    value: &str,
) -> Result<serde_json::Value, FrontmatterError> {
    match (key, value) {
        ("paths", "") => return Ok(yaml_path_block(cursor)?.into()),
        ("globs", ">-") => return Ok(folded_globs(cursor)?.into()),
        ("paths" | "headings", _) => {
            let items: Vec<String> = serde_json::from_str(value).map_err(|error| {
                cursor.malformed(format!(
                    "{key} must be a JSON-compatible YAML sequence: {error}"
                ))
            })?;
            return Ok(items.into());
        }
        _ => {}
    }
    let continues = cursor
        .peek()
        .is_some_and(|line| line.starts_with(BLANKS) && !is_trivia(line));
    if continues {
        return Err(cursor.malformed(format!(
            "{key} must be a single-line string without continuation lines"
        )));
    }
    yaml_scalar(value)
        .map(serde_json::Value::String)
        .map_err(|reason| cursor.malformed(format!("{key} {reason}")))
}

/// Parse the rest of the payload as the JSON rule array that must end it.
fn yaml_rules(cursor: &YamlCursor, tail: &str) -> Result<serde_json::Value, FrontmatterError> {
    let rules: Vec<Rule> = serde_json::from_str(tail).map_err(|error| {
        cursor.malformed(format!(
            "rules must be a JSON-compatible YAML sequence: {error}"
        ))
    })?;
    serde_json::to_value(rules)
        .map_err(|error| cursor.malformed(format!("rules could not be represented: {error}")))
}

/// Consume `- item` lines that share the first item's indentation, with blank
/// lines and comments between them, up to the next column-zero field.
fn yaml_path_block(cursor: &mut YamlCursor) -> Result<Vec<String>, FrontmatterError> {
    let mut items = Vec::new();
    let mut block_indent = None;
    while let Some(line) = cursor.peek() {
        if !is_trivia(line) && !line.starts_with(BLANKS) {
            break;
        }
        cursor.next_line();
        cursor.require_source_text(line)?;
        if is_trivia(line) {
            continue;
        }
        let content = line.trim_start_matches(' ');
        let indent = line.len() - content.len();
        let item = content
            .strip_prefix("- ")
            .map(|item| item.trim_start_matches(' '))
            .filter(|item| !item.starts_with('\t'))
            .filter(|_| *block_indent.get_or_insert(indent) == indent)
            .ok_or_else(|| cursor.malformed("paths items must be equally indented `- ` strings"))?;
        let item = yaml_scalar(item.trim_end_matches(BLANKS))
            .map_err(|reason| cursor.malformed(format!("paths item {reason}")))?;
        items.push(item);
    }
    if items.is_empty() {
        return Err(cursor.malformed("paths must contain at least one path"));
    }
    Ok(items)
}

/// Consume a `>-` block whose lines are indented by exactly two spaces and
/// wrap only after a comma. Its text is literal, including `#` and quotes.
fn folded_globs(cursor: &mut YamlCursor) -> Result<String, FrontmatterError> {
    let mut joined = String::new();
    while let Some(line) = cursor.peek() {
        let is_top_level = !line.is_empty() && !line.starts_with(BLANKS);
        if is_top_level && (line.starts_with('#') || line.contains(':')) {
            break;
        }
        cursor.next_line();
        cursor.require_source_text(line)?;
        let content = line
            .strip_prefix("  ")
            .filter(|content| !content.starts_with(char::is_whitespace))
            .map(|content| content.trim_end_matches(BLANKS))
            .filter(|content| !content.is_empty())
            .ok_or_else(|| {
                cursor.malformed(
                    "globs folded lines must be nonblank and indented by exactly two spaces",
                )
            })?;
        if !joined.is_empty() {
            if !joined.ends_with(',') {
                return Err(cursor.malformed("globs folded lines may wrap only after a comma"));
            }
            joined.push(' ');
        }
        joined.push_str(content);
    }
    if joined.is_empty() {
        return Err(cursor.malformed("globs folded scalar must contain at least one line"));
    }
    Ok(joined)
}

/// Decode one trimmed single-line scalar that YAML must resolve to a string.
fn yaml_scalar(text: &str) -> Result<String, &'static str> {
    if let Some(rest) = text.strip_prefix('"') {
        return double_quoted(rest).ok_or("has an invalid double-quoted string");
    }
    if let Some(rest) = text.strip_prefix('\'') {
        return rest
            .strip_suffix('\'')
            .filter(|inner| !inner.replace("''", "").contains('\''))
            .map(|inner| inner.replace("''", "'"))
            .ok_or("has an invalid single-quoted string");
    }
    if !is_plain_syntax(text) || is_implicit_non_string(text) {
        return Err("must be a string; quote values that YAML could read as another type");
    }
    Ok(text.to_string())
}

/// Decode the text after an opening `"`, whose closing quote must end it.
fn double_quoted(rest: &str) -> Option<String> {
    let mut decoded = String::with_capacity(rest.len());
    let mut characters = rest.chars();
    loop {
        match characters.next()? {
            '"' => return characters.as_str().is_empty().then_some(decoded),
            '\\' => decoded.push(double_quoted_escape(&mut characters)?),
            character => decoded.push(character),
        }
    }
}

/// Decode one YAML 1.2.2 escape after its backslash.
fn double_quoted_escape(characters: &mut std::str::Chars) -> Option<char> {
    let hex_digits = match characters.next()? {
        '0' => return Some('\0'),
        'a' => return Some('\u{7}'),
        'b' => return Some('\u{8}'),
        't' | '\t' => return Some('\t'),
        'n' => return Some('\n'),
        'v' => return Some('\u{b}'),
        'f' => return Some('\u{c}'),
        'r' => return Some('\r'),
        'e' => return Some('\u{1b}'),
        literal @ (' ' | '"' | '/' | '\\') => return Some(literal),
        'N' => return Some('\u{85}'),
        '_' => return Some('\u{a0}'),
        'L' => return Some('\u{2028}'),
        'P' => return Some('\u{2029}'),
        'x' => 2,
        'u' => 4,
        'U' => 8,
        _ => return None,
    };
    let mut code_point = 0;
    for _ in 0..hex_digits {
        code_point = code_point * 16 + characters.next()?.to_digit(16)?;
    }
    char::from_u32(code_point)
}

/// Check that unquoted text has no YAML indicator, mapping, or comment syntax.
fn is_plain_syntax(text: &str) -> bool {
    const INDICATORS: &[char] = &[
        ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`',
    ];
    let block_indicator = text
        .strip_prefix(['-', '?', ':'])
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(BLANKS));
    let mapping_or_comment = text.ends_with(':')
        || [": ", ":\t", " #", "\t#"]
            .iter()
            .any(|marker| text.contains(marker));
    !(text.is_empty() || text.starts_with(INDICATORS) || block_indicator || mapping_or_comment)
}

/// Match whole tokens that YAML 1.2 Core or YAML 1.1 readers resolve to
/// something other than a string. Matching is lexical and case-sensitive.
fn is_implicit_non_string(text: &str) -> bool {
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    is_keyword(text)
        || is_core_decimal(unsigned)
        || is_integer(unsigned)
        || text
            .strip_prefix("0o")
            .is_some_and(|octal| is_run(octal, |byte| matches!(byte, b'0'..=b'7')))
        || is_legacy_float(text, unsigned)
        || matches!(unsigned, ".inf" | ".Inf" | ".INF")
        || matches!(text, ".nan" | ".NaN" | ".NAN")
        || is_timestamp(text)
}

#[rustfmt::skip]
fn is_keyword(text: &str) -> bool {
    matches!(
        text,
        "~" | "<<" | "=" | "y" | "Y" | "n" | "N"
            | "null" | "Null" | "NULL"
            | "true" | "True" | "TRUE"
            | "false" | "False" | "FALSE"
            | "yes" | "Yes" | "YES"
            | "no" | "No" | "NO"
            | "on" | "On" | "ON"
            | "off" | "Off" | "OFF"
    )
}

/// Match one or more bytes that all satisfy `accepts`.
fn is_run(text: &str, accepts: impl Fn(u8) -> bool) -> bool {
    !text.is_empty() && text.bytes().all(accepts)
}

fn is_digits(text: &str) -> bool {
    is_run(text, |byte| byte.is_ascii_digit())
}

/// Match `[0-9_]*`, YAML 1.1's digits with grouping underscores.
fn is_grouped(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'_')
}

/// Match `[0-9][0-9_]*`.
fn is_grouped_number(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_digit()) && is_grouped(text)
}

/// Match the base-60 groups after a number's first colon.
fn is_base_60(groups: &str) -> bool {
    groups
        .split(':')
        .all(|group| matches!(group.as_bytes(), [b'0'..=b'9'] | [b'0'..=b'5', b'0'..=b'9']))
}

/// Match `(D+(\.D*)?|\.D+)([eE][+-]?D+)?`.
fn is_core_decimal(unsigned: &str) -> bool {
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let valid_mantissa = match mantissa.split_once('.') {
        None => is_digits(mantissa),
        Some(("", fraction)) => is_digits(fraction),
        Some((whole, fraction)) => is_digits(whole) && (fraction.is_empty() || is_digits(fraction)),
    };
    valid_mantissa && is_digits(exponent.strip_prefix(['+', '-']).unwrap_or(exponent))
}

/// Match `[1-9][0-9_]*(:[0-5]?D)*|0[0-7_]+|0b[01_]+|0x[0-9a-fA-F_]+`.
fn is_integer(unsigned: &str) -> bool {
    if let Some(digits) = unsigned.strip_prefix('0') {
        return is_run(digits, |byte| matches!(byte, b'0'..=b'7' | b'_'))
            || digits
                .strip_prefix('b')
                .is_some_and(|binary| is_run(binary, |byte| matches!(byte, b'0' | b'1' | b'_')))
            || digits
                .strip_prefix('x')
                .is_some_and(|hex| is_run(hex, |byte| byte.is_ascii_hexdigit() || byte == b'_'));
    }
    match unsigned.split_once(':') {
        Some((leading, groups)) => is_grouped_number(leading) && is_base_60(groups),
        None => is_grouped_number(unsigned),
    }
}

/// Match `([+-]?D[0-9_]*\.[0-9_]*|\.D[0-9_]*)([eE][+-]D+)?` and the base-60
/// form `[+-]?D[0-9_]*(:[0-5]?D)+\.[0-9_]*`.
fn is_legacy_float(text: &str, unsigned: &str) -> bool {
    let is_base_60_float = unsigned.split_once('.').is_some_and(|(whole, fraction)| {
        is_grouped(fraction)
            && whole
                .split_once(':')
                .is_some_and(|(leading, groups)| is_grouped_number(leading) && is_base_60(groups))
    });
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "+0"));
    let valid_mantissa = match mantissa.split_once('.') {
        Some(("", fraction)) => text.starts_with('.') && is_grouped_number(fraction),
        Some((whole, fraction)) => is_grouped_number(whole) && is_grouped(fraction),
        None => false,
    };
    is_base_60_float || (valid_mantissa && exponent.strip_prefix(['+', '-']).is_some_and(is_digits))
}

/// Match a `YYYY-MM-DD` date or a date with a complete `H:MM:SS` clock.
fn is_timestamp(text: &str) -> bool {
    const DATE_LENGTH: usize = "YYYY-MM-DD".len();
    let Some(after_date) = strip_number(text, 4..=4)
        .and_then(|rest| strip_number(rest.strip_prefix('-')?, 1..=2))
        .and_then(|rest| strip_number(rest.strip_prefix('-')?, 1..=2))
    else {
        return false;
    };
    if after_date.is_empty() {
        return text.len() == DATE_LENGTH;
    }
    let clock = after_date.strip_prefix(['T', 't']).or_else(|| {
        after_date
            .starts_with(BLANKS)
            .then(|| after_date.trim_start_matches(BLANKS))
    });
    clock.and_then(strip_clock).is_some_and(is_zone_suffix)
}

/// Remove a leading run of digits whose full length is within `lengths`.
fn strip_number(text: &str, lengths: std::ops::RangeInclusive<usize>) -> Option<&str> {
    let rest = text.trim_start_matches(|character: char| character.is_ascii_digit());
    lengths.contains(&(text.len() - rest.len())).then_some(rest)
}

/// Remove `D{1,2}:D{2}:D{2}(\.D*)?`.
fn strip_clock(text: &str) -> Option<&str> {
    let rest = strip_number(text, 1..=2)?.strip_prefix(':')?;
    let rest = strip_number(rest, 2..=2)?.strip_prefix(':')?;
    let rest = strip_number(rest, 2..=2)?;
    Some(rest.strip_prefix('.').map_or(rest, |fraction| {
        fraction.trim_start_matches(|character: char| character.is_ascii_digit())
    }))
}

/// Match nothing, or `[ \t]*(Z|[+-]D{1,2}(:D{2})?)`.
fn is_zone_suffix(text: &str) -> bool {
    let zone = text.trim_start_matches(BLANKS);
    text.is_empty()
        || zone == "Z"
        || zone
            .strip_prefix(['+', '-'])
            .and_then(|offset| strip_number(offset, 1..=2))
            .is_some_and(|rest| {
                rest.is_empty()
                    || rest
                        .strip_prefix(':')
                        .and_then(|minutes| strip_number(minutes, 2..=2))
                        == Some("")
            })
}

fn marked_headings(contents: &str) -> Vec<String> {
    const PREFIX: &str = "<!-- lgtm-normative-headings: ";
    contents
        .lines()
        .find_map(|line| {
            line.strip_prefix(PREFIX)
                .and_then(|value| value.strip_suffix(" -->"))
        })
        .map(|value| {
            value
                .split(',')
                .map(|heading| heading.trim().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn split_frontmatter<'a>(
    path: &str,
    contents: &'a str,
) -> Result<Option<(&'a str, &'a str)>, FrontmatterError> {
    let Some(opening_end) = frontmatter_line_end(contents, 0) else {
        return Ok(None);
    };
    let rest = &contents[opening_end..];
    let mut offset = 0;
    let Some((raw, body)) = (loop {
        let Some(line_end) = rest[offset..].find('\n').map(|index| offset + index + 1) else {
            break None;
        };
        let line = rest[offset..line_end].trim_end_matches(['\r', '\n']);
        if line == "---" {
            break Some((&rest[..offset], &rest[line_end..]));
        }
        offset = line_end;
        if offset == rest.len() {
            break None;
        }
    }) else {
        return Err(FrontmatterError::Malformed {
            path: path.to_string(),
            reason: "opening delimiter has no closing `---`".to_string(),
        });
    };
    Ok(Some((raw, body)))
}

fn frontmatter_line_end(contents: &str, delimiter_start: usize) -> Option<usize> {
    if !contents[delimiter_start..].starts_with("---") {
        return None;
    }
    let newline_start = delimiter_start + 3;
    if contents[newline_start..].starts_with("\r\n") {
        return Some(newline_start + 2);
    }
    contents[newline_start..]
        .starts_with('\n')
        .then_some(newline_start + 1)
}

#[cfg(test)]
#[path = "frontmatter_tests.rs"]
mod tests;
