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

fn parse_yaml_shell(
    path: &str,
    raw: &str,
) -> Result<(RuleFrontmatter, serde_json::Value), FrontmatterError> {
    let mut object = serde_json::Map::new();
    for field in yaml_fields(path, raw)? {
        let value = match field.key {
            "description" => yaml_scalar(path, &field)?.into(),
            "paths" => yaml_list(path, &field)?.into(),
            "headings" => inline_list(path, &field)?.into(),
            "rules" => yaml_rules(path, &field)?,
            _ => yaml_string_field(path, &field)?.into(),
        };
        object.insert(field.key.to_string(), value);
    }
    parse_value(path, serde_json::Value::Object(object))
}

/// One top-level YAML field. `value` is the rest of the key's own line and
/// `tail` is everything after that line, including later fields.
struct YamlField<'a> {
    key: &'a str,
    value: &'a str,
    tail: &'a str,
}

/// Locate every top-level field once, rejecting malformed, unknown, and
/// repeated keys and values not separated from their key.
fn yaml_fields<'a>(path: &str, raw: &'a str) -> Result<Vec<YamlField<'a>>, FrontmatterError> {
    let malformed = |reason: String| FrontmatterError::Malformed {
        path: path.to_string(),
        reason,
    };
    let mut fields: Vec<YamlField> = Vec::new();
    let mut tail = raw;
    while !tail.is_empty() {
        let (line, rest) = tail.split_once('\n').unwrap_or((tail, ""));
        tail = rest;
        let Some((raw_key, value)) = yaml_top_level_entry(line) else {
            continue;
        };
        let key = yaml_key(raw_key)
            .ok_or_else(|| malformed(format!("invalid frontmatter key syntax `{raw_key}`")))?;
        if !matches!(
            key,
            "description" | "paths" | "trigger" | "globs" | "headings" | "rules"
        ) {
            return Err(malformed(format!("unknown frontmatter key `{key}`")));
        }
        if fields.iter().any(|field| field.key == key) {
            return Err(malformed(format!("duplicate frontmatter key `{key}`")));
        }
        if !value.trim().is_empty() && !value.starts_with([' ', '\t']) {
            return Err(malformed(format!(
                "{key} must have a space between `:` and its value"
            )));
        }
        fields.push(YamlField { key, value, tail });
    }
    if fields.is_empty() {
        return Err(malformed(
            "expected description, paths, trigger, globs, headings, or rules metadata".to_string(),
        ));
    }
    Ok(fields)
}

/// Split an unindented, non-comment line at its first colon.
fn yaml_top_level_entry(line: &str) -> Option<(&str, &str)> {
    if line.starts_with(|character: char| character.is_ascii_whitespace() || character == '#') {
        return None;
    }
    line.split_once(':')
}

/// Normalize a bare identifier or an identifier in one pair of matching quotes.
fn yaml_key(raw_key: &str) -> Option<&str> {
    let raw_key = raw_key.trim_end();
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

/// Parse the `rules:` tail, which must be the final top-level field.
fn yaml_rules(path: &str, field: &YamlField) -> Result<serde_json::Value, FrontmatterError> {
    let malformed = |reason: String| FrontmatterError::Malformed {
        path: path.to_string(),
        reason,
    };
    let rules: Vec<Rule> = serde_json::from_str(&format!("{}\n{}", field.value, field.tail))
        .map_err(|error| {
            malformed(format!(
                "rules must be a JSON-compatible YAML sequence: {error}"
            ))
        })?;
    serde_json::to_value(rules)
        .map_err(|error| malformed(format!("rules could not be represented: {error}")))
}

/// Read a field that must be a YAML string, rejecting every other shape
/// instead of keeping its raw syntax as text.
fn yaml_string_field(path: &str, field: &YamlField) -> Result<String, FrontmatterError> {
    let following = field
        .tail
        .lines()
        .take_while(|line| yaml_top_level_entry(line).is_none());
    let parsed = if field.key == "globs" && field.value.trim() == ">-" {
        folded_globs(following)
    } else {
        single_line_string(field.value, following)
    };
    parsed.map_err(|reason| FrontmatterError::Malformed {
        path: path.to_string(),
        reason: format!("{} {reason}", field.key),
    })
}

/// Join a `>-` block whose lines are indented by exactly two spaces and wrap
/// only after a comma.
fn folded_globs<'a>(lines: impl Iterator<Item = &'a str>) -> Result<String, &'static str> {
    let mut joined = String::new();
    for line in lines {
        let content = line
            .strip_prefix("  ")
            .filter(|content| !content.starts_with(char::is_whitespace))
            .map(str::trim_end)
            .filter(|content| !content.is_empty())
            .ok_or("folded lines must be nonblank and indented by exactly two spaces")?;
        if !joined.is_empty() {
            if !joined.ends_with(',') {
                return Err("folded lines may wrap only after a comma");
            }
            joined.push(' ');
        }
        joined.push_str(content);
    }
    if joined.is_empty() {
        return Err("folded scalar must contain at least one line");
    }
    Ok(joined)
}

