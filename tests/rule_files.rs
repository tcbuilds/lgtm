use lgtm::init::ENTRY_DOCUMENT_MARKER;
use lgtm::policy::frontmatter::{RULE_DOCUMENT_SOURCES, body, load_registry, load_rule_files};
use lgtm::select::file_pattern_matches;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "rule_scope.rs"]
mod rule_scope;

use rule_scope::patterns_cover;

const RULE_MARKER_PREFIX: &str = "<!-- lgtm-rule: ";

const ENTRY_SOURCE: &str = "templates/claude-rules/CLAUDE.md";
const STATE_SOURCE: &str = "templates/claude-rules/rules/state-and-concurrency.md";

/// Terminal group that only the state document's `globs` widen to `.*`.
const STATE_EXTENSIONS: &str =
    ".{rs,py,pyi,ts,tsx,js,jsx,mjs,cjs,go,java,kt,kts,cs,c,cc,cpp,cxx,h,hpp}";

/// Antigravity's per-file size cap, exclusive.
const MAX_RULE_FILE_BYTES: usize = 24_000;

const ORIGINAL_SECTIONS: &[&str] = &[
    "Core Principles",
    "Non-Negotiable Rules",
    "Code Organization",
    "Naming Standards",
    "Design For Debugging",
    "Error Handling",
    "Testing Standards",
    "Observability Standards",
    "Performance Standards",
    "Security Standards",
    "Dependency Standards",
    "Documentation Standards",
    "Review And Change Standards",
    "Refactoring Standards",
    "Debugging Protocol",
    "Anti-Slop Checklist",
    "Language-Specific Standards",
    "AI-Assisted Coding Standards",
    "Master Techniques For Maintainable Systems",
    "Quality Gates",
];

#[test]
fn every_original_section_is_in_exactly_one_rule_location() {
    let mut locations: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, contents) in RULE_DOCUMENT_SOURCES {
        for heading in ORIGINAL_SECTIONS {
            if contents.lines().any(|line| {
                line.strip_prefix('#')
                    .is_some_and(|rest| rest.trim_start_matches('#').trim() == *heading)
            }) {
                locations.entry(heading).or_default().push(path);
            }
        }
    }

    for heading in ORIGINAL_SECTIONS {
        assert_eq!(
            locations.get(heading).map(Vec::len),
            Some(1),
            "{heading} must be mapped to one rule location, found {:?}",
            locations.get(heading)
        );
    }
}

#[test]
fn entry_document_stays_within_the_always_loaded_budget() {
    let entry = RULE_DOCUMENT_SOURCES
        .iter()
        .find(|(path, _)| *path == "templates/claude-rules/CLAUDE.md")
        .map(|(_, contents)| *contents)
        .expect("entry document is embedded");
    assert!(body(entry).expect("entry body").lines().count() < 200);
}

#[test]
fn source_rules_match_python_but_not_docs() {
    let new_files = [
        "templates/claude-rules/rules/anti-slop.md",
        "templates/claude-rules/rules/code-organization.md",
        "templates/claude-rules/rules/error-handling.md",
        "templates/claude-rules/rules/naming.md",
        "templates/claude-rules/rules/observability.md",
        "templates/claude-rules/rules/performance.md",
    ];

    for path in new_files {
        let contents = source(path);
        let paths = frontmatter_paths(contents);
        assert!(!paths.is_empty(), "{path} needs paths frontmatter");
        assert!(
            paths
                .iter()
                .any(|pattern| file_pattern_matches(pattern, "src/main.py")),
            "{path} must load for Python edits"
        );
        assert!(
            !paths
                .iter()
                .any(|pattern| file_pattern_matches(pattern, "README.md")),
            "{path} must not load for docs-only edits"
        );
    }
}

#[test]
fn every_rule_record_stays_with_its_documented_prose() {
    let registry = load_registry().expect("embedded registry");
    let registry_ids: std::collections::BTreeSet<_> =
        registry.iter().map(|rule| rule.id.as_str()).collect();

    let mut record_locations = BTreeMap::new();
    for (path, contents) in RULE_DOCUMENT_SOURCES {
        for rule in load_rule_files(&[(*path, *contents)]).expect("rule file parses") {
            let previous = record_locations.insert(rule.id.clone(), *path);
            assert!(
                previous.is_none(),
                "rule `{}` has records in both `{}` and `{}`",
                rule.id,
                previous.unwrap_or("<unknown>"),
                path
            );
        }
    }

    assert_eq!(record_locations.len(), registry_ids.len());
    assert_eq!(
        record_locations
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        registry_ids
    );

    let mut body_locations: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, contents) in RULE_DOCUMENT_SOURCES {
        let prose = body(contents).expect("rule body");
        for rule in &registry {
            let marker = format!("{RULE_MARKER_PREFIX}{} -->\n#### {}", rule.id, rule.title);
            if prose.contains(&marker) {
                body_locations
                    .entry(rule.id.as_str())
                    .or_default()
                    .push(path);
            }
        }
    }

    for rule in &registry {
        let locations = body_locations
            .get(rule.id.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        assert_eq!(
            locations.len(),
            1,
            "rule `{}` must have exactly one documented body, found {locations:?}",
            rule.id
        );
        assert_eq!(
            Some(locations[0]),
            record_locations.get(&rule.id).copied(),
            "rule `{}` record and documented body must share a file",
            rule.id
        );
    }
}

#[test]
fn every_rule_scope_is_loadable_from_its_document() {
    let mut failures = Vec::new();
    for (path, contents) in RULE_DOCUMENT_SOURCES {
        let paths = frontmatter_paths(contents);
        if paths.is_empty() {
            continue;
        }
        for rule in load_rule_files(&[(*path, *contents)]).expect("rule file parses") {
            for applies_to in &rule.applies_to.file_patterns {
                if !patterns_cover(&paths, applies_to) {
                    failures.push(format!("{path}:{}={applies_to}", rule.id));
                }
            }
        }
    }
    assert!(failures.is_empty(), "scope coverage gaps: {failures:?}");
}

