//! Integration tests for `lgtm hook post-tool-use`.
//!
//! Each test runs the compiled binary end to end: it pipes a PostToolUse hook
//! payload to stdin and asserts on the exit code, stdout advisory context, and
//! the evidence JSONL written under the resolved repo root. The planted-secret
//! test exercises the real gitleaks binary, so it is skipped (not failed) when
//! gitleaks is not installed — a missing tool must never wedge the suite, the
//! same contract the hook itself honors.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

mod common;
use common::TempRepo;

/// Run `lgtm hook post-tool-use`, piping `stdin`, returning exit code, stdout,
/// and stderr.
fn run_hook(stdin: &str) -> (i32, String, String) {
    run_hook_in(Path::new("."), None, stdin)
}

/// [`run_hook`] from a chosen working directory, which is where the secret scan
/// looks for repository scanner configuration. `path` replaces `PATH`.
fn run_hook_in(directory: &Path, path: Option<&Path>, stdin: &str) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let mut child = command
        .args(["hook", "post-tool-use"])
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("lgtm binary should spawn");
    child
        .stdin
        .take()
        .expect("stdin should be piped")
        .write_all(stdin.as_bytes())
        .expect("writing stdin should succeed");
    let output = child.wait_with_output().expect("process should complete");
    let code = output
        .status
        .code()
        .expect("process should exit with a code, not a signal");
    let stdout = String::from_utf8(output.stdout).expect("stdout should be valid UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("stderr should be valid UTF-8");
    (code, stdout, stderr)
}

