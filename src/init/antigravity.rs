//! Merge LGTM's rule directories into an Antigravity rules manifest.
//!
//! Owner content is kept as parsed JSON. Callers check the destination, read it
//! under the size cap, decide whether a missing file may be created, and write.

use std::path::{Component, Path, PathBuf};

use serde::de::Error;
use serde_json::{Map, Value, json};

use super::config::{check_readable, index_json, replace_numbers};
use super::fs::{preflight_file_targets, preflight_targets, read_if_exists};
use super::{InitError, MAX_READ_BYTES};

const TOP_DIRECTORY: &str = ".claude/rules";
const PATTERNS_DIRECTORY: &str = ".claude/rules/patterns";
const ENTRY_RULE: &str = "standards.md";
const ENTRY_RULE_PATH: &str = ".claude/rules/standards.md";
/// Both spellings Antigravity accepts for the entry rule in a filter.
const ENTRY_RULE_SPELLINGS: [&str; 2] = [ENTRY_RULE, "standards"];

/// Which Antigravity configuration a manifest belongs to.
#[derive(Debug, Clone, Copy)]
pub(super) enum BridgeScope {
    /// The user's personal manifest, below the home directory.
    Global,
    /// A project whose `AGENTS.md` already carries the entry rule.
    WorkspaceWithEntry,
    /// A project where the rule directory is the only source of the entry rule.
    WorkspaceOnly,
}

impl BridgeScope {
    /// The fixed manifest destination below `root`.
    pub(super) fn target(self, root: &Path) -> PathBuf {
        match self {
            Self::Global => root.join(".gemini/config/rules.json"),
            Self::WorkspaceWithEntry | Self::WorkspaceOnly => root.join(".agents/rules.json"),
        }
    }

    /// Whether the rule directory leaves out the entry rule. A project does so
    /// when its `AGENTS.md` supplies that rule. The personal manifest does so
    /// without a replacement, so as not to repeat a project's own guidance.
    fn excludes_entry_rule(self) -> bool {
        self.exclusion_reason().is_some()
    }

    /// Why the entry rule is left out, and what an owner route to it may do.
    fn exclusion_reason(self) -> Option<&'static str> {
        match self {
            Self::WorkspaceWithEntry => Some(
                "LGTM excludes standards.md because the managed AGENTS.md block supplies it; Antigravity may load standards.md twice.",
            ),
            Self::Global => Some(
                "The personal bridge excludes standards.md to avoid duplicating a project's always-on guidance. It provides no always-on replacement; Antigravity may load standards.md twice in an initialized project.",
            ),
            Self::WorkspaceOnly => None,
        }
    }

    /// How a new entry spells a rule directory. A project manifest stays
    /// portable; a personal one has no project to be relative to.
    fn directory_path(self, root: &Path, relative: &str) -> Result<String, InitError> {
        match self {
            Self::Global => absolute_directory(root, relative),
            Self::WorkspaceWithEntry | Self::WorkspaceOnly => Ok(relative.to_string()),
        }
    }
}

/// One manifest merge.
#[derive(Debug)]
pub(super) struct PlannedManifest {
    /// The merged file, or `None` when it already has every LGTM entry.
    pub(super) bytes: Option<Vec<u8>>,
    /// Owner entries that work against the entry rule's exclusion. They are kept
    /// and reported even when nothing else changes.
    pub(super) warnings: Vec<String>,
}

/// Merge LGTM's entries into the existing manifest.
pub(super) fn plan_manifest(
    root: &Path,
    scope: BridgeScope,
    existing: Option<&str>,
) -> Result<PlannedManifest, InitError> {
    plan_manifest_at(root, &resolve_root(root)?, scope, existing)
}