#[test]
fn frontmatter_schema_rejects_empty_path_entries() {
    let contents = "---\ndescription: Empty path fixture.\npaths:\n  - \"\"\n---\n# body";
    let error = load_rule_files(&[("empty-path.md", contents)]).expect_err("empty path");
    assert!(error.to_string().contains("empty-path.md"));
    assert!(error.to_string().contains("paths"));
}

#[test]
fn frontmatter_schema_rejects_duplicate_paths_and_headings() {
    let duplicate_paths = "---\ndescription: Duplicate paths fixture.\npaths:\n  - \"**/*.rs\"\n  - \"**/*.rs\"\n---\n# body";
    let path_error =
        load_rule_files(&[("duplicate-paths.md", duplicate_paths)]).expect_err("duplicate paths");
    assert!(path_error.to_string().contains("duplicate-paths.md"));
    assert!(path_error.to_string().contains("paths"));

    let duplicate_headings = "---\ndescription: Duplicate headings fixture.\nheadings: [\"Rust\", \"Rust\"]\n---\n# body";
    let heading_error = load_rule_files(&[("duplicate-headings.md", duplicate_headings)])
        .expect_err("duplicate headings");
    assert!(heading_error.to_string().contains("duplicate-headings.md"));
    assert!(heading_error.to_string().contains("headings"));
}

#[test]
fn rule_files_have_reviewable_line_lengths() {
    for (path, contents) in RULE_DOCUMENT_SOURCES {
        for (line_number, line) in contents.lines().enumerate() {
            assert!(
                line.chars().count() <= 400,
                "{path}:{} exceeds the 400-character line limit",
                line_number + 1
            );
        }
    }
}

#[test]
fn polyglot_fields_load_from_yaml_and_json() {
    let yaml = [
        "headings: [\"No trigger\"]",
        "trigger: always_on",
        "trigger: model_decision",
        "trigger: manual",
        "trigger: glob\nglobs: \"**/*.rs, **/*.py\"",
        "trigger: glob\nglobs: '**/*.rs'",
        "trigger: glob\nglobs: >-\n  **/*.rs, **/*.py,\n  **/*.go",
        "globs: \"**/*.rs\"",
    ];
    for fields in yaml {
        assert_eq!(load_yaml(fields), Ok(()), "{fields:?}");
        let crlf = fields.replace('\n', "\r\n");
        assert_eq!(load_yaml(&crlf), Ok(()), "{crlf:?}");
    }
    for fields in [
        json!({}),
        json!({"trigger": "always_on"}),
        json!({"trigger": "model_decision"}),
        json!({"trigger": "manual"}),
        json!({"trigger": "glob", "globs": "**/*.rs, **/*.py"}),
    ] {
        assert_eq!(load_json(&fields), Ok(()), "{fields}");
    }
}

#[test]
fn malformed_yaml_polyglot_fields_are_rejected() {
    for (fields, reason) in [
        ("trigger: glob", "\"globs\" is a required property"),
        ("trigger: sometimes", "/trigger"),
        ("glob: \"**/*.rs\"", "unknown frontmatter key `glob`"),
        ("globs: >-\n **/*.rs", "exactly two spaces"),
        ("globs: >-\n   **/*.rs", "exactly two spaces"),
        ("globs: >-\n\t**/*.rs", "exactly two spaces"),
        ("globs: >-\n  **/*.rs,\n\n  **/*.py", "exactly two spaces"),
        ("globs: >-\n  **/*.rs\n  **/*.py", "after a comma"),
        ("globs: >-\n  **/*.{rs,py}", "/globs"),
        ("globs:\n  - \"**/*.rs\"", "globs must be"),
        ("globs: [\"**/*.rs\"]", "globs must be a string"),
        ("globs: null", "globs must be a string"),
        ("globs:", "globs must be a string"),
        ("globs: true", "globs must be a string"),
        ("globs: 42", "globs must be a string"),
        ("trigger: [glob]", "trigger must be a string"),
        ("trigger: null", "trigger must be a string"),
        ("trigger: false", "trigger must be a string"),
        ("trigger: 1", "trigger must be a string"),
    ] {
        assert_rejected(load_yaml(fields), reason, fields);
    }
}

#[test]
fn folded_globs_do_not_absorb_or_become_other_fields() {
    let fields = "paths:\n  - \"**/*.{rs,py}\"\ntrigger: glob\nglobs: >-\n  **/*.rs, **/*.py,\n  **/#x/*,\n  rules:/**, headings:/**\nheadings: [\"Heading\"]";
    assert_loads(fields);
    assert_loads(&fields.replace('\n', "\r\n"));
    // Each of these would be rejected if the folded line were read as a field.
    for line in ["paths:", "headings:", "rules:", "trigger: bogus"] {
        assert_loads(&format!("globs: >-\n  a,\n  {line}"));
    }
}

#[test]
fn rules_parse_after_folded_globs_that_mention_them() {
    let rule = load_registry().expect("embedded registry")[0].clone();
    let rules = serde_json::to_string(&[&rule]).expect("rules JSON");
    for key in ["rules", "\"rules\"", "'rules'"] {
        let contents = format!(
            "---\ndescription: x\ntrigger: glob\nglobs: >-\n  rules:/**\n{key}:\n  {rules}\n---\n"
        );
        let loaded = load_rule_files(&[("polyglot.md", &contents)]).expect(key);
        assert_eq!(loaded, vec![rule.clone()], "{key}");
    }
}

