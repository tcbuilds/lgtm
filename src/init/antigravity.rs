//! Merge LGTM's rule directories into an Antigravity rules manifest.
//!
//! Owner content is kept as parsed JSON. Callers check the destination, read it
//! under the size cap, decide whether a missing file may be created, and write.

use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};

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

    /// Whether another always-on document already supplies the entry rule.
    fn excludes_entry_rule(self) -> bool {
        match self {
            Self::Global | Self::WorkspaceWithEntry => true,
            Self::WorkspaceOnly => false,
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
    let target = scope.target(root);
    let original = match existing {
        None => Map::new(),
        Some(contents) => validate_manifest(&target, contents)?,
    };
    let mut merged = original.clone();
    let resolved = resolve_root(root)?;
    merge_entries(root, &resolved, scope, &mut merged)?;
    let warnings = if scope.excludes_entry_rule() {
        entry_rule_conflicts(&target, &[&resolved, root], &merged)
    } else {
        Vec::new()
    };
    let bytes = if merged == original {
        None
    } else {
        Some(render(&target, &Value::Object(merged))?)
    };
    Ok(PlannedManifest { bytes, warnings })
}

/// Describe each owner entry that asks for the entry rule LGTM excludes. Which
/// filter Antigravity prefers is unproven, so the text claims no outcome.
fn entry_rule_conflicts(
    target: &Path,
    roots: &[&Path],
    manifest: &Map<String, Value>,
) -> Vec<String> {
    let entries = manifest.get("entries").and_then(Value::as_array);
    let mut conflicts = Vec::new();
    for (index, entry) in entries.into_iter().flatten().enumerate() {
        let reason = if names_path(entry, roots, ENTRY_RULE_PATH) {
            "routes directly to"
        } else if names_path(entry, roots, TOP_DIRECTORY)
            && entry.get("include_only").is_some_and(lists_entry_rule)
        {
            "has an include_only filter that names"
        } else {
            continue;
        };
        conflicts.push(format!(
            "warning: {} entries[{index}] {reason} {ENTRY_RULE}, which LGTM excludes because another always-on document supplies it; LGTM kept the entry, so Antigravity may load standards.md twice; remove that route unless you need it",
            target.display()
        ));
    }
    conflicts
}

/// Parse a manifest and check every field the merge reads or keeps by shape.
fn validate_manifest(target: &Path, contents: &str) -> Result<Map<String, Value>, InitError> {
    let value = serde_json::from_str(contents).map_err(|error| InitError::MalformedSettings {
        path: target.to_path_buf(),
        reason: error.to_string(),
    })?;
    let Value::Object(manifest) = value else {
        return Err(InitError::SettingsNotObject {
            path: target.to_path_buf(),
        });
    };
    for list in ["entries", "inherits"] {
        if let Some(value) = manifest.get(list) {
            validate_list(list, value).map_err(|field| wrong_type(target, field))?;
        }
    }
    Ok(manifest)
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
        for filter in ["exclude", "include_only"] {
            let is_valid = item.get(filter).is_none_or(|value| {
                value
                    .as_array()
                    .is_some_and(|names| names.iter().all(Value::is_string))
            });
            if !is_valid {
                return Err(format!("{list}[{index}].{filter}"));
            }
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
    root: &Path,
    resolved: &Path,
    scope: BridgeScope,
    manifest: &mut Map<String, Value>,
) -> Result<(), InitError> {
    let roots = [resolved, root];
    let top = scope.directory_path(resolved, TOP_DIRECTORY)?;
    let patterns = scope.directory_path(resolved, PATTERNS_DIRECTORY)?;
    let entries = manifest
        .entry("entries")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| wrong_type(&scope.target(root), "entries".to_string()))?;

    let mut has_top = false;
    for entry in entries.iter_mut() {
        if names_path(entry, &roots, TOP_DIRECTORY) {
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
        .any(|entry| names_path(entry, &roots, PATTERNS_DIRECTORY))
    {
        entries.push(json!({"path": patterns}));
    }
    Ok(())
}

/// Resolve an existing root alias as the installation registry does. A root
/// that init has yet to create has no alias to resolve.
fn resolve_root(root: &Path) -> Result<PathBuf, InitError> {
    match std::fs::canonicalize(root) {
        Ok(resolved) => Ok(resolved),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(root.to_path_buf()),
        Err(source) => Err(InitError::Read {
            path: root.to_path_buf(),
            source,
        }),
    }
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

/// Compare spellings only: links and `..` are never resolved. A relative path
/// is taken from the root, and either spelling of an aliased root matches.
fn names_path(entry: &Value, roots: &[&Path], relative: &str) -> bool {
    let Some(path) = entry.get("path").and_then(Value::as_str) else {
        return false;
    };
    roots.iter().any(|root| {
        let (named, wanted) = (root.join(path), root.join(relative));
        lexical_components(&named).eq(lexical_components(&wanted))
    })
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

/// Keep the entry rule out of one top-directory entry, unless its filters
/// already do.
fn exclude_entry_rule(entry: &mut Value) {
    let is_omitted = entry
        .get("include_only")
        .is_some_and(|filter| !lists_entry_rule(filter));
    if is_omitted || entry.get("exclude").is_some_and(lists_entry_rule) {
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

/// Serialize within the cap the next run reads under, compactly if needed.
fn render(target: &Path, manifest: &Value) -> Result<Vec<u8>, InitError> {
    let serialize_error = |error: serde_json::Error| InitError::UnwritableTarget {
        path: target.to_path_buf(),
        reason: format!("serialize Antigravity manifest ({error})"),
    };
    let mut bytes = serde_json::to_vec_pretty(manifest).map_err(serialize_error)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_READ_BYTES {
        bytes = serde_json::to_vec(manifest).map_err(serialize_error)?;
        bytes.push(b'\n');
    }
    if bytes.len() as u64 > MAX_READ_BYTES {
        return Err(InitError::FileTooLarge {
            path: target.to_path_buf(),
            max_bytes: MAX_READ_BYTES,
        });
    }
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
            "./.claude/rules".to_string(),
        ] {
            let mut entry = top();
            entry["path"] = json!(spelling);
            let manifest = json!({"entries": [patterns(), entry]});
            let plan = plan(Some(&manifest.to_string())).expect("plan");
            assert_eq!(plan, None, "{spelling}");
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