/// Merge below a root that the caller has already resolved. `spelled_root` is
/// only a second spelling that owner entries may use; new personal entries are
/// always written below `resolved_root`.
pub(super) fn plan_manifest_at(
    spelled_root: &Path,
    resolved_root: &Path,
    scope: BridgeScope,
    existing: Option<&str>,
) -> Result<PlannedManifest, InitError> {
    let target = match scope {
        BridgeScope::Global => scope.target(resolved_root),
        BridgeScope::WorkspaceWithEntry | BridgeScope::WorkspaceOnly => scope.target(spelled_root),
    };
    let OwnerManifest {
        fields: original,
        numbers,
    } = match existing {
        None => OwnerManifest::default(),
        Some(contents) => validate_manifest(&target, contents)?,
    };
    let mut merged = original.clone();
    let roots = [resolved_root, spelled_root];
    merge_entries(&target, &roots, scope, &mut merged)?;
    let warnings = entry_rule_conflicts(&target, &roots, scope, &merged);
    let bytes = if merged == original {
        None
    } else {
        Some(render(&target, &Value::Object(merged), &numbers)?)
    };
    Ok(PlannedManifest { bytes, warnings })
}

/// Describe each owner entry that asks for the entry rule LGTM excludes. Which
/// filter Antigravity prefers is unproven, so the text claims no outcome.
fn entry_rule_conflicts(
    target: &Path,
    roots: &[&Path],
    scope: BridgeScope,
    manifest: &Map<String, Value>,
) -> Vec<String> {
    let Some(exclusion) = scope.exclusion_reason() else {
        return Vec::new();
    };
    let entries = manifest.get("entries").and_then(Value::as_array);
    let mut conflicts = Vec::new();
    for (index, entry) in entries.into_iter().flatten().enumerate() {
        let reason = if names_path(entry, roots, scope, ENTRY_RULE_PATH) {
            "routes directly to"
        } else if names_path(entry, roots, scope, TOP_DIRECTORY)
            && entry.get("include_only").is_some_and(lists_entry_rule)
        {
            "has an include_only filter that names"
        } else {
            continue;
        };
        conflicts.push(format!(
            "warning: {} entries[{index}] {reason} {ENTRY_RULE}; LGTM kept the entry. {exclusion}",
            target.display()
        ));
    }
    conflicts
}

/// Check a project manifest that a Pi-only init installs beside but must not
/// change. An entry that would load the entry rule next to the managed
/// `AGENTS.md` block is an error; the result holds the owner's warnings. A
/// manifest that cannot be inspected safely is reported, not judged.
pub(super) fn check_unselected_manifest(root: &Path) -> Result<Vec<String>, InitError> {
    let target = BridgeScope::WorkspaceWithEntry.target(root);
    // The file is not selected, so whatever is wrong with it cannot stop init.
    let Ok(inspected) = inspect_workspace_entries(root, &target) else {
        return Ok(vec![
            "Could not check .agents/rules.json for duplicate standards; --agent pi left it unchanged."
                .to_string(),
        ]);
    };
    let Some((resolved, entries)) = inspected else {
        return Ok(Vec::new());
    };
    let roots = [resolved.as_path(), root];
    let names = |entry: &Value, relative: &str| {
        names_path(entry, &roots, BridgeScope::WorkspaceWithEntry, relative)
    };
    let mut warnings = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let is_top = names(entry, TOP_DIRECTORY);
        if is_top && !omits_entry_rule(entry) {
            return Err(InitError::UnwritableTarget {
                path: target,
                reason: format!(
                    "entries[{index}] can load standards.md alongside the managed AGENTS.md block; --agent pi cannot change this manifest. Run lgtm init for all project surfaces or lgtm init --rules-only for guidance only."
                ),
            });
        }
        let is_also_included = is_top && entry.get("include_only").is_some_and(lists_entry_rule);
        if is_also_included || names(entry, ENTRY_RULE_PATH) {
            warnings.push(format!(
                "warning: .agents/rules.json entries[{index}] explicitly names standards.md; --agent pi left the manifest unchanged. Check for duplicate standards in Antigravity."
            ));
        }
    }
    Ok(warnings)
}

/// The resolved root and the entries of a valid project manifest, if there is
/// one. Links and special files are refused without being opened.
fn inspect_workspace_entries(
    root: &Path,
    target: &Path,
) -> Result<Option<(PathBuf, Vec<Value>)>, InitError> {
    preflight_targets(root, &[target])?;
    preflight_file_targets(&[target])?;
    let Some(contents) = read_if_exists(target)? else {
        return Ok(None);
    };
    let mut fields = validate_manifest(target, &contents)?.fields;
    let entries = match fields.remove("entries") {
        Some(Value::Array(entries)) => entries,
        _ => Vec::new(),
    };
    Ok(Some((resolve_root(root)?, entries)))
}