#[test]
fn malformed_folds_and_block_indicators_are_rejected() {
    for fold in [
        " a",
        "   a",
        "\ta",
        "  \ta",
        "  a,\n\n  b",
        "  a,\n   b",
        "a",
        "  ",
    ] {
        let fields = format!("globs: >-\n{fold}");
        assert_rejected(load_yaml(&fields), "exactly two spaces", &fields);
    }
    for (fields, reason) in [
        ("globs: >-\n  a\n  b", "after a comma"),
        ("globs: >-\n  a,", "/globs"),
        ("globs: >-", "at least one line"),
        ("globs: >-\nheadings: []", "at least one line"),
        ("trigger: >-\n  glob", "continuation"),
    ] {
        assert_rejected(load_yaml(fields), reason, fields);
    }
    for indicator in ["|", ">", "|-", ">+", "|+", ">2-"] {
        let block = format!("globs: {indicator}\n  a");
        assert_rejected(load_yaml(&block), "continuation", &block);
        let bare = format!("globs: {indicator}");
        assert_rejected(load_yaml(&bare), "must be a string", &bare);
    }
}

#[test]
fn yaml_values_need_a_space_after_the_colon() {
    for fields in [
        "globs:>-\n  **/*.rs",
        "globs:a",
        "globs:\"a\"",
        "\"globs\":a",
        "globs:\u{a0}a",
        "trigger:glob\nglobs: a",
        "trigger:manual",
        "headings:[\"a\"]",
        "paths:[\"a\"]",
    ] {
        assert_rejected(load_yaml(fields), "space between", fields);
    }
    assert_loads("globs:\ta");
    assert_loads("globs : a");
}

#[test]
fn yaml_keys_are_bare_or_in_matching_quotes() {
    for key in [
        "\"globs",
        "globs\"",
        "'globs",
        "globs'",
        "\"globs'",
        "'globs\"",
        "\"globs' ",
        "\"\"globs\"\"",
        "'\"globs\"'",
        "\"",
        "\"\"",
        "''",
        "",
        "glo bs",
        "globs #",
    ] {
        let fields = format!("{key}: a");
        assert_rejected(load_yaml(&fields), "invalid frontmatter key", &fields);
    }
    for quote in ["\"", "'"] {
        assert_loads(&format!(
            "{quote}trigger{quote}: glob\n{quote}globs{quote}: >-\n  a,\n  b"
        ));
    }
}

#[test]
fn quoted_yaml_keys_keep_their_values() {
    for (fields, reason) in [
        ("\"trigger\": sometimes", "/trigger"),
        ("'globs': \"*.{rs\"", "/globs"),
        ("\"paths\":\n  - \"\"", "/paths"),
        ("\"headings\": [\"a\", \"a\"]", "/headings"),
        ("'rules': []", "/rules"),
    ] {
        assert_rejected(load_yaml(fields), reason, fields);
    }
    assert_eq!(load_fixture("---\n\"description\": x\n---\n# body"), Ok(()));
}

#[test]
fn duplicate_yaml_keys_are_rejected_after_normalization() {
    for fields in [
        "trigger: manual\ntrigger: manual",
        "trigger: manual\n\"trigger\": manual",
        "'trigger': manual\ntrigger: manual",
        "\"trigger\": manual\n'trigger': manual",
        "trigger: bogus\ntrigger: manual",
        "globs: \"a\"\nglobs: >-\n  b",
        "\"description\": again",
    ] {
        assert_rejected(load_yaml(fields), "duplicate frontmatter key", fields);
    }
    let quoted_text = "---\ndescription: \"Not trigger: bogus or globs: {\"\n---\n# body";
    assert_eq!(load_fixture(quoted_text), Ok(()));
}

#[test]
fn duplicate_json_keys_are_rejected_at_every_depth() {
    for fields in [
        r#""trigger":"bogus","trigger":"glob","globs":"**/*.rs""#,
        r#""trigger":"glob","globs":"*.{rs","globs":"**/*.rs""#,
        r#""trigger":"manual","trigger":"manual""#,
        r#""trigger":"manual","tr\u0069gger":"manual""#,
        r#""description":"again""#,
        r#""rules":[{"id":"a","id":"b"}]"#,
        r#""rules":[{"applies_to":{"languages":[],"languages":[]}}]"#,
    ] {
        let contents = format!("---\n{{\"description\":\"x\",{fields}}}\n---\n# body");
        assert_rejected(
            load_fixture(&contents),
            "duplicate frontmatter key",
            &contents,
        );
    }
}

#[test]
fn single_line_yaml_strings_are_accepted() {
    for value in [
        r#""**/*.rs, **/*.py""#,
        "'**/it''s/*'",
        "src/*.rs, tests/*.rs",
        "\"123\"",
        "\"**/a # b: c\"",
        "foo",
        "1.2.3",
        "v1.2.3",
        "1.2.3-rc1",
        "1-2",
        "1e",
        "1e5e6",
        "0xZZ",
        "0b12",
        "1:99",
        "2026-12",
        "2026-12-31-notes",
        "2026-12-31 notes",
    ] {
        assert_loads(&format!("globs: {value}"));
    }
}

