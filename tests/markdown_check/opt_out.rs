//! `disabled_rules` turns the Markdown check off without a registry rule.

use serde_json::{Value, json};

use super::{BAD, CLEAN, Fixture};

fn config(disabled: &[&str], severity: Value) -> String {
    json!({
        "version": "2",
        "profile": "default",
        "workspaces": [],
        "disabled_rules": disabled,
        "severity_overrides": severity
    })
    .to_string()
}

#[test]
fn a_disabled_check_runs_nothing_and_is_recorded() {
    for stand_in in [Some(CLEAN), None] {
        let fixture = Fixture::with_stand_in(stand_in);
        fixture.repo.write("notes.md", BAD);
        fixture
            .repo
            .write(".lgtm/config.json", &config(&["markdown-lint"], json!({})));

        let (output, results) = fixture.check(&[]);

        assert!(results.is_empty(), "{results:?}");
        assert_eq!(fixture.invocations(), 0);
        let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
        assert!(!stdout.contains("markdown"), "{stdout}");
        let ledger = fixture.repo.read(".lgtm/evidence/evidence.jsonl");
        let record: Value = serde_json::from_str(ledger.lines().last().expect("a record"))
            .expect("evidence is JSON");
        assert_eq!(
            record["overrides"],
            json!([{ "rule_id": "markdown-lint", "action": "disabled", "severity": null }])
        );
    }
}

#[test]
fn its_severity_cannot_be_overridden() {
    let fixture = Fixture::with_stand_in(Some(CLEAN));
    fixture.repo.write("notes.md", BAD);
    let severity = json!({ "markdown-lint": "error" });
    fixture
        .repo
        .write(".lgtm/config.json", &config(&[], severity));

    let output = fixture.command(&["check"]).output().expect("check runs");

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    assert!(stderr.contains("can only be disabled"), "{stderr}");
    assert_eq!(fixture.invocations(), 0);
}