/// A validated manifest. Each number in `fields` is an index into `numbers`,
/// which holds the owner's exact text for it.
#[derive(Default)]
struct OwnerManifest<'a> {
    fields: Map<String, Value>,
    numbers: Vec<&'a [u8]>,
}

/// Parse a manifest and check every field the merge reads or keeps by shape.
fn validate_manifest<'a>(target: &Path, contents: &'a str) -> Result<OwnerManifest<'a>, InitError> {
    let mut numbers = Vec::new();
    let value =
        index_json(contents, &mut numbers).map_err(|error| InitError::MalformedSettings {
            path: target.to_path_buf(),
            reason: error.to_string(),
        })?;
    let Value::Object(fields) = value else {
        return Err(InitError::SettingsNotObject {
            path: target.to_path_buf(),
        });
    };
    for list in ["entries", "inherits"] {
        if let Some(value) = fields.get(list) {
            validate_list(list, value).map_err(|field| wrong_type(target, field))?;
        }
    }
    if let Some(filter) = invalid_filter(&fields) {
        return Err(wrong_type(target, filter.to_string()));
    }
    Ok(OwnerManifest { fields, numbers })
}

/// The first filter of an object that is present but not a list of strings.
fn invalid_filter(object: &Map<String, Value>) -> Option<&'static str> {
    ["exclude", "include_only"].into_iter().find(|filter| {
        object.get(*filter).is_some_and(|value| {
            !value
                .as_array()
                .is_some_and(|names| names.iter().all(Value::is_string))
        })
    })
}

/// Put back the original tokens, each exactly once: the merge never reads, adds,
/// or removes a number.
fn restore_numbers(document: &[u8], numbers: &[&[u8]]) -> Result<Vec<u8>, serde_json::Error> {
    let lost = || serde_json::Error::custom("cannot keep every number exactly");
    let mut unused: Vec<Option<&[u8]>> = numbers.iter().copied().map(Some).collect();
    let restored = replace_numbers(document, |token, output| {
        let index: usize = serde_json::from_slice(token)?;
        let original = unused.get_mut(index).and_then(Option::take);
        output.extend_from_slice(original.ok_or_else(lost)?);
        Ok(())
    })?;
    if unused.iter().any(Option::is_some) {
        return Err(lost());
    }
    Ok(restored)
}

/// Check one list of path objects; the error names the invalid field.
fn validate_list(list: &str, value: &Value) -> Result<(), String> {
    let items = value.as_array().ok_or_else(|| list.to_string())?;
    for (index, item) in items.iter().enumerate() {
        let item = item.as_object().ok_or_else(|| format!("{list}[{index}]"))?;
        let path = item.get("path").and_then(Value::as_str);
        if path.is_none_or(|path| path.trim().is_empty()) {
            return Err(format!("{list}[{index}].path"));
        }
        if let Some(filter) = invalid_filter(item) {
            return Err(format!("{list}[{index}].{filter}"));
        }
    }
    Ok(())
}

fn wrong_type(target: &Path, field: String) -> InitError {
    InitError::SettingsFieldWrongType {
        path: target.to_path_buf(),
        field,
    }
}

/// Add only what is missing, leaving owner entries, order, and filters alone.
fn merge_entries(
    target: &Path,
    roots: &[&Path; 2],
    scope: BridgeScope,
    manifest: &mut Map<String, Value>,
) -> Result<(), InitError> {
    let [resolved, _] = *roots;
    let top = scope.directory_path(resolved, TOP_DIRECTORY)?;
    let patterns = scope.directory_path(resolved, PATTERNS_DIRECTORY)?;
    let entries = manifest
        .entry("entries")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| wrong_type(target, "entries".to_string()))?;

    let mut has_top = false;
    for entry in entries.iter_mut() {
        if names_path(entry, roots, scope, TOP_DIRECTORY) {
            has_top = true;
            if scope.excludes_entry_rule() {
                exclude_entry_rule(entry);
            }
        }
    }
    if !has_top {
        let mut entry = json!({"path": top});
        if scope.excludes_entry_rule() {
            exclude_entry_rule(&mut entry);
        }
        entries.push(entry);
    }
    if !entries
        .iter()
        .any(|entry| names_path(entry, roots, scope, PATTERNS_DIRECTORY))
    {
        entries.push(json!({"path": patterns}));
    }
    Ok(())
}

