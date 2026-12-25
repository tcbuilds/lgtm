//! Deterministic full M1 hook loop against the checked-in Python example.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

mod common;
use common::TempRepo;

fn run_hook(repo: &TempRepo, path: &str, event: &str, tool_name: Option<&str>) -> Output {
    let payload = match tool_name {
        Some(name) => json!({
            "session_id": "m1-e2e",
            "cwd": repo.path(),
            "tool_name": name,
            "tool_input": { "file_path": path },
        }),
        None => json!({ "session_id": "m1-e2e", "cwd": repo.path() }),
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["hook", event])
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", repo.path().join("bin").display()),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("hook spawns");
    child
        .stdin
        .take()
        .expect("stdin piped")
        .write_all(payload.to_string().as_bytes())
        .expect("payload writes");
    child.wait_with_output().expect("hook completes")
}

fn run_check(repo: &TempRepo) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["check", "--tier", "full"])
        .current_dir(repo.path())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", repo.path().join("bin").display()),
        )
        .output()
        .expect("explicit check completes")
}

fn install_fake_gitleaks(repo: &TempRepo) {
    let script = r#"#!/bin/sh
if [ "$1" = "version" ]; then echo "test-1.0"; exit 0; fi
report=""; source=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --report-path) report="$2"; shift 2 ;;
    --source) source="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if grep -q 'PLANTED_''SECRET_MARKER' "$source"; then
  printf '[{"RuleID":"test-secret","Description":"test finding","File":"%s","StartLine":1}]' "$source" > "$report"
  exit 2
fi
printf '[]' > "$report"
exit 0
"#;
    repo.write_executable("bin/gitleaks", script);
}