fn single_line_string<'a>(
    value: &str,
    mut following: impl Iterator<Item = &'a str>,
) -> Result<String, &'static str> {
    if following.any(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#')) {
        return Err("must be a single-line string without continuation lines");
    }
    let value = value.trim();
    if value.starts_with('"') {
        return serde_json::from_str(&json_escapes(value))
            .map_err(|_| "has an invalid double-quoted string");
    }
    if let Some(rest) = value.strip_prefix('\'') {
        return rest
            .strip_suffix('\'')
            .filter(|inner| !inner.replace("''", "").contains('\''))
            .map(|inner| inner.replace("''", "'"))
            .ok_or("has an invalid single-quoted string");
    }
    if !is_plain_yaml_string(value) {
        return Err("must be a string; quote values that YAML could read as another type");
    }
    Ok(value.to_string())
}

/// Rewrite YAML's `\xHH` escape as JSON's `\u00HH`. The JSON parser still
/// validates the digits and rejects every other unknown escape.
fn json_escapes(quoted: &str) -> String {
    let mut json = String::with_capacity(quoted.len());
    let mut characters = quoted.chars();
    while let Some(character) = characters.next() {
        json.push(character);
        if character == '\\' {
            match characters.next() {
                Some('x') => json.push_str("u00"),
                Some(escaped) => json.push(escaped),
                None => {}
            }
        }
    }
    json
}