/// Resolve every alias in `root`, which init may have yet to create: its deepest
/// existing ancestor is resolved, and the absent names are appended. This reads
/// only, and the result stays the same once those names are created.
pub(super) fn resolve_root(root: &Path) -> Result<PathBuf, InitError> {
    let read_error = |path: &Path, source| InitError::Read {
        path: path.to_path_buf(),
        source,
    };
    let unresolved = |path: &Path, reason: &str| InitError::UnwritableTarget {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    };
    let absolute = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|source| read_error(root, source))?
            .join(root)
    };
    for ancestor in absolute.ancestors() {
        let mut resolved = match std::fs::canonicalize(ancestor) {
            Ok(resolved) => resolved,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // An entry that exists here is a link that leads nowhere.
                match std::fs::symlink_metadata(ancestor) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(source) => return Err(read_error(ancestor, source)),
                    Ok(_) => {
                        return Err(unresolved(
                            ancestor,
                            "the path is a link to a missing target",
                        ));
                    }
                }
            }
            Err(source) => return Err(read_error(ancestor, source)),
        };
        if !resolved.is_dir() {
            return Err(unresolved(ancestor, "the path is not a directory"));
        }
        let absent = absolute
            .strip_prefix(ancestor)
            .map_err(|_| unresolved(&absolute, "the path has no existing ancestor"))?;
        for component in absent.components() {
            match component {
                Component::Normal(name) => resolved.push(name),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(unresolved(
                        &absolute,
                        "the path uses `..` below a directory that does not exist",
                    ));
                }
            }
        }
        return Ok(resolved);
    }
    Err(unresolved(&absolute, "the path has no existing ancestor"))
}

fn absolute_directory(root: &Path, relative: &str) -> Result<String, InitError> {
    let path = root.join(relative);
    match path.to_str() {
        Some(text) => Ok(text.to_string()),
        None => Err(InitError::UnwritableTarget {
            path,
            reason: "a JSON manifest cannot hold a rule directory path that is not UTF-8"
                .to_string(),
        }),
    }
}

/// Compare spellings: a rule path is never resolved. Either spelling of an
/// aliased root matches. A relative path is taken from the project root; a
/// personal manifest has none, so only an absolute path names a directory there,
/// and it may spell HOME in a way that an earlier init was given.
fn names_path(entry: &Value, roots: &[&Path], scope: BridgeScope, relative: &str) -> bool {
    let Some(path) = entry.get("path").and_then(Value::as_str) else {
        return false;
    };
    if matches!(scope, BridgeScope::Global) && !Path::new(path).is_absolute() {
        return false;
    }
    let is_spelled_alike = roots.iter().any(|root| {
        let (named, wanted) = (root.join(path), root.join(relative));
        lexical_components(&named).eq(lexical_components(&wanted))
    });
    is_spelled_alike
        || matches!(scope, BridgeScope::Global)
            && roots
                .first()
                .is_some_and(|home| is_below_home_alias(Path::new(path), home, relative))
}

/// Whether `path` is `relative` below another spelling of the resolved `home`.
/// Only what precedes that exact suffix is resolved, and not if it has a `..`,
/// which can lead elsewhere once a link is followed.
fn is_below_home_alias(path: &Path, home: &Path, relative: &str) -> bool {
    let named: Vec<_> = lexical_components(path).collect();
    let suffix: Vec<_> = lexical_components(Path::new(relative)).collect();
    let Some(prefix) = named.strip_suffix(suffix.as_slice()) else {
        return false;
    };
    !prefix.contains(&Component::ParentDir)
        && std::fs::canonicalize(prefix.iter().collect::<PathBuf>())
            .is_ok_and(|resolved| resolved == home)
}