/// True when a `gitleaks` binary is on PATH. The planted-secret test needs the
/// real tool; when it is absent the test is skipped so the suite still passes on
/// a bare machine, matching the hook's own missing-tool contract.
fn gitleaks_available() -> bool {
    Command::new("gitleaks")
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// The single evidence-ledger path relative to a repo root.
const LEDGER: &str = ".lgtm/evidence/current-task.results.jsonl";

#[test]
fn planted_secret_emits_nonblocking_feedback_naming_the_rule() {
    if !gitleaks_available() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let repo = TempRepo::new();
    // A realistic AWS access-key id plus a generic high-entropy key. The
    // EXAMPLE-suffixed AWS key gitleaks allowlists is deliberately avoided so the
    // scan actually flags the file. The AWS key prefix is assembled at runtime
    // from fragments so this test's own source never carries a literal
    // `AKIA...`-shaped token that lgtm's own secret scan (or gitleaks over this
    // repo) would flag.
    let aws_key = format!("{}{}", "AKIA", "Z3ROBME2X7HGKLMN");
    let generic_key = format!("{}{}", "a8f5f167f44f4964", "e6c998dee827110c");
    let leak_contents =
        format!("aws_access_key = \"{aws_key}\"\ngeneric = \"api_key = '{generic_key}'\"\n");
    repo.write("leak.py", &leak_contents);
    let leak_path = repo.path().join("leak.py");

    let stdin = json!({
        "session_id": "sess-block",
        "hook_event_name": "PostToolUse",
        "cwd": repo.path().to_string_lossy(),
        "tool_name": "Write",
        "tool_input": { "file_path": leak_path.to_string_lossy() },
        "tool_response": {},
    })
    .to_string();

    let (code, stdout, _stderr) = run_hook(&stdin);
    assert_eq!(code, 0, "post-tool-use must always exit 0");

    let feedback: Value =
        serde_json::from_str(stdout.trim()).expect("a finding must emit JSON feedback");
    assert!(
        feedback.get("decision").is_none(),
        "feedback must not veto a tool"
    );
    assert_eq!(
        feedback["hookSpecificOutput"]["hookEventName"],
        "PostToolUse"
    );
    let reason = feedback["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("feedback context must be a string");
    assert!(
        reason.contains("no-committed-secrets"),
        "feedback must name the rule: {reason}"
    );
    assert!(
        reason.to_lowercase().contains("rotate"),
        "feedback must carry remediation: {reason}"
    );
    assert!(
        reason.starts_with("PostToolUse feedback: the tool already ran;"),
        "feedback must disclose that side effects already occurred: {reason}"
    );
    assert!(
        !stdout.contains(&aws_key),
        "feedback must redact the credential"
    );
    assert!(
        !stdout.contains(&generic_key),
        "feedback must redact the generic key"
    );

    let ledger = repo.read(LEDGER);
    let record: Value = serde_json::from_str(ledger.lines().next().expect("a record was written"))
        .expect("evidence record must be valid JSON");
    assert_eq!(record["session_id"], json!("sess-block"));
    assert_eq!(record["result"]["status"], json!("failed"));
    assert_eq!(record["result"]["rule_id"], json!("no-committed-secrets"));
}

/// Run the hook from inside a fresh repository holding `config` and a planted
/// key, returning the recorded secret-scan result. `path` replaces `PATH`.
fn scan_planted_key(config: &str, path: Option<&Path>) -> Value {
    let repo = TempRepo::new();
    let root = std::fs::canonicalize(repo.path()).expect("canonical repo");
    repo.write(".gitleaks.toml", config);
    let aws_key = format!("{}{}", "AKIA", "Z3ROBME2X7HGKLMN");
    repo.write("leak.py", &format!("aws_access_key = \"{aws_key}\"\n"));
    let stdin = json!({
        "session_id": "sess-config",
        "hook_event_name": "PostToolUse",
        "cwd": root.to_string_lossy(),
        "tool_name": "Write",
        "tool_input": { "file_path": root.join("leak.py").to_string_lossy() },
    })
    .to_string();

    let (code, _stdout, _stderr) = run_hook_in(&root, path, &stdin);
    assert_eq!(code, 0, "post-tool-use must always exit 0");

    let ledger = repo.read(LEDGER);
    let record: Value = serde_json::from_str(ledger.lines().next().expect("a record was written"))
        .expect("evidence record must be valid JSON");
    assert_eq!(record["result"]["rule_id"], json!("no-committed-secrets"));
    record["result"].clone()
}

const RULE_FREE_CONFIG: &str = "[allowlist]\npaths = ['''fixtures/''']\n";

#[test]
fn rule_free_gitleaks_config_never_records_a_pass() {
    if !gitleaks_available() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let result = scan_planted_key(RULE_FREE_CONFIG, None);
    assert_eq!(result["status"], json!("unverified"));
    assert!(
        result["message"]
            .as_str()
            .is_some_and(|text| text.contains(".gitleaks.toml loads no detection rules"))
    );
    assert!(
        result["remediation"]
            .as_str()
            .is_some_and(|text| text.contains("useDefault = true"))
    );
}

#[test]
fn gitleaks_config_with_rules_still_fails_on_a_planted_secret() {
    if !gitleaks_available() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let result = scan_planted_key("[extend]\nuseDefault = true\n", None);
    assert_eq!(result["status"], json!("failed"));
}

#[test]
fn missing_binary_is_reported_before_a_rule_free_config() {
    let empty = TempRepo::new();
    let result = scan_planted_key(RULE_FREE_CONFIG, Some(empty.path()));
    assert_eq!(result["status"], json!("unverified"));
    assert!(
        result["message"]
            .as_str()
            .is_some_and(|text| text.contains("gitleaks binary not found"))
    );
}

#[test]
fn clean_file_exits_zero_silently_and_records_pass() {
    if !gitleaks_available() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let repo = TempRepo::new();
    repo.write("ok.py", "def add(a, b):\n    return a + b\n");
    let clean_path = repo.path().join("ok.py");

    let stdin = json!({
        "session_id": "sess-clean",
        "hook_event_name": "PostToolUse",
        "cwd": repo.path().to_string_lossy(),
        "tool_name": "Edit",
        "tool_input": { "file_path": clean_path.to_string_lossy() },
    })
    .to_string();

    let (code, stdout, _stderr) = run_hook(&stdin);
    assert_eq!(code, 0, "a clean scan must exit 0");
    assert!(
        stdout.trim().is_empty(),
        "a clean scan must emit no decision on stdout"
    );

    let ledger = repo.read(LEDGER);
    let record: Value = serde_json::from_str(ledger.lines().next().expect("a record was written"))
        .expect("evidence record must be valid JSON");
    assert_eq!(record["result"]["status"], json!("passed"));
}

#[test]
fn cfg_test_only_unwrap_is_review_feedback_and_persists_warning_evidence() {
    let repo = TempRepo::new();
    repo.write(
        "lib.rs",
        "#[cfg(test)]\nmod tests {\n    #[test]\n    fn unwrap_is_review_only() {\n        let _ = input.unwrap();\n    }\n}\n",
    );
    let path = repo.path().join("lib.rs");
    let stdin = json!({
        "session_id": "sess-review",
        "hook_event_name": "PostToolUse",
        "cwd": repo.path().to_string_lossy(),
        "tool_name": "Write",
        "tool_input": { "file_path": path.to_string_lossy() },
    })
    .to_string();

    let (code, stdout, stderr) = run_hook(&stdin);
    assert_eq!(code, 0, "review-only findings must exit successfully");
    assert!(
        stdout.trim().is_empty(),
        "review-only findings must not block"
    );
    assert!(
        stderr.contains("review failed: entity=rust-no-unwrap-expect"),
        "review rule must be named on stderr: {stderr}"
    );
    assert!(
        stderr.contains("PostToolUse review feedback:"),
        "review feedback must use the diagnostic channel: {stderr}"
    );
    assert!(
        stderr.contains(
            "Rust production paths should use typed error handling instead of unwrap/expect"
        ),
        "review feedback must include the finding message: {stderr}"
    );
    assert!(
        stderr.contains("Remediation: Fix the finding, then rerun the native language check."),
        "review feedback must remain actionable: {stderr}"
    );

    let record = repo
        .read(LEDGER)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("evidence record is JSON"))
        .find(|record| record["result"]["rule_id"] == json!("rust-no-unwrap-expect"))
        .expect("Rust review evidence record");
    assert_eq!(record["result"]["status"], json!("failed"));
    assert_eq!(record["result"]["severity"], json!("warning"));
}

#[test]
fn non_edit_tool_is_ignored_without_evidence() {
    let repo = TempRepo::new();
    let stdin = json!({
        "session_id": "sess-read",
        "hook_event_name": "PostToolUse",
        "cwd": repo.path().to_string_lossy(),
        "tool_name": "Read",
        "tool_input": { "file_path": "/etc/hostname" },
    })
    .to_string();

    let (code, stdout, _stderr) = run_hook(&stdin);
    assert_eq!(code, 0, "an ignored tool must exit 0");
    assert!(
        stdout.trim().is_empty(),
        "an ignored tool must emit nothing"
    );
    assert!(
        !repo.exists(LEDGER),
        "an ignored tool must not write evidence"
    );
}

#[test]
fn malformed_stdin_exits_zero_with_diagnostic() {
    let (code, stdout, stderr) = run_hook("{ definitely not json");
    assert_eq!(code, 0, "malformed stdin must exit 0 and never block");
    assert!(
        stdout.trim().is_empty(),
        "malformed stdin must emit nothing"
    );
    assert!(
        stderr.contains("parse failed: entity=stdin"),
        "malformed stdin must be diagnosed in the standard shape: {stderr}"
    );
}
