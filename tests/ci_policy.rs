#[path = "common/mod.rs"]
mod common;

use std::fs::File;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::TempRepo;
use serde_json::{Value, json};

const WORKFLOW: &str = include_str!("../.github/workflows/lgtm.yml");
const STEP_NAME: &str = "      - name: Enforce unresolved MUST failures only\n";
const OUTCOME_EXPR: &str = "${{ steps.lgtm.outcome }}";
const EVIDENCE_PATH: &str = ".lgtm/evidence/evidence.jsonl";
const CHECKOUT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";
const START_MS: u64 = 1_000;
const END_MS: u64 = 2_000;

fn enforcement_script(outcome: &str) -> String {
    let step_start = WORKFLOW
        .find(STEP_NAME)
        .expect("workflow enforcement step should exist");
    let step = &WORKFLOW[step_start + STEP_NAME.len()..];
    let run_start = "        run: |\n";
    let script_start = step
        .find(run_start)
        .expect("enforcement step should use a run block")
        + run_start.len();
    let body = &step[script_start..];
    let script_end = body
        .find("      - name:")
        .expect("enforcement step should end at the next named step");

    body[..script_end]
        .lines()
        .map(|line| line.strip_prefix("          ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
        .replace(OUTCOME_EXPR, outcome)
}

fn enforcement_succeeds(outcome: &str, evidence: Option<&str>) -> bool {
    let repo = TempRepo::new();
    if let Some(evidence) = evidence {
        repo.write(EVIDENCE_PATH, evidence);
    }
    repo.write("lgtm-check.log", "LGTM summary failed=1\n");

    let script = enforcement_script(outcome);
    assert!(!script.contains(OUTCOME_EXPR));
    run_bounded(
        fixture_command(&repo, "bash")
            .args(["-c", &script])
            .env("GITHUB_SHA", CHECKOUT_SHA)
            .env("START_MS", START_MS.to_string())
            .env("END_MS", END_MS.to_string())
            .stderr(Stdio::null()),
    )
    .success()
}

fn fixture_command(repo: &TempRepo, program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env(
            "PATH",
            std::env::var_os("PATH").expect("test PATH must exist"),
        )
        .env("HOME", repo.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(repo.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    command
}

fn run_bounded(command: &mut Command) -> ExitStatus {
    let mut child = command.spawn().expect("fixture command should start");
    let deadline = Instant::now() + Duration::from_secs(5);

    loop {
        if let Some(status) = child.try_wait().expect("child status should be readable") {
            return status;
        }
        if Instant::now() >= deadline {
            // Timeout already fails the test; cleanup is best effort if the child just exited.
            let _ = child.kill();
            let _ = child.wait();
            panic!("fixture command exceeded its five-second timeout: {command:?}");
        }
        // This poll supervises a bounded subprocess, not application timing.
        thread::sleep(Duration::from_millis(10));
    }
}

fn complete_evidence() -> Value {
    let mut commands = Vec::new();
    let mut results = Vec::new();
    for (workspace, cwd, argv) in [
        ("rust", ".", vec!["cargo", "test"]),
        ("rust", ".", vec!["cargo", "build"]),
        (
            "examples-python-service",
            "examples/python-service",
            vec!["pytest"],
        ),
    ] {
        let command = argv.join(" ");
        commands.push(json!({
            "workspace_id": workspace, "cwd": cwd, "argv": argv,
            "command": command, "duration_ms": 1, "exit_code": 0
        }));
        results.push(json!({
            "status": "passed", "severity": "error", "rule_id": "required-repository-commands",
            "message": format!("Required repository command `{command}` passed."),
            "locations": [], "evidence": {"check": "command.required"}
        }));
    }
    json!({
        "task_id": "ci", "agent": "claude-code", "profile": "default",
        "platform": "linux", "containment_version": "test", "overrides": [], "waivers": [],
        "rules": {"passed": 3, "failed": 0, "warning": 0, "skipped": 0,
                  "not_applicable": 0, "unverified": 0, "overridden": 0, "waived": 0},
        "commit": CHECKOUT_SHA,
        "tier": "full",
        "started_at_ms": START_MS,
        "finished_at_ms": END_MS,
        "commands": commands,
        "results": results
    })
}

fn record_succeeds(record: &Value) -> bool {
    enforcement_succeeds("success", Some(&format!("{record}\n")))
}

#[test]
fn enforcement_distinguishes_advisory_findings_from_unresolved_errors() {
    let cases = [
        ("failed", "warning", true),
        ("unverified", "error", true),
        ("passed", "error", true),
        ("failed", "error", false),
        ("broken", "error", false),
    ];
    for (status, severity, expected) in cases {
        let mut record = complete_evidence();
        record["results"]
            .as_array_mut()
            .expect("result list")
            .push(json!({
                "status": status, "severity": severity, "rule_id": "RULE-1", "message": "review",
                "locations": [], "evidence": {"check": "review"}
            }));
        assert_eq!(
            record_succeeds(&record),
            expected,
            "{status} {severity} finding"
        );
    }
}

#[test]
fn enforcement_rejects_unsuccessful_checks_and_missing_or_malformed_records() {
    let schema = serde_json::from_str(include_str!("../schemas/evidence.schema.json"))
        .expect("parse evidence schema");
    let validator = jsonschema::validator_for(&schema).expect("compile evidence schema");
    assert!(validator.is_valid(&complete_evidence()));
    let valid = format!("{}\n", complete_evidence());
    assert!(!enforcement_succeeds("failure", Some(&valid)));

    let mut failed = complete_evidence();
    failed["results"][0]["status"] = json!("failed");
    assert!(enforcement_succeeds(
        "success",
        Some(&format!("{failed}\n{valid}"))
    ));
    let multiple_objects = format!("{failed} {valid}");
    for (name, evidence) in [
        ("missing", None),
        ("empty", Some("")),
        ("invalid JSON", Some("{not-json}\n")),
        (
            "two objects on the final line",
            Some(multiple_objects.as_str()),
        ),
    ] {
        assert!(!enforcement_succeeds("success", evidence), "{name}");
    }
}

#[test]
fn enforcement_requires_the_expected_commit_tier_and_attempt_window() {
    let mut missing_commit = complete_evidence();
    missing_commit
        .as_object_mut()
        .expect("evidence object")
        .remove("commit");
    assert!(!record_succeeds(&missing_commit), "missing commit");

    for (name, field, invalid) in [
        ("wrong commit", "commit", json!(OTHER_SHA)),
        ("wrong tier", "tier", json!("targeted")),
        ("stale start", "started_at_ms", json!(START_MS - 1)),
        ("late finish", "finished_at_ms", json!(END_MS + 1)),
        ("reversed timestamps", "finished_at_ms", json!(START_MS - 1)),
    ] {
        let mut record = complete_evidence();
        record[field] = invalid;
        assert!(!record_succeeds(&record), "{name}");
    }
}

#[test]
fn enforcement_requires_exact_command_identities_and_zero_exit_codes() {
    let mut record = complete_evidence();
    record["commands"]
        .as_array_mut()
        .expect("command list")
        .remove(1);
    assert!(!record_succeeds(&record), "missing command");
    let mut record = complete_evidence();
    record["commands"][1] = record["commands"][0].clone();
    assert!(
        !record_succeeds(&record),
        "duplicate command with the expected total count"
    );

    for (field, invalid) in [
        ("workspace_id", json!("rust")),
        ("cwd", json!(".")),
        ("argv", json!(["pytest", "-q"])),
        ("exit_code", json!(1)),
    ] {
        let mut record = complete_evidence();
        record["commands"][2][field] = invalid;
        assert!(!record_succeeds(&record), "wrong {field}");
    }
}

#[test]
fn enforcement_requires_passing_results_for_all_required_commands() {
    let mut missing = complete_evidence();
    missing["results"]
        .as_array_mut()
        .expect("result list")
        .remove(0);
    assert!(!record_succeeds(&missing), "missing required result");

    let mut unverified = complete_evidence();
    unverified["results"][0]["status"] = json!("unverified");
    assert!(!record_succeeds(&unverified), "unverified required result");

    let mut duplicate = complete_evidence();
    duplicate["results"][2] = duplicate["results"][0].clone();
    assert!(!record_succeeds(&duplicate), "duplicate command result");

    for message in [
        Value::Null,
        json!("Required repository command `other` passed."),
    ] {
        let mut record = complete_evidence();
        record["results"][2]["message"] = message;
        assert!(
            !record_succeeds(&record),
            "wrong or missing result identity"
        );
    }

    let mut wrong_check = complete_evidence();
    wrong_check["results"][0]["evidence"]["check"] = json!("command.coverage");
    assert!(!record_succeeds(&wrong_check), "wrong check identity");
}

// Git 2.56 can detach automatic maintenance even for an empty fixture commit.
const FIXTURE_COMMIT: &[&str] = &[
    "git",
    "-c",
    "user.name=LGTM tests",
    "-c",
    "user.email=lgtm-test@example.invalid",
    "-c",
    "maintenance.auto=false",
    "commit",
    "--allow-empty",
    "-qm",
    "CI policy fixture",
];

fn commit_fixture(repo: &TempRepo) -> String {
    let mut init = fixture_command(repo, "git");
    init.args(["init", "-q", "--template=", "--object-format=sha1"]);
    assert!(run_bounded(&mut init).success(), "init fixture repository");

    let mut commit = fixture_command(repo, FIXTURE_COMMIT[0]);
    commit.args(&FIXTURE_COMMIT[1..]);
    assert!(run_bounded(&mut commit).success(), "commit fixture HEAD");

    fixture_head(repo)
}

fn fixture_head(repo: &TempRepo) -> String {
    let path = ".git/test-head";
    let output = File::create(repo.path().join(path)).expect("HEAD output file should be writable");
    let mut head = fixture_command(repo, "git");
    head.args(["rev-parse", "HEAD"]).stdout(output);
    assert!(run_bounded(&mut head).success(), "resolve fixture HEAD");
    repo.read(path).trim().to_owned()
}

#[test]
fn check_binds_ci_evidence_to_git_head_and_leaves_local_commit_null() {
    let repo = TempRepo::new();
    let head = commit_fixture(&repo);
    assert_eq!(head.len(), 40);
    assert_ne!(head, OTHER_SHA);

    for (github_actions, commit) in [(None, Value::Null), (Some("true"), json!(head))] {
        let mut command = fixture_command(&repo, env!("CARGO_BIN_EXE_lgtm"));
        command
            .args(["check", "--tier", "full"])
            .env("GITHUB_SHA", OTHER_SHA);
        if let Some(value) = github_actions {
            command.env("GITHUB_ACTIONS", value);
        }
        assert!(
            run_bounded(&mut command).success(),
            "GITHUB_ACTIONS={github_actions:?}"
        );
        let evidence = repo.read(EVIDENCE_PATH);
        let last = evidence.lines().last().expect("check should emit evidence");
        let record: Value = serde_json::from_str(last).expect("check evidence should be JSON");
        assert_eq!(
            record.get("commit"),
            Some(&commit),
            "GITHUB_ACTIONS={github_actions:?}"
        );
        std::fs::remove_file(repo.path().join(EVIDENCE_PATH))
            .expect("remove evidence between checks");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn full_check_passes_fixture_commits_without_leaving_git_descendants() {
    let repo = TempRepo::new();
    let initial = commit_fixture(&repo);
    let argv = json!(FIXTURE_COMMIT);
    repo.write(
        ".lgtm/config.json",
        &json!({
            "version": "2",
            "profile": "default",
            "workspaces": [{
                "id": "tests", "language": "rust", "root": ".",
                "commands": [{
                    "argv": argv, "cwd": ".", "timeout_seconds": 4, "tier": "full",
                    "purpose": "test", "source": "fixture", "confidence": "high"
                }],
                "coverage": []
            }],
            "disabled_rules": [],
            "severity_overrides": {}
        })
        .to_string(),
    );
    let status = run_bounded(
        fixture_command(&repo, env!("CARGO_BIN_EXE_lgtm")).args(["check", "--tier", "full"]),
    );
    let evidence = repo.read(EVIDENCE_PATH);
    let record: Value = serde_json::from_str(evidence.lines().last().expect("evidence record"))
        .expect("check evidence should be JSON");
    let commands = record["commands"].as_array().expect("command list");
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["argv"], argv);
    let result = record["results"]
        .as_array()
        .expect("result list")
        .iter()
        .find(|result| result["evidence"]["check"] == "command.required")
        .expect("required command result");
    assert_eq!(commands[0]["exit_code"], 0, "{result}");
    assert_eq!(result["status"], "passed", "{result}");
    assert_eq!(status.code(), Some(0));
    assert_ne!(fixture_head(&repo), initial);
}