/// The loader hides decoded strings, so schema verdicts observe the decoding.
#[test]
fn double_quoted_yaml_escapes_are_decoded() {
    assert_loads(r#"globs: "\x2a\x2A/\x2a.rs""#);
    assert_loads(r#"globs: "\"\\\/\b\f\t\u002a""#);
    assert_loads(r#"trigger: "m\x61n\u0075al""#);
    // An escaped backslash before `x` is not a hexadecimal escape.
    assert_loads(r#"globs: "\\x7b""#);
    for fields in [
        r#"globs: "\x7b""#,
        r#"globs: "a\x0ab""#,
        r#"globs: "a\nb""#,
        r#"globs: "a\rb""#,
    ] {
        assert_rejected(load_yaml(fields), "/globs", fields);
    }
    for value in [
        r#""\x""#,
        r#""\x2""#,
        r#""\x2g""#,
        r#""\X2a""#,
        r#""\q""#,
        r#""\u12""#,
        r#""a\""#,
    ] {
        let fields = format!("globs: {value}");
        assert_rejected(load_yaml(&fields), "double-quoted string", &fields);
    }
}

#[test]
fn non_string_and_ambiguous_yaml_scalars_are_rejected() {
    for key in ["trigger", "globs"] {
        for value in [
            "",
            " ~",
            " null",
            " true",
            " False",
            " off",
            " 12",
            " +12",
            " 1_000",
            " 1.5",
            " 1.",
            " .5",
            " -1.5e3",
            " 1E-3",
            " 0x1F",
            " 0o17",
            " 0b101",
            " 1:30",
            " 1:30:59.5",
            " .inf",
            " -.INF",
            " .nan",
            " 2026-12-31",
            " 2026-12-31T10:48:17Z",
            " 2026-12-31 10:48:17.5 +01:00",
            " [\"a\"]",
            " {a: b}",
            " - a",
            " *alias",
            " &anchor a",
            " !!str a",
            " a: b",
            " a # comment",
        ] {
            let fields = format!("{key}:{value}");
            assert_rejected(load_yaml(&fields), "must be a string", &fields);
        }
        for value in ["\"a", "\"a\" b", "'a", "'a'b'", "'"] {
            let fields = format!("{key}: {value}");
            assert_rejected(load_yaml(&fields), "quoted string", &fields);
        }
        for value in ["\n  - \"a\"", " a,\n  b"] {
            let fields = format!("{key}:{value}");
            assert_rejected(load_yaml(&fields), "continuation", &fields);
        }
    }
}

#[test]
fn orphaned_yaml_lines_are_rejected_wherever_they_appear() {
    let owners = [
        "",
        "description: \"x\"\n",
        "headings: [\"a\"]\n",
        "paths: [\"a\"]\n",
        "trigger: manual\n",
        "globs: a\n",
        "paths:\n  - \"a\"\n",
        "globs: >-\n  a\n# end of fold\n",
    ];
    for owner in owners {
        let rest = if owner.starts_with("description") {
            "headings: []"
        } else {
            "description: x"
        };
        for trivia in ["", "# c\n", "\n", " \t\n", "  # c\n", "\t# c\n\n"] {
            let control = format!("---\n{owner}{trivia}{rest}\n---\n# body");
            assert_eq!(load_fixture(&control), Ok(()), "{control:?}");
            for orphan in ["  trigger: glob", "\ttrigger: glob", "trigger glob"] {
                for contents in [
                    format!("---\n{owner}{trivia}{orphan}\n{rest}\n---\n# body"),
                    format!("---\n{rest}\n{owner}{trivia}{orphan}\n---\n# body"),
                ] {
                    assert_syntax_error(&contents);
                }
            }
        }
    }
    for contents in ["---\n---\n# body", "---\n# only a comment\n\n---\n# body"] {
        assert_rejected(load_fixture(contents), "expected description", contents);
    }
}

#[test]
fn path_blocks_own_every_item_across_trivia() {
    for trivia in ["", "\n", "  # c\n", "# c\n", "\t\n # c\n"] {
        let fields = format!("paths:\n{trivia}  - \"a\"\n{trivia}  - 'a'\n{trivia}headings: []");
        // The duplicate shows that the second item reached the schema.
        assert_yaml_rejected(&fields, "/paths");
        assert_loads(&fields.replace("'a'", "b"));
    }
    assert_loads("paths:\n -   a  \n - b\t");
    assert_loads("paths:\n    - \"\\x2a.rs\"\n    - 'it''s'\n    - C#");
    for (block, reason) in [
        ("  - a\n - b", "equally indented"),
        ("  - a\n   - b", "equally indented"),
        ("  - a\n\t- b", "equally indented"),
        ("\t- a", "equally indented"),
        ("  -", "equally indented"),
        ("  -a", "equally indented"),
        ("  - \ta", "equally indented"),
        ("  a", "equally indented"),
        ("- a", "at least one path"),
        ("", "at least one path"),
        ("  # c", "at least one path"),
        ("headings: []", "at least one path"),
        ("  - *.rs", "must be a string"),
        ("  - 1.5", "must be a string"),
        ("  - null", "must be a string"),
        ("  - ", "must be a string"),
        ("  - \"a\" # c", "double-quoted string"),
        ("  - 'a", "single-quoted string"),
    ] {
        assert_yaml_rejected(&format!("paths:\n{block}"), reason);
    }
}

#[test]
fn folds_keep_literal_text_and_end_at_column_zero() {
    let rule = load_registry().expect("embedded registry")[0].clone();
    let rules = serde_json::to_string_pretty(&[&rule]).expect("rules JSON");
    let contents = format!(
        "---\ndescription: x\ntrigger: glob\nglobs: >-\n  #literal,\n  rules:/**\nrules: {rules}\n\n---\n"
    );
    for contents in line_endings(&contents) {
        let loaded = load_rule_files(&[("polyglot.md", &contents)]).expect("rule after fold");
        assert_eq!(loaded, vec![rule.clone()]);
        for tail in ["trigger: manual", "# c", "[]"] {
            let trailing = contents.replace("\n---", &format!("\n{tail}\n---"));
            let error = load_rule_files(&[("polyglot.md", &trailing)]).expect_err(tail);
            assert!(error.to_string().contains("rules must be"), "{error}");
        }
    }
    assert_loads("globs: >-\n  #ok");
    assert_loads("globs: >- \t\n  \"a,\t \n  'b\n# c\n\nheadings: []");
    for (fields, reason) in [
        ("globs: >-\n  #bad{", "/globs"),
        ("globs: >-\n  a,\n\n  b", "exactly two spaces"),
        ("globs: >-\n  a,\n  \n  b", "exactly two spaces"),
        ("globs: >-\n  a\n\nheadings: []", "exactly two spaces"),
        ("globs: >-\n  a,\n # c\n  b", "exactly two spaces"),
        ("globs: >-\n  a,\n# c\n  b", "unexpected indented line"),
        ("globs: >-\n# c\n  a", "at least one line"),
        ("globs: >- # c\n  a", "continuation"),
    ] {
        assert_yaml_rejected(fields, reason);
    }
}

#[test]
fn inline_comments_are_rejected_but_quoted_hashes_are_data() {
    for (fields, reason) in [
        ("globs: a # c", "must be a string"),
        ("globs: a\t# c", "must be a string"),
        ("globs: # c", "must be a string"),
        ("globs: \"a\" # c", "double-quoted string"),
        ("globs: 'a' # c", "single-quoted string"),
        ("headings: [\"a\"] # c", "JSON-compatible"),
        ("paths: [\"a\"] # c", "JSON-compatible"),
        ("paths: # c\n  - a", "JSON-compatible"),
    ] {
        assert_yaml_rejected(fields, reason);
    }
    for value in ["C#", "a#b", "\"a # b\"", "'a # b'", "'it''s'", "'a\\q'"] {
        assert_loads(&format!("# c\nglobs: {value}\n  # c"));
    }
}

#[test]
fn double_quoted_escapes_follow_the_yaml_table() {
    for escape in [
        "\\0",
        "\\a",
        "\\b",
        "\\t",
        "\\\t",
        "\\v",
        "\\f",
        "\\e",
        "\\ ",
        "\\\"",
        "\\/",
        "\\\\",
        "\\N",
        "\\_",
        "\\L",
        "\\P",
        "\\x2a",
        "\\u002A",
        "\\U0001F600",
        "\\\\x7b",
    ] {
        assert_loads(&format!("globs: \"a{escape}b\""));
    }
    assert_loads("trigger: \"m\\U00000061nual\"");
    assert_loads("globs: \"**/my\\ file.rs\"");
    for (fields, reason) in [
        ("trigger: \"glo\\x62\"", "\"globs\" is a required property"),
        ("globs: \"\\U0000007B\"", "/globs"),
        ("globs: \"a\\u000Ab\"", "/globs"),
        ("globs: \"a\\nb\"", "/globs"),
        ("globs: \"a\\rb\"", "/globs"),
    ] {
        assert_yaml_rejected(fields, reason);
    }
    // Equal decoded items prove the exact code point of each short escape.
    for (short, hex) in [
        ("0", "00"),
        ("a", "07"),
        ("b", "08"),
        ("t", "09"),
        ("\t", "09"),
        ("n", "0A"),
        ("v", "0B"),
        ("f", "0C"),
        ("r", "0D"),
        ("e", "1B"),
        (" ", "20"),
        ("\"", "22"),
        ("/", "2F"),
        ("\\", "5C"),
        ("N", "85"),
        ("_", "A0"),
        ("L", "2028"),
        ("P", "2029"),
    ] {
        let fields = format!("paths:\n  - \"a\\{short}b\"\n  - \"a\\U{hex:0>8}b\"");
        assert_yaml_rejected(&fields, "/paths");
        assert_loads(&fields.replace("b\"\n", "c\"\n"));
    }
    for escape in [
        "\\q",
        "\\x",
        "\\x2",
        "\\x2g",
        "\\u12",
        "\\u002",
        "\\U0000007",
        "\\uD800",
        "\\uDC00",
        "\\uD83D\\uDE00",
        "\\U0000D800",
        "\\U00110000",
        "\\UFFFFFFFF",
        "\\x+1",
        "\\",
    ] {
        assert_yaml_rejected(&format!("globs: \"{escape}\""), "double-quoted string");
    }
}

#[test]
fn unprintable_yaml_source_text_is_rejected() {
    for character in [
        '\0', '\u{7}', '\r', '\u{7f}', '\u{85}', '\u{2028}', '\u{2029}', '\u{fffe}',
    ] {
        for fields in [
            format!("globs: a{character}b"),
            format!("globs: \"a{character}b\""),
            format!("globs: >-\n  a{character}b"),
            format!("paths:\n  - a{character}b"),
            format!("# c{character}trigger: bogus"),
        ] {
            assert_yaml_rejected(&fields, "YAML text does not allow");
        }
    }
    assert_loads("globs: \"é\t\u{a0}\u{1f600}\"");
}

#[test]
fn plain_scalars_follow_the_exact_exclusion_grammar() {
    let rejected = "~ << = y Y n N null Null NULL true True TRUE false False FALSE yes Yes YES \
        no No NO on On ON off Off OFF 0 -12 1. .5 1.5 1e5 1E-3 +1.e+2 1_0 0_7 -017 0b101 -0b1_ \
        0x1F +0xa_ 0o17 1:59 -1_0:5:59 1_0.5_ 1_0.5e+3 .5_ 0:59. 1:30:59.5 .inf -.Inf +.INF \
        .nan .NaN .NAN 2026-12-31 9999-99-99 2026-12-31T10:00:00Z 2026-1-2t1:02:03.";
    let spaced = [
        "2026-12-31 10:00:00",
        "2026-12-31 \t 10:00:00 Z",
        "2026-1-2t1:02:03.4 -3:30",
        "2026-12-31 10:00:00+01",
    ];
    for value in rejected.split_whitespace().chain(spaced) {
        assert_yaml_rejected(&format!("globs: {value}"), "globs must be a string");
        assert_yaml_rejected(&format!("paths:\n  - {value}"), "must be a string");
        assert_loads(&format!("globs: \"{value}\""));
        assert_loads(&format!("globs: '{value}'"));
        assert_loads(&format!("globs: >-\n  {value}"));
    }
    let accepted = "._5 1.2.3 0xZZ 0x 0b 0b12 0o 0o8 -0o17 08x 1:60 0:59 1:5:60 -.5_ 1_0e5 1_0.5e3 \
        1e --1 +-1 -.nan .iNF .Nan nULL tRue oN 2026-1-2 2026-12-31T1:59 2026-12-31T \
        2026-12-31T10:00:00z 2026-12-31T10:00:0 26-12-31 -2026-12-31 2026-12-31T10:00:00+123 \
        2026-12-31T10:00:00+1:2 2026-12-31T10:00:00-notes -a ?a :a a:b";
    let spaced = [
        "2026-12-31 1:59",
        "2026-12-31 10:00:00 -notes",
        "2026-12-31T 10:00:00",
        "null null",
    ];
    for value in accepted.split_whitespace().chain(spaced) {
        assert_loads(&format!("globs: {value}"));
        assert_loads(&format!("paths:\n  - {value}"));
    }
}

#[test]
fn descriptions_use_the_shared_scalar_decoder() {
    let load = |value: &str| load_fixture(&format!("---\ndescription: {value}\n---\n# body"));
    for value in ["Plain text, C#.", "\"a # b: \\x41\"", "'it''s'", "\"null\""] {
        assert_eq!(load(value), Ok(()), "{value:?}");
    }
    for (value, reason) in [
        ("\"a", "quoted string"),
        ("\"a\" b", "quoted string"),
        ("\"\\q\"", "quoted string"),
        ("'a", "quoted string"),
        ("'a'b'", "quoted string"),
        ("null", "must be a string"),
        ("12", "must be a string"),
        ("a: b", "must be a string"),
        ("a # c", "must be a string"),
        ("", "must be a string"),
        ("a\n  b", "continuation"),
        ("\"\"", "/description"),
    ] {
        assert_rejected(load(value), reason, value);
    }
}

#[test]
fn malformed_json_polyglot_fields_are_rejected() {
    for (fields, reason) in [
        (
            json!({"trigger": "glob"}),
            "\"globs\" is a required property",
        ),
        (json!({"trigger": "sometimes"}), "/trigger"),
        (json!({"trigger": null}), "/trigger"),
        (json!({"trigger": true}), "expected a string"),
        (json!({"globs": null}), "/globs"),
        (json!({"globs": ["**/*.rs"]}), "expected a string"),
        (json!({"globs": 42}), "expected a string"),
        (json!({"globs": "a\nb"}), "/globs"),
        (json!({"glob": "**/*.rs"}), "unknown field `glob`"),
    ] {
        assert_rejected(load_json(&fields), reason, &fields.to_string());
    }
}

#[test]
fn braces_and_blank_glob_arms_are_rejected_in_both_forms() {
    for globs in [
        "", " ", ",a", "a,,b", "a, ,b", "a,", "a, ", "*.{rs", "*.rs}",
    ] {
        let yaml = format!("globs: \"{globs}\"");
        assert_rejected(load_yaml(&yaml), "/globs", &yaml);
        let json = json!({ "globs": globs });
        assert_rejected(load_json(&json), "/globs", &json.to_string());
    }
}

#[test]
fn only_the_entry_document_is_always_on() {
    assert_eq!(RULE_DOCUMENT_SOURCES.len(), 34);
    let entry = source(ENTRY_SOURCE);
    assert_eq!(frontmatter_field(entry, "trigger"), Some("always_on"));
    assert_eq!(frontmatter_field(entry, "globs"), None);
    assert_eq!(frontmatter_field(entry, "paths"), None);
    let entry_body = body(entry).expect("entry body");
    assert!(entry_body.lines().any(|line| line == ENTRY_DOCUMENT_MARKER));

    let (mut rules, mut patterns) = (0, 0);
    for (path, contents) in scoped_sources() {
        if path.starts_with("templates/claude-rules/rules/patterns/") {
            patterns += 1;
        } else if path.starts_with("templates/claude-rules/rules/") {
            rules += 1;
        }
        assert_eq!(
            frontmatter_field(contents, "trigger"),
            Some("glob"),
            "{path}"
        );
        assert_eq!(frontmatter_field(contents, "globs"), Some(">-"), "{path}");
    }
    assert_eq!((rules, patterns), (25, 8));
}

#[test]
fn rule_files_fit_the_cap_and_hide_polyglot_fields_from_the_body() {
    for (path, contents) in RULE_DOCUMENT_SOURCES {
        assert!(
            contents.len() < MAX_RULE_FILE_BYTES,
            "{path} is {} bytes",
            contents.len()
        );
        let prose = body(contents).expect("rule body");
        assert!(!prose.starts_with("---"), "{path} keeps a delimiter");
        for field in ["trigger:", "globs:"] {
            assert!(!prose.contains(field), "{path} leaks `{field}`");
        }
    }
}

#[test]
fn shipped_globs_equal_the_expanded_native_paths() {
    for (path, contents) in scoped_sources() {
        let globs = folded_globs(contents);
        assert!(!globs.contains(['{', '}', '\r', '\n']), "{path}");
        let shipped: Vec<&str> = globs.split(", ").collect();
        assert!(
            shipped
                .iter()
                .all(|glob| !glob.is_empty() && glob.trim() == *glob && !glob.contains(',')),
            "{path} has a blank or unseparated glob"
        );
        let distinct: BTreeSet<_> = shipped.iter().collect();
        assert_eq!(distinct.len(), shipped.len(), "{path} repeats a glob");

        let mut native = frontmatter_paths(contents);
        assert!(!native.is_empty(), "{path} needs paths");
        if path == STATE_SOURCE {
            native = native.iter().map(|path| widen_state_path(path)).collect();
        }
        // The shipped count bounds the expansion, so excess arms fail early.
        let expected = expand_braces(&native, shipped.len())
            .unwrap_or_else(|| panic!("{path} paths expand past the shipped globs"));
        assert_eq!(shipped, expected, "{path}");
    }
}

#[test]
fn state_globs_are_the_bounded_approximation() {
    let contents = source(STATE_SOURCE);
    let native = frontmatter_paths(contents);
    let arms: Vec<usize> = native
        .iter()
        .map(|path| {
            let widened = [widen_state_path(path)];
            expand_braces(&widened, 94).expect("bounded arms").len()
        })
        .collect();
    assert_eq!(arms, [20, 4, 5, 10, 14, 18, 23]);
    assert_eq!(expand_braces(&native, 94), None, "exact paths must not fit");

    let globs = folded_globs(contents);
    let shipped: BTreeSet<&str> = globs.split(", ").collect();
    assert_eq!(shipped.len(), 94);
    let selects = |file| shipped.iter().any(|glob| file_pattern_matches(glob, file));
    assert!(selects("src/worker.rs") && selects("src/state/mod.rs"));
    assert!(!selects("src/lib.rs"));
}

#[test]
fn test_expander_keeps_source_order_and_stops_at_its_limit() {
    let patterns = ["{a,b}{-,_}x".to_string(), "y".to_string()];
    let expected = ["a-x", "a_x", "b-x", "b_x", "y"].map(str::to_string);
    assert_eq!(expand_braces(&patterns, 5), Some(expected.to_vec()));
    assert_eq!(expand_braces(&patterns, 4), None);
    assert_eq!(expand_braces(&["{a,b}".repeat(200)], 94), None);
}

#[test]
fn repository_files_do_not_refer_to_the_retired_standards_filename() {
    let retired_name = ["coding", "Standards", ".md"].concat();
    for absolute in repository_files() {
        let path = absolute
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .expect("repository file is under the manifest directory");
        let path = path.to_string_lossy();
        if path == retired_name || path == ".codex-brief.md" {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(&absolute) else {
            continue;
        };
        assert!(
            !contents.contains(&retired_name),
            "{path} must use rule-file references instead of the retired filename"
        );
    }
}

#[test]
fn repository_files_do_not_store_line_number_anchors() {
    for absolute in repository_files() {
        let path = absolute
            .strip_prefix(env!("CARGO_MANIFEST_DIR"))
            .expect("repository file is under the manifest directory")
            .to_string_lossy();
        let Ok(contents) = std::fs::read_to_string(&absolute) else {
            continue;
        };
        assert!(
            !contains_line_anchor(&contents),
            "{path} stores a line anchor"
        );
    }
}

#[test]
fn line_anchor_requires_digits_after_prefix() {
    assert!(!contains_line_anchor("https://example.test/#License"));
    assert!(!contains_line_anchor("#Login"));
    let anchor = format!("https://github.test/repo{}L42", "#");
    assert!(contains_line_anchor(&anchor));
}

fn source(path: &str) -> &'static str {
    RULE_DOCUMENT_SOURCES
        .iter()
        .find(|(candidate, _)| *candidate == path)
        .map(|(_, contents)| *contents)
        .expect("source is embedded")
}

fn scoped_sources() -> impl Iterator<Item = (&'static str, &'static str)> {
    RULE_DOCUMENT_SOURCES
        .iter()
        .copied()
        .filter(|(path, _)| *path != ENTRY_SOURCE)
}

fn load_yaml(fields: &str) -> Result<(), String> {
    let contents = format!("---\ndescription: Polyglot fixture.\n{fields}\n---\n# body");
    load_fixture(&contents)
}

fn assert_loads(fields: &str) {
    assert_eq!(load_yaml(fields), Ok(()), "{fields:?}");
}

fn load_json(fields: &serde_json::Value) -> Result<(), String> {
    let mut document = fields.clone();
    document["description"] = json!("Polyglot fixture.");
    load_fixture(&format!("---\n{document}\n---\n# body"))
}

/// Load a fixture with LF and CRLF line endings, which must agree.
fn load_fixture(contents: &str) -> Result<(), String> {
    let [lf, crlf] = line_endings(contents).map(|contents| {
        assert_eq!(body(&contents).expect("fixture body"), "# body");
        load_rule_files(&[("polyglot.md", &contents)])
            .map(|rules| assert!(rules.is_empty()))
            .map_err(|error| error.to_string())
    });
    assert_eq!(lf, crlf, "{contents:?}");
    lf
}

fn line_endings(contents: &str) -> [String; 2] {
    let lf = contents.replace("\r\n", "\n");
    let crlf = lf.replace('\n', "\r\n");
    [lf, crlf]
}

fn assert_yaml_rejected(fields: &str, reason: &str) {
    assert_rejected(load_yaml(fields), reason, fields);
}

/// Require a line-numbered parser error rather than a later schema verdict.
fn assert_syntax_error(contents: &str) {
    let error = load_fixture(contents).expect_err(contents);
    assert!(
        error.contains("malformed frontmatter: line ") && !error.contains("schema violation"),
        "{contents:?}: {error}"
    );
}

fn assert_rejected(result: Result<(), String>, reason: &str, fields: &str) {
    let error = result.expect_err(fields);
    assert!(error.contains("polyglot.md"), "{fields:?}: {error}");
    assert!(error.contains(reason), "{fields:?}: {error}");
}

/// Return the text after a top-level key on its own line.
fn frontmatter_field<'a>(contents: &'a str, key: &str) -> Option<&'a str> {
    let (frontmatter, _) = contents.strip_prefix("---\n")?.split_once("\n---\n")?;
    frontmatter
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
        .map(str::trim)
}

/// Decode shipped `globs: >-` text independently of the production parser.
fn folded_globs(contents: &str) -> String {
    let (_, block) = contents
        .split_once("\nglobs: >-\n")
        .expect("folded globs block");
    let lines: Vec<&str> = block
        .lines()
        .map_while(|line| line.strip_prefix("  "))
        .collect();
    let (last, wrapped) = lines.split_last().expect("at least one folded line");
    assert!(wrapped.iter().all(|line| line.ends_with(',')));
    assert!(!last.ends_with(','));
    assert!(lines.iter().all(|line| line.trim() == *line));
    lines.join(" ")
}

fn widen_state_path(path: &str) -> String {
    let stem = path
        .strip_suffix(STATE_EXTENSIONS)
        .expect("state path ends with the exact extension group");
    format!("{stem}.*")
}

/// Expand non-nested brace groups in source order, returning `None` before
/// holding more than `limit` results.
fn expand_braces(patterns: &[String], limit: usize) -> Option<Vec<String>> {
    let mut expanded = Vec::new();
    for pattern in patterns {
        let mut partial = vec![String::new()];
        let mut rest = pattern.as_str();
        while let Some((prefix, group)) = rest.split_once('{') {
            let (arms, tail) = group.split_once('}').expect("closed brace group");
            assert!(!arms.contains('{'), "nested braces in {pattern}");
            let arms: Vec<&str> = arms.split(',').collect();
            if partial.len() * arms.len() > limit {
                return None;
            }
            partial = partial
                .iter()
                .flat_map(|head| arms.iter().map(move |arm| format!("{head}{prefix}{arm}")))
                .collect();
            rest = tail;
        }
        if expanded.len() + partial.len() > limit {
            return None;
        }
        expanded.extend(partial.into_iter().map(|head| head + rest));
    }
    Some(expanded)
}

fn frontmatter_paths(contents: &str) -> Vec<String> {
    let Some(frontmatter) = contents.strip_prefix("---\n") else {
        return Vec::new();
    };
    let Some((frontmatter, _)) = frontmatter.split_once("\n---\n") else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    let mut reading = false;
    for line in frontmatter.lines() {
        let trimmed = line.trim();
        if trimmed == "paths:" {
            reading = true;
            continue;
        }
        if reading && !line.starts_with(' ') {
            break;
        }
        if reading && let Some(path) = trimmed.strip_prefix("- ") {
            paths.push(path.trim_matches('"').to_string());
        }
    }
    paths
}

/// Read only paths tracked by Git so local evidence and scratch files cannot
/// change the repository invariant tests.
fn repository_files() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = Command::new("git")
        .args(["ls-files", "--cached", "-z"])
        .current_dir(root)
        .output()
        .expect("git ls-files starts");
    assert!(output.status.success(), "git ls-files must succeed");
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| root.join(String::from_utf8_lossy(path).as_ref()))
        .collect()
}