/// Accept an unquoted scalar only when YAML must resolve it to that same text.
fn is_plain_yaml_string(value: &str) -> bool {
    const INDICATORS: &[char] = &[
        ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`',
    ];
    let block_indicator = value
        .strip_prefix(['-', '?', ':'])
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace));
    let mapping_or_comment = value.ends_with(':')
        || [": ", ":\t", " #", "\t#"]
            .iter()
            .any(|marker| value.contains(marker));
    let keyword = matches!(
        value.to_ascii_lowercase().as_str(),
        "" | "~" | "null" | "true" | "false" | "yes" | "no" | "on" | "off"
    );
    !(value.starts_with(INDICATORS)
        || block_indicator
        || mapping_or_comment
        || keyword
        || resembles_yaml_number(value))
}

/// Match YAML 1.1 and 1.2 numbers and timestamps, and nothing that merely
/// contains digits, such as the version `1.2.3`.
fn resembles_yaml_number(value: &str) -> bool {
    let lowercase = value.to_ascii_lowercase();
    let unsigned = lowercase.strip_prefix(['+', '-']).unwrap_or(&lowercase);
    matches!(unsigned, ".inf" | ".nan")
        || is_radix_integer(unsigned)
        || is_decimal_number(unsigned)
        || is_timestamp(&lowercase)
}

fn is_radix_integer(value: &str) -> bool {
    [("0x", 16), ("0o", 8), ("0b", 2)]
        .iter()
        .any(|(prefix, radix)| {
            value.strip_prefix(prefix).is_some_and(|digits| {
                !digits.is_empty()
                    && digits
                        .chars()
                        .all(|digit| digit == '_' || digit.is_digit(*radix))
            })
        })
}

/// Match an integer or a float with at most one decimal point, an optional
/// exponent, and YAML 1.1 underscores and base-60 `:` groups.
fn is_decimal_number(value: &str) -> bool {
    let is_digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let is_grouped = |text: &str| {
        text.bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'_')
    };
    let (mantissa, exponent) = match value.split_once('e') {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (value, None),
    };
    let valid_exponent = exponent.is_none_or(|exponent| {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        !digits.is_empty() && is_digits(digits)
    });
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut groups = whole.split(':');
    let leading = groups.next().unwrap_or_default();
    let valid_base_60 =
        groups.all(|group| matches!(group.as_bytes(), [b'0'..=b'9'] | [b'0'..=b'5', b'0'..=b'9']));
    valid_exponent
        && valid_base_60
        && mantissa.starts_with(|first: char| first.is_ascii_digit() || first == '.')
        && mantissa.contains(|character: char| character.is_ascii_digit())
        && is_grouped(leading)
        && is_grouped(fraction)
}

/// Match a lowercased `YYYY-MM-DD` date, alone or followed by a time.
fn is_timestamp(value: &str) -> bool {
    let date_end = value.find(['t', ' ', '\t']).unwrap_or(value.len());
    let (date, time) = value.split_at(date_end);
    let parts: Vec<&str> = date.split('-').collect();
    let [year, month, day] = parts[..] else {
        return false;
    };
    let is_number = |text: &str, lengths: std::ops::RangeInclusive<usize>| {
        lengths.contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit())
    };
    let valid_date = is_number(year, 4..=4) && is_number(month, 1..=2) && is_number(day, 1..=2);
    if time.is_empty() {
        return valid_date && month.len() == 2 && day.len() == 2;
    }
    let clock = time
        .strip_prefix('t')
        .unwrap_or_else(|| time.trim_start_matches([' ', '\t']));
    valid_date
        && clock.contains(':')
        && clock.starts_with(|first: char| first.is_ascii_digit())
        && clock
            .chars()
            .all(|character| character.is_ascii_digit() || "+-.: \tz".contains(character))
}

fn yaml_scalar(path: &str, field: &YamlField) -> Result<String, FrontmatterError> {
    let value = field.value.trim();
    if value.starts_with('"') {
        return serde_json::from_str(value).map_err(|error| FrontmatterError::Malformed {
            path: path.to_string(),
            reason: format!("{} must be a string: {error}", field.key),
        });
    }
    Ok(value.trim_matches('\'').to_string())
}

fn yaml_list(path: &str, field: &YamlField) -> Result<Vec<String>, FrontmatterError> {
    if !field.value.trim().is_empty() {
        return inline_list(path, field);
    }
    let key = field.key;
    let mut values = Vec::new();
    for line in field.tail.lines().take_while(|line| line.starts_with(' ')) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(value) = trimmed.strip_prefix("- ") else {
            return Err(FrontmatterError::Malformed {
                path: path.to_string(),
                reason: format!("{key} must be a JSON-compatible YAML sequence"),
            });
        };
        values.push(value.trim_matches('"').to_string());
    }
    if values.is_empty() {
        return Err(FrontmatterError::Malformed {
            path: path.to_string(),
            reason: format!("{key} must contain at least one path"),
        });
    }
    Ok(values)
}

fn inline_list(path: &str, field: &YamlField) -> Result<Vec<String>, FrontmatterError> {
    serde_json::from_str(field.value.trim()).map_err(|error| FrontmatterError::Malformed {
        path: path.to_string(),
        reason: format!(
            "{} must be a JSON-compatible YAML sequence: {error}",
            field.key
        ),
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
