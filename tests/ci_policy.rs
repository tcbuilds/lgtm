#[path = "common/mod.rs"]
mod common;

use std::fs::File;
use std::process::{Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::TempRepo;
use serde_json::{Value, json};

const WORKFLOW: &str = include_str!("../.github/workflows/lgtm.yml");
const TAG_WORKFLOW: &str = include_str!("../.github/workflows/tag-policy.yml");
const OUTCOME_EXPR: &str = "${{ steps.lgtm.outcome }}";
const EVIDENCE_PATH: &str = ".lgtm/evidence/evidence.jsonl";
const CHECKOUT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER_SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";
const START_MS: u64 = 1_000;
const END_MS: u64 = 2_000;

fn step_script(step_name: &str) -> String {
    let marker = format!("      - name: {step_name}\n");
    let (_, step) = WORKFLOW
        .split_once(&marker)
        .expect("workflow step should exist");
    let (_, body) = step
        .split_once("        run: |\n")
        .expect("workflow step should use a run block");

    // The block ends at the first non-blank line indented less than its body.
    body.lines()
        .take_while(|line| line.is_empty() || line.starts_with("          "))
        .map(|line| line.strip_prefix("          ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn enforcement_script(outcome: &str) -> String {
    step_script("Enforce unresolved MUST failures only").replace(OUTCOME_EXPR, outcome)
}

// Matches the flags GitHub uses for `shell: bash`.
fn strict_shell(repo: &TempRepo, script: &str) -> Command {
    let mut command = fixture_command(repo, "bash");
    command
        .args(["--noprofile", "--norc", "-eo", "pipefail", "-c", script])
        .stderr(Stdio::null());
    command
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

// The gate script needs GNU `timeout`, which the macOS release runner lacks.
#[cfg(target_os = "linux")]
#[test]
fn ci_gate_requires_every_job_and_both_shards_to_succeed() {
    let repo = TempRepo::new();
    let script = step_script("Require all CI jobs and both Linux shards to succeed");
    let passes = |needs: &Value| {
        run_bounded(strict_shell(&repo, &script).env("NEEDS", needs.to_string())).success()
    };
    let jobs = [
        "policy",
        "rust-quality",
        "linux-tests",
        "python-shell",
        "secret-scan",
        "jev-coverage",
        "sonarqube",
    ];
    let mut needs = json!({});
    for job in jobs {
        needs[job] = json!({"result": "success", "outputs": {}});
    }
    needs["linux-tests"]["outputs"] = json!({"shard_1": "success", "shard_2": "success"});
    assert!(passes(&needs), "all jobs and shards succeeded");

    for job in jobs {
        for result in ["failure", "cancelled", "skipped"] {
            let mut unsuccessful = needs.clone();
            unsuccessful[job]["result"] = json!(result);
            assert!(!passes(&unsuccessful), "{job} {result}");
        }
        let mut missing = needs.clone();
        missing.as_object_mut().expect("needs object").remove(job);
        assert!(!passes(&missing), "{job} missing");
    }
    for shard in ["shard_1", "shard_2"] {
        let mut missing = needs.clone();
        missing["linux-tests"]["outputs"]
            .as_object_mut()
            .expect("shard outputs")
            .remove(shard);
        assert!(!passes(&missing), "{shard} missing");
    }
}

#[test]
fn ci_gate_waits_for_every_job_even_after_failures() {
    let (_, job) = WORKFLOW
        .split_once("\n  ci-gate:\n")
        .expect("gate job should exist");
    let (job, _) = job
        .split_once("    steps:\n")
        .expect("gate job should have steps");
    let field = |prefix: &str| {
        job.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .expect("gate job field")
    };

    assert_eq!(
        field("    needs: "),
        "[policy, rust-quality, linux-tests, python-shell, secret-scan, jev-coverage, sonarqube]"
    );
    assert_eq!(
        field("    if: "),
        "always() && (github.event_name == 'pull_request' || (github.event_name == 'push' && github.ref == 'refs/heads/main'))"
    );
}

#[test]
fn sonarqube_waits_for_the_quality_gate_and_checks_every_finding() {
    let (_, job) = WORKFLOW
        .split_once("\n  sonarqube:\n")
        .expect("SonarQube job should exist");

    assert!(
        job.contains("args: -Dsonar.qualitygate.wait=true\n"),
        "{job}"
    );
    assert!(
        job.contains("run: node scripts/sonar-issues.cjs\n"),
        "{job}"
    );
    assert!(
        job.contains("if: ${{ !cancelled() && steps.scan.outcome != 'skipped' }}\n"),
        "{job}"
    );
    assert!(
        job.contains("github.event_name == 'pull_request' ||"),
        "{job}"
    );
    assert!(!job.contains("continue-on-error"), "{job}");
    let concurrency = concat!(
        "    concurrency:\n",
        "      group: sonarqube-${{ github.event.pull_request.number || 'main' }}\n",
        "      cancel-in-progress: false\n"
    );
    assert!(job.contains(concurrency), "{job}");
}

fn secret_scan_job() -> &'static str {
    let (_, job) = WORKFLOW
        .split_once("\n  secret-scan:\n")
        .expect("secret scan job should exist");
    job.split_once("\n  jev-coverage:\n")
        .expect("secret scan job should precede Jev coverage")
        .0
}

#[test]
fn secret_scan_runs_exact_commands_unconditionally_after_the_canary() {
    let job = secret_scan_job();
    let history = concat!(
        "          gitleaks git . --config .gitleaks.toml --redact --no-banner --no-color --verbose",
        r#" --log-opts="--full-history HEAD" 2>&1 | tee "$log""#
    );
    let files = "        run: gitleaks dir . --config .gitleaks.toml --redact --no-banner --no-color --verbose";
    let position = |wanted: &str| {
        job.lines()
            .position(|line| line == wanted)
            .unwrap_or_else(|| panic!("missing line {wanted:?} in {job}"))
    };
    let canary = position("      - name: Prove gitleaks detects a planted token");
    assert!(canary < position(history));
    assert!(canary < position(files));

    assert!(job.contains("\n          fetch-depth: 0\n"), "{job}");
    // `shell: bash` supplies pipefail, without which `tee` hides a failed scan.
    assert!(
        job.contains("Scan commit history for secrets\n        shell: bash\n"),
        "{job}"
    );
    assert!(!job.contains("continue-on-error"), "{job}");
    let step_condition = job
        .lines()
        .any(|line| line.starts_with("      - if:") || line.starts_with("        if:"));
    assert!(!step_condition, "{job}");
}

// Runs a workflow step with `gitleaks` replaced by a shell function, so no executable is written.
fn run_with_stub_gitleaks(repo: &TempRepo, step_name: &str, output: &str, status: &str) -> bool {
    let stub = r#"gitleaks() {
  printf '%s\n' "$*" > stub-args
  cat > stub-stdin
  printf '%s\n' "$STUB_OUTPUT"
  return "$STUB_STATUS"
}
"#;
    let script = format!("{stub}{}", step_script(step_name));
    run_bounded(
        strict_shell(repo, &script)
            .env("RUNNER_TEMP", repo.path())
            .env("STUB_OUTPUT", output)
            .env("STUB_STATUS", status),
    )
    .success()
}

#[test]
fn history_scan_passes_only_when_commits_were_read_without_errors() {
    let scanned = "5:00AM INF 314 commits scanned.\n5:00AM INF no leaks found";
    let git_error = format!("5:00AM ERR failed to scan\n{scanned}");
    for (name, output, status, expected) in [
        ("commits scanned", scanned, "0", true),
        ("zero commits", "5:00AM INF 0 commits scanned.", "0", false),
        ("error line", git_error.as_str(), "0", false),
        ("no summary", "5:00AM INF no leaks found", "0", false),
        ("failing scan", scanned, "1", false),
    ] {
        let repo = TempRepo::new();
        let passed =
            run_with_stub_gitleaks(&repo, "Scan commit history for secrets", output, status);
        assert_eq!(passed, expected, "{name}");
    }
}

// The canary needs GNU `sha256sum`, which the macOS release runner may lack.
#[cfg(target_os = "linux")]
#[test]
fn canary_passes_only_when_the_planted_token_is_reported() {
    for (status, expected) in [("3", true), ("0", false), ("1", false)] {
        let repo = TempRepo::new();
        let passed =
            run_with_stub_gitleaks(&repo, "Prove gitleaks detects a planted token", "", status);
        assert_eq!(passed, expected, "gitleaks exit status {status}");

        let args = repo.read("stub-args");
        assert!(args.starts_with("stdin --config .gitleaks.toml "), "{args}");
        assert!(args.trim_end().ends_with(" --exit-code 3"), "{args}");
        let planted = repo.read("stub-stdin");
        let body = planted
            .trim_end()
            .strip_prefix("ghp_")
            .expect("token prefix");
        assert_eq!(body.len(), 36);
        assert!(body.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }
}

#[test]
fn gitleaks_config_only_extends_the_default_rules() {
    let settings: Vec<_> = include_str!("../.gitleaks.toml")
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .collect();
    assert_eq!(settings, ["[extend]", "useDefault = true"]);
}

#[test]
fn shard_report_writes_an_output_only_for_a_successful_shard() {
    let script = step_script("Report successful Linux shard");
    for (shard, test, build, expected) in [
        ("1", "success", "success", Some("shard_1=success\n")),
        ("2", "success", "skipped", Some("shard_2=success\n")),
        ("1", "failure", "success", None),
        ("2", "failure", "skipped", None),
        ("1", "success", "failure", None),
        ("1", "success", "skipped", None),
    ] {
        let repo = TempRepo::new();
        repo.write("github-output", "");
        let status = run_bounded(
            strict_shell(&repo, &script)
                .env("SHARD", shard)
                .env("TEST_OUTCOME", test)
                .env("BUILD_OUTCOME", build)
                .env("GITHUB_OUTPUT", repo.path().join("github-output")),
        );
        let case = format!("shard {shard}, test {test}, build {build}");
        assert_eq!(status.success(), expected.is_some(), "{case}");
        assert_eq!(
            repo.read("github-output"),
            expected.unwrap_or_default(),
            "{case}"
        );
    }
}

#[test]
fn annotations_name_the_failed_rule_and_escape_evidence_text() {
    let repo = TempRepo::new();
    let message = "50% done\r\n::error title=spoof::injected";
    let record = json!({"results": [
        {"status": "failed", "severity": "error", "rule_id": "RULE:1,a", "message": message,
         "locations": [{"file": "src/a:b,c.rs", "line": 7}, {"file": "src/d.rs"},
                       {"file": "src/e.rs", "line": "3\n::error::injected"}]},
        {"status": "failed", "severity": "error", "rule_id": "RULE-2", "message": "unlocated",
         "locations": []},
        {"status": "failed", "severity": "warning", "rule_id": "RULE-3", "message": "advisory",
         "locations": []}
    ]});
    repo.write(EVIDENCE_PATH, &format!("{record}\n"));
    let output = File::create(repo.path().join("annotations")).expect("annotation output file");

    let script = step_script("Annotate failed MUST results");
    let status = run_bounded(
        fixture_command(&repo, "bash")
            .args(["-e", "-c", &script])
            .stdout(output),
    );

    assert!(status.success());
    let escaped = "50%25 done%0D%0A::error title=spoof::injected";
    assert_eq!(
        repo.read("annotations").lines().collect::<Vec<_>>(),
        [
            format!("::error file=src/a%3Ab%2Cc.rs,line=7,title=LGTM MUST RULE%3A1%2Ca::{escaped}"),
            format!("::error file=src/d.rs,line=1,title=LGTM MUST RULE%3A1%2Ca::{escaped}"),
            format!(
                "::error file=src/e.rs,line=3%0A%3A%3Aerror%3A%3Ainjected,title=LGTM MUST RULE%3A1%2Ca::{escaped}"
            ),
            "::error title=LGTM MUST RULE-2::unlocated".to_owned(),
        ]
    );
}

#[test]
fn tag_pushes_run_the_workflow_only_through_the_tag_policy_caller() {
    let (_, triggers) = WORKFLOW
        .split_once("\non:\n")
        .expect("workflow triggers should exist");
    let (triggers, _) = triggers
        .split_once("\nconcurrency:")
        .expect("triggers should precede concurrency");

    assert!(!triggers.contains("tags"), "{triggers}");
    assert!(triggers.contains("  workflow_call:\n"), "{triggers}");
    assert!(TAG_WORKFLOW.contains("on:\n  push:\n    tags:\n      - '**'\n"));
    assert!(TAG_WORKFLOW.contains("    uses: ./.github/workflows/lgtm.yml\n"));
}