/// Match only the GitHub-style line-anchor prefix followed by a line number.
fn contains_line_anchor(contents: &str) -> bool {
    contents
        .as_bytes()
        .windows(3)
        .any(|window| window[0] == b'#' && window[1] == b'L' && window[2].is_ascii_digit())
}

/// Naming conventions that the matcher once covered only through mid-name
/// matches stay selected through explicit globs; true mid-name false positives
/// stay unselected.
#[test]
fn conventional_prefixed_files_keep_rule_scope_without_mid_name_matches() {
    let registry = load_registry().expect("embedded registry");
    let scoped = |id: &str, path: &str| {
        registry
            .iter()
            .find(|rule| rule.id == id)
            .unwrap_or_else(|| panic!("rule {id}"))
            .applies_to
            .file_patterns
            .iter()
            .any(|pattern| file_pattern_matches(pattern, path))
    };
    let config_rules = [
        "new-dependency-review",
        "dependency-change-review",
        "config-schema-review",
        "documentation-change-review",
    ];
    for path in [
        "requirements.txt",
        "svc/requirements.txt",
        "dev-requirements.txt",
        "svc/test-requirements.txt",
        "requirements-dev.txt",
        "requirements_test.txt",
        "svc/prod_requirements.txt",
        "requirements.dev.txt",
        "doc-requirements.txt",
        "extras_requirements.txt",
        "prod.env.example",
        "svc/local.env.example",
    ] {
        for id in config_rules {
            assert!(scoped(id, path), "{id} must scope {path}");
        }
    }
    for path in [
        "XREADME.md",
        "mydocs/x.md",
        "product_requirements.txt",
        "spec/user-requirements.txt",
    ] {
        for id in config_rules {
            assert!(!scoped(id, path), "{id} must not scope {path}");
        }
    }
    for path in [
        "api.Dockerfile",
        "svc/api.Dockerfile",
        "web.dockerfile",
        "prod.docker-compose.yml",
        "dev-docker-compose.yaml",
    ] {
        assert!(scoped("iac-validation-review", path), "{path}");
    }
    assert!(!scoped(
        "iac-validation-review",
        "x.github/workflows/ci.yml"
    ));
    for path in ["unit_tests/client.py", "svc/integration-tests/helpers.py"] {
        assert!(scoped("test-quality-guidance", path), "{path}");
    }
    for path in ["src/latest_version.py", "contests/x.py"] {
        assert!(!scoped("test-quality-guidance", path), "{path}");
    }
}