fn lexical_components(path: &Path) -> impl Iterator<Item = Component<'_>> {
    path.components()
        .filter(|component| *component != Component::CurDir)
}

fn lists_entry_rule(filter: &Value) -> bool {
    filter.as_array().is_some_and(|names| {
        names
            .iter()
            .filter_map(Value::as_str)
            .any(|name| ENTRY_RULE_SPELLINGS.contains(&name))
    })
}

/// Whether the filters of one top-directory entry keep the entry rule out.
fn omits_entry_rule(entry: &Value) -> bool {
    let is_omitted = entry
        .get("include_only")
        .is_some_and(|filter| !lists_entry_rule(filter));
    is_omitted || entry.get("exclude").is_some_and(lists_entry_rule)
}

/// Keep the entry rule out of one top-directory entry, unless its filters
/// already do.
fn exclude_entry_rule(entry: &mut Value) {
    if omits_entry_rule(entry) {
        return;
    }
    if let Some(names) = entry
        .as_object_mut()
        .map(|entry| entry.entry("exclude").or_insert_with(|| json!([])))
        .and_then(Value::as_array_mut)
    {
        names.push(json!(ENTRY_RULE));
    }
}

/// Serialize with the original numbers, within the cap the next run reads
/// under, compactly if needed.
fn render(target: &Path, manifest: &Value, numbers: &[&[u8]]) -> Result<Vec<u8>, InitError> {
    let serialize_error = |error: serde_json::Error| InitError::UnwritableTarget {
        path: target.to_path_buf(),
        reason: format!("serialize Antigravity manifest ({error})"),
    };
    let indexed = serde_json::to_vec_pretty(manifest).map_err(serialize_error)?;
    let mut bytes = restore_numbers(&indexed, numbers).map_err(serialize_error)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_READ_BYTES {
        bytes = serde_json::to_vec(manifest)
            .and_then(|bytes| restore_numbers(&bytes, numbers))
            .map_err(serialize_error)?;
        bytes.push(b'\n');
    }
    if bytes.len() as u64 > MAX_READ_BYTES {
        return Err(InitError::FileTooLarge {
            path: target.to_path_buf(),
            max_bytes: MAX_READ_BYTES,
        });
    }
    check_readable(target, &indexed, &bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Absent, so that no test depends on aliases in the temporary directory.
    const HOME: &str = "/lgtm-absent-home";

    fn plan(existing: Option<&str>) -> Result<Option<Vec<u8>>, InitError> {
        plan_manifest(Path::new(HOME), BridgeScope::Global, existing).map(|plan| plan.bytes)
    }

    fn merged(existing: &Value) -> Value {
        let bytes = plan(Some(&existing.to_string()))
            .expect("valid manifest")
            .expect("changed manifest");
        assert_eq!(bytes.last(), Some(&b'\n'));
        serde_json::from_slice(&bytes).expect("rendered JSON")
    }

    fn top() -> Value {
        json!({"path": format!("{HOME}/.claude/rules"), "exclude": ["standards.md"]})
    }

    fn patterns() -> Value {
        json!({"path": format!("{HOME}/.claude/rules/patterns")})
    }

    #[test]
    fn a_missing_manifest_gets_both_absolute_directories_and_is_then_unchanged() {
        let bytes = plan(None).expect("plan").expect("new manifest");
        let text = String::from_utf8(bytes).expect("UTF-8");
        let manifest: Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(manifest, json!({"entries": [top(), patterns()]}));
        assert_eq!(plan(Some(&text)).expect("second plan"), None);
        assert_eq!(plan(Some(&manifest.to_string())).expect("compact"), None);
    }

    #[test]
    fn invalid_manifests_name_the_bad_field() {
        for contents in ["", " \n", "{", "{\"entries\": [}"] {
            let error = plan(Some(contents)).expect_err(contents);
            assert!(
                matches!(error, InitError::MalformedSettings { .. }),
                "{contents:?}: {error}"
            );
        }
        let error = plan(Some("[]")).expect_err("array root");
        assert!(matches!(error, InitError::SettingsNotObject { .. }));
        let cases = [
            (json!({"entries": null}), "entries"),
            (json!({"inherits": {}}), "inherits"),
            (json!({"entries": ["a"]}), "entries[0]"),
            (
                json!({"entries": [{"path": "a"}, {"path": "b"}, {}]}),
                "entries[2].path",
            ),
            (json!({"entries": [{"path": " "}]}), "entries[0].path"),
            (json!({"inherits": [{"path": 1}]}), "inherits[0].path"),
            (
                json!({"entries": [{"path": "a", "exclude": "b"}]}),
                "entries[0].exclude",
            ),
            (
                json!({"entries": [{"path": "a", "include_only": [1]}]}),
                "entries[0].include_only",
            ),
        ];
        for (manifest, expected) in cases {
            match plan(Some(&manifest.to_string())) {
                Err(InitError::SettingsFieldWrongType { field, .. }) => {
                    assert_eq!(field, expected, "{manifest}");
                }
                other => panic!("{manifest}: {other:?}"),
            }
        }
    }

    #[test]
    fn owner_content_survives_and_only_missing_entries_are_appended() {
        let owner = json!({
            "custom": {"keep": [3, 1, 2]},
            "inherits": [{"path": format!("{HOME}/.claude/rules"), "note": "kept"}],
            "entries": [
                {"path": "/z", "exclude": ["b", "a"], "extra": true},
                {"path": "/z"},
                {"path": format!("{HOME}/x/../.claude/rules")},
            ],
        });
        let mut expected = owner.clone();
        let entries = expected["entries"].as_array_mut().expect("entries");
        entries.extend([top(), patterns()]);
        assert_eq!(merged(&owner), expected);
    }

    #[test]
    fn lexical_spellings_count_as_present() {
        for spelling in [
            format!("{HOME}/.claude/rules/"),
            format!("{HOME}//.claude/./rules"),
            format!("/.{HOME}/./.claude/rules"),
        ] {
            let mut entry = top();
            entry["path"] = json!(spelling);
            let manifest = json!({"entries": [patterns(), entry]});
            let plan = plan(Some(&manifest.to_string())).expect("plan");
            assert_eq!(plan, None, "{spelling}");
        }
        // A personal manifest has no project to resolve a relative path from.
        for spelling in ["./.claude/rules", ".claude/rules"] {
            let relative = json!({"path": spelling});
            assert_eq!(
                merged(&json!({"entries": [patterns(), relative]})),
                json!({"entries": [patterns(), relative, top()]})
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_aliased_home_is_resolved_and_either_spelling_matches() {
        let scratch = std::env::temp_dir().join(format!("lgtm-antigravity-{}", std::process::id()));
        std::fs::create_dir_all(scratch.join("real")).expect("home");
        let alias = scratch.join("alias");
        std::os::unix::fs::symlink(scratch.join("real"), &alias).expect("alias");
        let resolved = std::fs::canonicalize(&alias).expect("resolved home");

        let fresh = plan_manifest(&alias, BridgeScope::Global, None);
        let spelled = json!({"entries": [
            {"path": alias.join(TOP_DIRECTORY), "exclude": ["standards"]},
            {"path": alias.join(PATTERNS_DIRECTORY), "include_only": ["rust.md"]},
        ]});
        let aliased = plan_manifest(&alias, BridgeScope::Global, Some(&spelled.to_string()));
        std::fs::remove_dir_all(&scratch).expect("cleanup");

        let manifest: Value =
            serde_json::from_slice(&fresh.expect("plan").bytes.expect("changed")).expect("JSON");
        let path = manifest["entries"][0]["path"].as_str();
        assert_eq!(path, resolved.join(TOP_DIRECTORY).to_str());
        assert_eq!(aliased.expect("plan").bytes, None);
    }

    #[test]
    fn each_top_directory_entry_excludes_standards_only_when_its_filters_do_not() {
        let cases = [
            (json!({}), Some(json!(["standards.md"]))),
            (
                json!({"exclude": ["z.md", "a.md"]}),
                Some(json!(["z.md", "a.md", "standards.md"])),
            ),
            (
                json!({"exclude": ["standards"]}),
                Some(json!(["standards"])),
            ),
            (json!({"include_only": ["rust.md"]}), None),
            (
                json!({"include_only": ["rust.md"], "exclude": ["a.md"]}),
                Some(json!(["a.md"])),
            ),
            (
                json!({"include_only": ["standards"]}),
                Some(json!(["standards.md"])),
            ),
        ];
        let entries: Vec<Value> = cases
            .iter()
            .map(|(filters, _)| {
                let mut entry = filters.clone();
                entry["path"] = top()["path"].clone();
                entry
            })
            .collect();
        let manifest = merged(&json!({"entries": entries}));
        let merged = manifest["entries"].as_array().expect("entries");
        assert_eq!(merged.len(), cases.len() + 1, "only patterns is appended");
        for ((filters, expected), entry) in cases.iter().zip(merged) {
            assert_eq!(entry.get("exclude"), expected.as_ref(), "{filters}");
            assert_eq!(entry.get("include_only"), filters.get("include_only"));
        }
    }

    fn plan_workspace(scope: BridgeScope, existing: Option<&Value>) -> Option<Value> {
        let existing = existing.map(Value::to_string);
        plan_manifest(Path::new(HOME), scope, existing.as_deref())
            .expect("valid manifest")
            .bytes
            .map(|bytes| serde_json::from_slice(&bytes).expect("JSON"))
    }

    #[test]
    fn workspace_entries_are_relative_and_exclude_standards_only_beside_an_entry_document() {
        let patterns = json!({"path": ".claude/rules/patterns"});
        let with_entry = json!({"entries": [
            {"path": ".claude/rules", "exclude": ["standards.md"]}, patterns,
        ]});
        let alone = json!({"entries": [{"path": ".claude/rules"}, patterns]});
        for (scope, expected) in [
            (BridgeScope::WorkspaceWithEntry, &with_entry),
            (BridgeScope::WorkspaceOnly, &alone),
        ] {
            assert_eq!(plan_workspace(scope, None).as_ref(), Some(expected));
            assert_eq!(plan_workspace(scope, Some(expected)), None, "{scope:?}");
        }
        let upgraded = plan_workspace(BridgeScope::WorkspaceWithEntry, Some(&alone));
        assert_eq!(upgraded.as_ref(), Some(&with_entry));
        let kept = plan_workspace(BridgeScope::WorkspaceOnly, Some(&with_entry));
        assert_eq!(kept, None, "an existing exclusion is never removed");
    }

    #[test]
    fn workspace_aliases_and_absolute_spellings_are_not_duplicated() {
        for spelling in [
            "./.claude/rules".to_string(),
            ".claude/rules/".to_string(),
            ".claude//rules".to_string(),
            format!("{HOME}/.claude/rules"),
        ] {
            let manifest = json!({"entries": [
                {"path": spelling}, {"path": format!("{spelling}/patterns")},
            ]});
            let plan = plan_workspace(BridgeScope::WorkspaceOnly, Some(&manifest));
            assert_eq!(plan, None, "{spelling}");
        }
    }

    #[test]
    fn output_falls_back_to_compact_and_never_exceeds_the_read_cap() {
        let manifest =
            |padding: usize| json!({"entries": [top(), patterns()], "pad": "x".repeat(padding)});
        let cap = MAX_READ_BYTES as usize;
        let compact_overhead = manifest(0).to_string().len() + 1;
        // The input lacks the patterns entry, so the merge has to render.
        let input = |padding: usize| {
            let mut input = manifest(padding);
            input["entries"].as_array_mut().expect("entries").pop();
            input.to_string()
        };

        let largest = cap - compact_overhead;
        let bytes = plan(Some(&input(largest))).expect("fits").expect("changed");
        assert_eq!(bytes.len(), cap);
        let error = plan(Some(&input(largest + 1))).expect_err("over the cap");
        assert!(matches!(error, InitError::FileTooLarge { .. }), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_home_that_is_not_utf8_is_refused() {
        use std::os::unix::ffi::OsStrExt;
        let home = Path::new(std::ffi::OsStr::from_bytes(b"/lgtm-absent-\xff"));
        let error = plan_manifest(home, BridgeScope::Global, None).expect_err("not UTF-8");
        assert!(matches!(error, InitError::UnwritableTarget { .. }));
    }
}
