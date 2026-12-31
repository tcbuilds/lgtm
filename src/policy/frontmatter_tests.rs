use super::*;

#[test]
fn malformed_frontmatter_has_a_specific_error() {
    let error = parse_file("fixture.md", "---\n{\n---\n# body").expect_err("must fail");
    assert!(matches!(error, FrontmatterError::Malformed { .. }));
    assert!(error.to_string().contains("fixture.md"));
}

#[test]
fn yaml_frontmatter_rejects_unknown_top_level_keys() {
    let contents = "---\npath:\n  - \"**/*.py\"\n---\n# body";
    let error = load_rule_files(&[("fixture.md", contents)]).expect_err("unknown key");
    assert!(error.to_string().contains("path"));
    assert!(error.to_string().contains("unknown frontmatter key"));
}

#[test]
fn duplicate_frontmatter_ids_have_both_paths() {
    let rule = load_registry().expect("embedded registry")[0].clone();
    let document = serde_json::to_string(&RuleFrontmatter {
        description: "Duplicate ID fixture.".to_string(),
        paths: Vec::new(),
        trigger: None,
        globs: None,
        headings: Vec::new(),
        rules: vec![rule],
    })
    .expect("document JSON");
    let first = format!("---\n{document}\n---\nbody");
    let second = format!("---\n{document}\n---\nbody");
    let error = load_rule_files(&[("first.md", &first), ("second.md", &second)])
        .expect_err("duplicate must fail");
    assert!(error.to_string().contains("no-committed-secrets"));
    assert!(error.to_string().contains("first.md"));
    assert!(error.to_string().contains("second.md"));
}

#[test]
fn rule_ids_absent_from_rule_order_are_rejected_by_name() {
    let mut rule = load_registry().expect("embedded registry")[0].clone();
    rule.id = "renamed-rule".to_string();
    let error = order_rules(vec![rule], &["no-committed-secrets"]).expect_err("mismatch");
    match &error {
        FrontmatterError::RuleOrderMismatch { missing, unknown } => {
            assert_eq!(missing, &["no-committed-secrets"]);
            assert_eq!(unknown, &["renamed-rule"]);
        }
        other => panic!("unexpected error: {other}"),
    }
    assert!(error.to_string().contains("no-committed-secrets"));
    assert!(error.to_string().contains("renamed-rule"));
}

#[test]
fn duplicate_rule_order_ids_are_rejected_by_name() {
    let rule = load_registry().expect("embedded registry")[0].clone();
    let error = order_rules(
        vec![rule],
        &["no-committed-secrets", "no-committed-secrets"],
    )
    .expect_err("duplicate order id");
    match &error {
        FrontmatterError::DuplicateRuleOrderId { id } => {
            assert_eq!(id, "no-committed-secrets");
        }
        other => panic!("unexpected error: {other}"),
    }
    assert!(error.to_string().contains("no-committed-secrets"));
}

#[test]
fn body_excludes_frontmatter_sentinel() {
    let body = body("---\n{\"sentinel\":\"hidden\"}\n---\n# body").expect("body");
    assert!(
        !body.contains("sentinel"),
        "frontmatter key `sentinel` leaked"
    );
    assert_eq!(body, "# body");
}

#[test]
fn crlf_frontmatter_delimiters_parse_rules() {
    let rule = load_registry().expect("embedded registry")[0].clone();
    let document = serde_json::json!({
        "description": "CRLF fixture.",
        "rules": [rule.clone()]
    })
    .to_string();
    let fixture = format!("---\r\n{document}\r\n---\r\nbody");
    let rules = load_rule_files(&[("crlf-fixture.md", &fixture)]).expect("CRLF fixture");
    assert_eq!(rules, vec![rule]);
}

#[test]
fn embedded_rule_body_excludes_machine_fields() {
    let body = body(include_str!(
        "../../templates/claude-rules/rules/patterns/core.md"
    ))
    .expect("embedded rule body");
    assert!(
        !body.contains("no-committed-secrets"),
        "frontmatter id `no-committed-secrets` leaked"
    );
    assert!(
        !body.contains("\"overridable\""),
        "frontmatter key `overridable` leaked"
    );
    assert!(body.starts_with("# Core Patterns"));
}