#[test]
fn secret_feedback_and_explicit_checks_write_well_formed_evidence() {
    let repo = TempRepo::new();
    install_fake_gitleaks(&repo);
    let example = std::fs::read_to_string("examples/python-service/src/python_service/pricing.py")
        .expect("checked-in example exists");
    repo.write(
        "pyproject.toml",
        &std::fs::read_to_string("examples/python-service/pyproject.toml")
            .expect("example metadata"),
    );
    repo.write(
        "src/python_service/pricing.py",
        &format!("PLANTED_SECRET_MARKER = True\n{example}"),
    );
    let path = repo
        .path()
        .join("src/python_service/pricing.py")
        .to_string_lossy()
        .into_owned();

    let post = run_hook(&repo, &path, "post-tool-use", Some("Write"));
    assert!(post.status.success());
    let feedback: Value = serde_json::from_slice(&post.stdout).expect("feedback JSON");
    assert!(feedback.get("decision").is_none());
    assert_eq!(
        feedback["hookSpecificOutput"]["hookEventName"],
        "PostToolUse"
    );
    assert!(
        feedback["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .expect("feedback context")
            .contains("no-committed-secrets")
    );

    let completion = run_hook(&repo, &path, "stop", None);
    assert!(completion.status.success());
    assert!(String::from_utf8_lossy(&completion.stdout).contains("no checks ran"));
    assert!(!repo.exists(".lgtm/evidence/evidence.jsonl"));

    let failed = run_check(&repo);
    assert_eq!(failed.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&failed.stdout).contains("lgtm check failed"));

    repo.write("src/python_service/pricing.py", &example);
    let clean_check = run_check(&repo);
    assert!(clean_check.status.success(), "clean check: {clean_check:?}");

    let evidence = repo.read(".lgtm/evidence/evidence.jsonl");
    let schema: Value = serde_json::from_str(include_str!("../schemas/evidence.schema.json"))
        .expect("evidence schema is valid JSON");
    let validator = jsonschema::validator_for(&schema).expect("evidence schema compiles");
    assert!(evidence.lines().count() >= 2);
    for line in evidence.lines() {
        let record: Value = serde_json::from_str(line).expect("each evidence line is JSON");
        let errors: Vec<_> = validator
            .iter_errors(&record)
            .map(|error| error.to_string())
            .collect();
        assert!(errors.is_empty(), "evidence schema violations: {errors:?}");
        assert_eq!(record["task_id"], "unknown-session");
        assert!(record["rules"].is_object());
        assert!(record["results"].is_array());
        assert_eq!(record["coverage"][0]["status"], "not_applicable");
        assert!(
            record["policy_digest"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        assert!(
            record["binary_version"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        let started_at = record["started_at_ms"].as_u64().expect("start timestamp");
        let finished_at = record["finished_at_ms"].as_u64().expect("finish timestamp");
        assert!(finished_at >= started_at);
        assert!(
            record["touched_files_digest"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        assert!(
            record["config_digest"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        if let Some(command) = record["commands"]
            .as_array()
            .and_then(|items| items.first())
        {
            assert!(
                command["config_digest"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            );
            assert!(
                command["touched_files_digest"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            );
            assert!(
                command["policy_version"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            );
            assert!(
                command["binary_version"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            );
        }
    }
}

#[test]
fn missing_scanners_remain_unverified_in_explicit_check() {
    let repo = TempRepo::new();
    install_fake_gitleaks(&repo);
    repo.write("clean.py", "value = 1\n");
    let path = repo.path().join("clean.py").to_string_lossy().into_owned();
    assert!(
        run_hook(&repo, &path, "post-tool-use", Some("Edit"))
            .status
            .success()
    );

    let fake = repo.path().join("bin/gitleaks");
    let mut permissions = std::fs::metadata(&fake)
        .expect("fake metadata")
        .permissions();
    permissions.set_mode(0o644);
    std::fs::set_permissions(fake, permissions).expect("disable fake executable");

    let check = run_check(&repo);
    assert!(
        check.status.success(),
        "unverified checks must not be mislabeled failed"
    );
    let stdout = String::from_utf8(check.stdout).expect("UTF-8 stdout");
    assert!(stdout.contains("UNVERIFIED no-committed-secrets"));
    assert!(stdout.contains("UNVERIFIED no-swallowed-errors"));
    assert!(stdout.contains("UNVERIFIED no-broad-exception-handling"));
    assert!(stdout.contains("UNVERIFIED external-call-timeout"));
    assert!(stdout.contains("UNVERIFIED public-input-validation"));
    assert!(stdout.contains("UNVERIFIED sql-parameterization"));
    assert!(stdout.contains("UNVERIFIED bounded-retries-loops"));
    assert!(stdout.contains("UNVERIFIED destructive-operation-safeguards"));
    assert!(stdout.contains("UNVERIFIED regression-test-required"));
    assert!(stdout.contains("UNVERIFIED preserve-unrelated-user-changes"));
    assert!(stdout.contains("UNVERIFIED error-contract-review"));
    assert!(stdout.contains("UNVERIFIED behavior-test-quality"));
    assert!(stdout.contains("UNVERIFIED config-version-compatible"));
    let evidence = repo.read(".lgtm/evidence/evidence.jsonl");
    let record: Value = serde_json::from_str(evidence.lines().last().expect("evidence line"))
        .expect("evidence JSON");
    let unverified = record["results"]
        .as_array()
        .expect("results")
        .iter()
        .filter(|result| result["status"] == "unverified")
        .count();
    assert_eq!(record["rules"]["unverified"], unverified as u64);
    assert_eq!(record["rules"]["failed"], 0);
}

fn gitleaks_available() -> bool {
    Command::new("gitleaks")
        .arg("version")
        .output()
        .is_ok_and(|output| output.status.success())
}

const RULE_FREE_CONFIG: &str = "[allowlist]\npaths = ['''fixtures/''']\n";

/// A repository with a clean file in `sub` and a rule-free scanner config at
/// `config`, relative to the repository root.
fn repo_with_rule_free_config(config: &str) -> TempRepo {
    let repo = TempRepo::new();
    repo.write(".git/HEAD", "ref: refs/heads/main\n");
    repo.write(config, RULE_FREE_CONFIG);
    repo.write("sub/clean.py", "value = 1\n");
    repo
}

fn run_check_in_subdirectory(repo: &TempRepo) -> (Output, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["check", "--tier", "full"])
        .current_dir(repo.path().join("sub"))
        .output()
        .expect("explicit check completes");
    (output, secrets_result(repo))
}

fn secrets_result(repo: &TempRepo) -> Value {
    let evidence = repo.read(".lgtm/evidence/evidence.jsonl");
    let record: Value = serde_json::from_str(evidence.lines().last().expect("evidence line"))
        .expect("evidence JSON");
    record["results"]
        .as_array()
        .expect("results")
        .iter()
        .find(|result| result["rule_id"] == "no-committed-secrets")
        .expect("secret result")
        .clone()
}

#[test]
fn explicit_check_never_passes_a_rule_free_gitleaks_config() {
    if !gitleaks_available() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let repo = repo_with_rule_free_config(".gitleaks.toml");

    let (_output, secrets) = run_check_in_subdirectory(&repo);

    assert_eq!(secrets["status"], "unverified", "{secrets}");
    assert!(
        secrets["message"]
            .as_str()
            .is_some_and(|text| text.contains("loads no detection rules"))
    );
}

#[test]
fn a_rule_free_config_in_a_subdirectory_never_governs_the_check() {
    if !gitleaks_available() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let aws_key = format!("{}{}", "AKIA", "Z3ROBME2X7HGKLMN");
    for planted in ["a.py", "z.py", "sub/leak.py"] {
        let repo = repo_with_rule_free_config("sub/.gitleaks.toml");
        repo.write(planted, &format!("aws_access_key = \"{aws_key}\"\n"));

        let (output, secrets) = run_check_in_subdirectory(&repo);

        assert_eq!(output.status.code(), Some(2), "{planted}: {output:?}");
        assert_eq!(secrets["status"], "failed", "{planted}: {secrets}");
    }
}

#[test]
fn inherited_gitleaks_config_variables_never_hide_a_finding() {
    if !gitleaks_available() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let outside = TempRepo::new();
    outside.write("rule-free.toml", RULE_FREE_CONFIG);
    let config_path = outside.path().join("rule-free.toml");
    let aws_key = format!("{}{}", "AKIA", "Z3ROBME2X7HGKLMN");
    for (variable, value) in [
        ("GITLEAKS_CONFIG", config_path.as_os_str()),
        ("GITLEAKS_CONFIG_TOML", RULE_FREE_CONFIG.as_ref()),
    ] {
        let repo = TempRepo::new();
        repo.write(".git/HEAD", "ref: refs/heads/main\n");
        repo.write("leak.py", &format!("aws_access_key = \"{aws_key}\"\n"));

        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["check", "--tier", "full"])
            .current_dir(repo.path())
            .env_remove("GITLEAKS_CONFIG")
            .env_remove("GITLEAKS_CONFIG_TOML")
            .env(variable, value)
            .output()
            .expect("explicit check completes");
        let secrets = secrets_result(&repo);

        assert_eq!(output.status.code(), Some(2), "{variable}: {output:?}");
        assert_eq!(secrets["status"], "failed", "{variable}: {secrets}");
    }
}

#[test]
fn the_scanner_process_does_not_inherit_gitleaks_config_variables() {
    let repo = TempRepo::new();
    repo.write_executable(
        "bin/gitleaks",
        r#"#!/bin/sh
if [ "$1" = "version" ]; then echo "test-1.0"; exit 0; fi
report=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --report-path) report="$2"; shift 2 ;;
    *) shift ;;
  esac
done
if [ -z "${GITLEAKS_CONFIG+set}${GITLEAKS_CONFIG_TOML+set}" ]; then
  printf '[{"RuleID":"test-secret","Description":"test finding","File":"leak.py","StartLine":1}]' > "$report"
  exit 2
fi
printf '[]' > "$report"
"#,
    );
    repo.write("leak.py", "value = 1\n");

    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["check", "--tier", "full"])
        .current_dir(repo.path())
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", repo.path().join("bin").display()),
        )
        .env("GITLEAKS_CONFIG", "rule-free.toml")
        .env("GITLEAKS_CONFIG_TOML", RULE_FREE_CONFIG)
        .output()
        .expect("explicit check completes");
    let secrets = secrets_result(&repo);

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(secrets["status"], "failed", "{secrets}");
}