#[test]
fn security_critical_overrides_remain_disabled() {
    let rules = load_registry().expect("embedded registry");
    for id in [
        "no-committed-secrets",
        "sql-parameterization",
        "destructive-operation-safeguards",
        "auth-change-security-review",
    ] {
        let rule = rules.iter().find(|rule| rule.id == id).expect("rule id");
        assert!(!rule.overridable, "{id} must remain non-overridable");
    }
}

fn parse_fields(fields: &str) -> Result<RuleFrontmatter, FrontmatterError> {
    let contents = format!("---\ndescription: Fixture.\n{fields}\n---\nbody");
    parse_file("fixture.md", &contents).map(|document| document.expect("frontmatter"))
}

fn assert_malformed(fields: &str, reason: &str) {
    match parse_fields(fields) {
        Err(FrontmatterError::Malformed { reason: actual, .. }) => assert!(
            actual.contains(reason),
            "{fields:?}: expected {reason:?}, got {actual:?}"
        ),
        other => panic!("{fields:?} must be malformed, got {other:?}"),
    }
}

#[test]
fn folded_globs_join_with_one_space_before_following_fields() {
    let fields = "paths:\n  - \"**/*.{rs,py}\"\ntrigger: glob\nglobs: >-\n  **/*.rs, **/*.py,\n  **/#x/*,\n  rules:/**, headings:/**\nheadings: [\"Heading\"]";
    for fields in [fields.to_string(), fields.replace('\n', "\r\n")] {
        let document = parse_fields(&fields).expect("folded globs");
        assert_eq!(document.trigger.as_deref(), Some("glob"));
        assert_eq!(
            document.globs.as_deref(),
            Some("**/*.rs, **/*.py, **/#x/*, rules:/**, headings:/**")
        );
        assert_eq!(document.paths, ["**/*.{rs,py}"]);
        assert_eq!(document.headings, ["Heading"]);
    }
}

#[test]
fn folded_line_resembling_a_key_is_not_a_field() {
    for key in ["paths:", "headings:", "rules:", "trigger: manual"] {
        let document = parse_fields(&format!("globs: >-\n  a,\n  {key}")).expect("fold data");
        assert_eq!(document.globs, Some(format!("a, {key}")));
        assert_eq!(document.trigger, None);
        assert!(document.paths.is_empty() && document.headings.is_empty());
    }
}

#[test]
fn rules_parse_after_folded_globs_that_mention_them() {
    let rule = load_registry().expect("embedded registry")[0].clone();
    let rules = serde_json::to_string(&[&rule]).expect("rules JSON");
    let fields = format!("trigger: glob\nglobs: >-\n  rules:/**\nrules:\n  {rules}");
    let document = parse_fields(&fields).expect("rules after globs");
    assert_eq!(document.rules, vec![rule]);
}

#[test]
fn single_line_string_scalars_are_decoded() {
    for (value, expected) in [
        (r#""**/*.rs, **/*.py""#, "**/*.rs, **/*.py"),
        ("'**/it''s/*'", "**/it's/*"),
        ("src/*.rs, tests/*.rs", "src/*.rs, tests/*.rs"),
        ("\"123\"", "123"),
        ("\"**/a # b: c\"", "**/a # b: c"),
    ] {
        let document = parse_fields(&format!("globs: {value}")).expect(value);
        assert_eq!(document.globs.as_deref(), Some(expected));
    }
}

#[test]
fn every_trigger_is_accepted_and_absence_is_not_serialized() {
    for trigger in ["always_on", "glob", "model_decision", "manual"] {
        let document =
            parse_fields(&format!("trigger: {trigger}\nglobs: \"*.rs\"")).expect(trigger);
        assert_eq!(document.trigger.as_deref(), Some(trigger));
    }
    let absent = parse_fields("headings: []").expect("no trigger");
    let serialized = serde_json::to_value(&absent).expect("serialize");
    assert!(serialized.get("trigger").is_none() && serialized.get("globs").is_none());
}

#[test]
fn duplicate_keys_are_rejected_but_quoted_text_is_not_a_key() {
    assert_malformed("trigger: manual\ntrigger: manual", "duplicate");
    assert_malformed("trigger: manual\n\"trigger\": manual", "duplicate");
    assert_malformed("globs: \"a\"\nglobs: >-\n  b", "duplicate");
    let contents = "---\ndescription: \"Not trigger: glob or globs: x\"\n---\n";
    let document = parse_file("fixture.md", contents)
        .expect("quoted text")
        .expect("frontmatter");
    assert_eq!((document.trigger, document.globs), (None, None));
}

#[test]
fn non_string_and_ambiguous_scalars_are_rejected() {
    for key in ["trigger", "globs"] {
        for value in [
            "",
            " ~",
            " null",
            " true",
            " False",
            " off",
            " 12",
            " -1.5e3",
            " 0x1F",
            " .inf",
            " 2026-12-31",
            " [\"a\"]",
            " {a: b}",
            " - a",
            " *alias",
            " &anchor a",
            " !!str a",
            " a: b",
            " a # comment",
        ] {
            assert_malformed(&format!("{key}:{value}"), "must be a string");
        }
        for value in ["\"a", "\"a\" b", "'a", "'a'b'", "'"] {
            assert_malformed(&format!("{key}: {value}"), "quoted string");
        }
        assert_malformed(&format!("{key}:\n  - \"a\""), "continuation");
        assert_malformed(&format!("{key}: a,\n  b"), "continuation");
        assert_malformed(&format!("{key}:a"), "space between");
    }
}

#[test]
fn malformed_globs_folds_are_rejected() {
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
        assert_malformed(&format!("globs: >-\n{fold}"), "exactly two spaces");
    }
    assert_malformed("globs: >-\n  a\n  b", "after a comma");
    assert_malformed("globs: >-", "at least one line");
    assert_malformed("globs: >-\nheadings: []", "at least one line");
    for indicator in ["|", ">", "|-", ">+", "|+", ">2-"] {
        assert_malformed(&format!("globs: {indicator}\n  a"), "continuation");
        assert_malformed(&format!("globs: {indicator}"), "must be a string");
    }
    assert_malformed("trigger: >-\n  glob", "continuation");
}

#[test]
fn schema_rejects_invalid_trigger_and_globs_values() {
    assert_malformed("trigger: glob", "\"globs\" is a required property");
    assert_malformed("trigger: sometimes", "schema violation at /trigger");
    assert_malformed("glob: a", "unknown frontmatter key `glob`");
    for globs in [
        "", " ", "*.{rs", "*.rs}", "a,,b", "a, ,b", ",a", "a,", "a\\nb", "a\\rb",
    ] {
        assert_malformed(&format!("globs: \"{globs}\""), "schema violation at /globs");
    }
    assert_malformed("globs: >-\n  a,", "schema violation at /globs");
}

#[test]
fn json_frontmatter_rejects_wrong_field_types() {
    for (field, value) in [
        ("trigger", "null"),
        ("globs", "null"),
        ("trigger", "true"),
        ("globs", "[\"a\"]"),
        ("globs", "1"),
    ] {
        let contents = format!("---\n{{\"description\":\"x\",\"{field}\":{value}}}\n---\n");
        let error = parse_file("fixture.md", &contents).expect_err("wrong type");
        assert!(matches!(error, FrontmatterError::Malformed { .. }));
    }
    let contents = "---\n{\"description\":\"x\",\"trigger\":\"glob\",\"globs\":\"a\"}\n---\n";
    let document = parse_file("fixture.md", contents).expect("valid JSON form");
    assert_eq!(document.expect("frontmatter").globs.as_deref(), Some("a"));
}
