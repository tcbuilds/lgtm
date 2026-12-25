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

/// [`run_hook`] from a chosen working directory. The secret scan takes its
/// repository scanner configuration from the payload's `cwd`, not from this
/// directory. `path` replaces `PATH`.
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

/// Repository-root `.gitleaks.toml` and `.gitleaksignore` discovery through the
/// real hook binary (issues #87 and #118).
#[cfg(unix)]
mod repository_config {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    use super::{LEDGER, TempRepo, gitleaks_available};

    const HOOK_TIMEOUT: Duration = Duration::from_secs(20);
    const SENTINEL: &str = "LGTMFAKESENTINEL_DO_NOT_ECHO";

    // Declares no rules of its own, so it is accepted only for extending.
    const ROOT_CONFIG: &str = "[extend]\nuseDefault = true\n# ROOT_CONFIG\n";
    const WORKSPACE_CONFIG: &str = r#"{"version":"2","profile":"default","workspaces":[],"disabled_rules":[],"severity_overrides":{}}"#;

    // Records the working directory and arguments of each `detect`, and reports
    // a finding only when handed the repository root's config.
    const FAKE_GITLEAKS: &str = r#"#!/bin/sh
[ "$1" = version ] && { echo test-1.0; exit 0; }
{ pwd -P; printf '%s\n' "$@"; } >> "$0.log"
report=''; source=''; config=''
while [ "$#" -gt 0 ]; do
  case "$1" in
    --report-path) report=$2 ;;
    --source) source=$2 ;;
    --config) config=$2 ;;
  esac
  shift
done
echo LGTMFAKESENTINEL_DO_NOT_ECHO
echo LGTMFAKESENTINEL_DO_NOT_ECHO >&2
if [ -n "$config" ] && grep -q ROOT_CONFIG "$config"; then
  printf '[{"RuleID":"marker","Description":"test finding","File":"%s","StartLine":1,"Secret":"LGTMFAKESENTINEL_DO_NOT_ECHO","Match":"LGTMFAKESENTINEL_DO_NOT_ECHO"}]' "$source" > "$report"
  exit 2
fi
printf '[]' > "$report"
"#;

    struct Fixture {
        repo: TempRepo,
        tools: TempRepo,
    }

    impl Fixture {
        fn new() -> Self {
            let repo = TempRepo::new();
            repo.write(".git/HEAD", "ref: refs/heads/main\n");
            repo.write("sub/c.txt", "LGTMFAKEMARKER_1\n");
            repo.write("nested/keep", "");
            let tools = TempRepo::new();
            tools.write_executable("fake-gitleaks/gitleaks", FAKE_GITLEAKS);
            tools.write("decoy/.gitleaks.toml", "# DECOY\n");
            tools.write("decoy/.gitleaksignore", "sub/c.txt:marker:1\n");
            Self { repo, tools }
        }

        fn root(&self) -> PathBuf {
            self.repo.path().canonicalize().expect("canonical root")
        }

        /// Run the hook from an unrelated directory holding decoy files.
        fn hook(&self, payload_cwd: &Path, file: &Path) -> Output {
            let path = format!(
                "{}:/usr/bin:/bin",
                self.tools.path().join("fake-gitleaks").display()
            );
            run_bounded(&self.tools.path().join("decoy"), &path, payload_cwd, file)
        }

        /// Working directory and arguments of the scans since the last call.
        fn invocations(&self) -> Vec<String> {
            let log = self.tools.path().join("fake-gitleaks/gitleaks.log");
            let lines = std::fs::read_to_string(&log).unwrap_or_default();
            let _ = std::fs::remove_file(log);
            lines.lines().map(str::to_string).collect()
        }

        /// The secret-scan record written since the last call, and the ledger.
        fn secret_record(&self) -> (Value, String) {
            self.secret_record_in("")
        }

        /// The same for a hook whose root is `directory` inside the repository.
        fn secret_record_in(&self, directory: &str) -> (Value, String) {
            let path = self.repo.path().join(directory).join(LEDGER);
            let ledger = std::fs::read_to_string(&path).expect("ledger written");
            std::fs::remove_file(path).expect("ledger reset");
            let record = ledger
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).expect("record is JSON"))
                .find(|record| record["result"]["rule_id"] == json!("no-committed-secrets"))
                .expect("a secret-scan record");
            (record["result"].clone(), ledger)
        }
    }

    fn run_bounded(process_dir: &Path, path: &str, payload_cwd: &Path, file: &Path) -> Output {
        let stdin = json!({
            "session_id": "sess-root",
            "hook_event_name": "PostToolUse",
            "cwd": payload_cwd,
            "tool_name": "Write",
            "tool_input": { "file_path": file },
        })
        .to_string();
        let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["hook", "post-tool-use"])
            .current_dir(process_dir)
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("lgtm binary should spawn");
        child
            .stdin
            .take()
            .expect("stdin is piped")
            .write_all(stdin.as_bytes())
            .expect("payload written");
        let deadline = Instant::now() + HOOK_TIMEOUT;
        while child.try_wait().expect("hook status").is_none() {
            if Instant::now() >= deadline {
                child.kill().expect("stalled hook killed");
                child.wait().expect("stalled hook reaped");
                panic!("hook exceeded {HOOK_TIMEOUT:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().expect("hook output");
        assert_eq!(output.status.code(), Some(0), "post-tool-use exits 0");
        output
    }

    fn value_of<'a>(arguments: &'a [String], flag: &str) -> Option<&'a str> {
        let index = arguments.iter().position(|argument| argument == flag)?;
        arguments.get(index + 1).map(String::as_str)
    }

    #[test]
    fn root_and_nested_payloads_use_the_same_repository_files() {
        let fixture = Fixture::new();
        fixture.repo.write(".gitleaks.toml", ROOT_CONFIG);
        fixture.repo.write(".gitleaksignore", "");
        let root = fixture.root();
        let file = root.join("sub/c.txt");

        for payload_cwd in [root.clone(), root.join("nested")] {
            let output = fixture.hook(&payload_cwd, &file);
            let arguments = fixture.invocations();
            let (result, ledger) = fixture.secret_record();
            let label = payload_cwd.display();

            assert_eq!(arguments[0], root.to_str().expect("utf-8"), "{label}");
            assert_eq!(value_of(&arguments, "--source"), Some("sub/c.txt"));
            assert_eq!(
                value_of(&arguments, "--config"),
                root.join(".gitleaks.toml").to_str(),
                "{label}"
            );
            assert_eq!(
                value_of(&arguments, "--gitleaks-ignore-path"),
                root.join(".gitleaksignore").to_str(),
                "{label}"
            );
            assert!(arguments.iter().any(|argument| argument == "--redact"));
            assert_eq!(result["status"], json!("failed"), "{label}");
            assert_eq!(result["locations"][0]["file"], json!(file), "{label}");
            for text in [
                String::from_utf8_lossy(&output.stdout).into_owned(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
                ledger,
            ] {
                assert!(!text.contains(SENTINEL), "{label}: {text}");
            }
        }
    }

    #[test]
    fn unusable_root_config_is_unverified_without_scanning() {
        type Arrange = fn(&Path) -> bool;
        let cases: [(&str, Arrange); 6] = [
            ("empty", |config| std::fs::write(config, "").is_ok()),
            ("title only", |config| {
                std::fs::write(config, "title = 'ROOT_CONFIG'\n").is_ok()
            }),
            ("misspelled rules table", |config| {
                std::fs::write(config, "# ROOT_CONFIG\n[[rule]]\nid = 'a'\n").is_ok()
            }),
            ("directory", |config| std::fs::create_dir(config).is_ok()),
            ("fifo", |config| {
                Command::new("mkfifo")
                    .arg(config)
                    .status()
                    .is_ok_and(|status| status.success())
            }),
            ("unreadable", |config| {
                std::fs::write(config, "# ROOT_CONFIG\n").expect("config written");
                std::fs::set_permissions(config, std::fs::Permissions::from_mode(0o000))
                    .expect("mode set");
                true
            }),
        ];
        for (label, arrange) in cases {
            let fixture = Fixture::new();
            let root = fixture.root();
            let config = root.join(".gitleaks.toml");
            assert!(arrange(&config), "{label}: fixture");
            if label == "unreadable" && std::fs::File::open(&config).is_ok() {
                eprintln!("skipping unreadable case: this user can read any file");
                continue;
            }
            for payload_cwd in [root.clone(), root.join("nested")] {
                let output = fixture.hook(&payload_cwd, &root.join("sub/c.txt"));
                let (result, _) = fixture.secret_record();

                assert_eq!(result["status"], json!("unverified"), "{label}");
                assert!(
                    result["message"]
                        .as_str()
                        .is_some_and(|message| message.contains(".gitleaks.toml")),
                    "{label}: {result}"
                );
                assert!(fixture.invocations().is_empty(), "{label}: detect ran");
                assert!(!String::from_utf8_lossy(&output.stdout).contains("passed"));
            }
        }
    }

    #[test]
    fn unreadable_edited_file_is_unverified_without_scanning() {
        let fixture = Fixture::new();
        fixture.repo.write(".gitleaks.toml", ROOT_CONFIG);
        let file = fixture.root().join("sub/c.txt");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).expect("mode set");
        if std::fs::File::open(&file).is_ok() {
            eprintln!("skipping unreadable case: this user can read any file");
            return;
        }

        fixture.hook(&fixture.root(), &file);
        let (result, _) = fixture.secret_record();

        assert_eq!(result["status"], json!("unverified"), "{result}");
        assert!(fixture.invocations().is_empty(), "detect ran");
    }

    #[test]
    fn nested_workspace_inherits_the_git_root_config_unless_it_is_a_repository() {
        for (marker, contents, status, source) in [
            (
                ".lgtm/config.json",
                WORKSPACE_CONFIG,
                "failed",
                "nested/n.txt",
            ),
            (".git/HEAD", "ref: refs/heads/main\n", "passed", "n.txt"),
        ] {
            let fixture = Fixture::new();
            fixture.repo.write(".gitleaks.toml", ROOT_CONFIG);
            fixture.repo.write(&format!("nested/{marker}"), contents);
            fixture.repo.write("nested/n.txt", "LGTMFAKEMARKER_1\n");
            let root = fixture.root();
            let path = format!(
                "{}:/usr/bin:/bin",
                fixture.tools.path().join("fake-gitleaks").display()
            );

            run_bounded(
                &root,
                &path,
                &root.join("nested"),
                &root.join("nested/n.txt"),
            );
            let arguments = fixture.invocations();
            let (result, _) = fixture.secret_record_in("nested");

            assert_eq!(result["status"], json!(status), "{marker}: {result}");
            assert_eq!(value_of(&arguments, "--source"), Some(source), "{marker}");
            let config = root.join(".gitleaks.toml");
            let expected = (status == "failed").then(|| config.to_str()).flatten();
            assert_eq!(value_of(&arguments, "--config"), expected, "{marker}");
        }
    }

    #[test]
    fn path_outside_the_root_is_not_scanned_with_its_config() {
        let fixture = Fixture::new();
        fixture.repo.write(".gitleaks.toml", ROOT_CONFIG);
        let outside = fixture.tools.path().join("decoy/outside.txt");
        std::fs::write(&outside, "LGTMFAKEMARKER_1\n").expect("outside file");

        fixture.hook(&fixture.root(), &outside);
        let (result, _) = fixture.secret_record();

        assert_eq!(result["status"], json!("unverified"));
        assert!(
            result["message"]
                .as_str()
                .is_some_and(|message| message.contains("outside the repository"))
        );
        assert!(fixture.invocations().is_empty(), "detect ran");
    }

    #[test]
    fn real_gitleaks_honors_root_files_and_never_passes_an_unscanned_file() {
        if !gitleaks_available() {
            eprintln!("skipping: gitleaks not installed");
            return;
        }
        let fixture = Fixture::new();
        fixture.repo.write(
            ".gitleaks.toml",
            "[[rules]]\nid = \"marker\"\nregex = '''LGTMFAKEMARKER_[0-9]+'''\n\n[allowlist]\npaths = ['''^state/''']\n",
        );
        fixture
            .repo
            .write(".gitleaksignore", "sub/c.txt:marker:1\n");
        fixture.repo.write("state/s.txt", "LGTMFAKEMARKER_1\n");
        fixture.repo.write("sub/d.txt", "LGTMFAKEMARKER_1\n");
        let root = fixture.root();
        let nested = root.join("nested");
        let path = std::env::var("PATH").expect("PATH is set");

        for (file, status) in [
            ("state/s.txt", "passed"),
            ("sub/c.txt", "passed"),
            ("sub/d.txt", "failed"),
        ] {
            run_bounded(&nested, &path, &nested, &root.join(file));
            let (result, _) = fixture.secret_record();

            assert_eq!(result["status"], json!(status), "{file}: {result}");
        }

        // A nested workspace root still gets the Git root's custom rule.
        fixture
            .repo
            .write("nested/.lgtm/config.json", WORKSPACE_CONFIG);
        fixture.repo.write("nested/n.txt", "LGTMFAKEMARKER_1\n");
        run_bounded(&root, &path, &nested, &nested.join("n.txt"));
        let (result, _) = fixture.secret_record_in("nested");
        assert_eq!(result["status"], json!("failed"), "workspace: {result}");

        let unreadable = root.join("sub/d.txt");
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000))
            .expect("mode set");
        if std::fs::File::open(&unreadable).is_err() {
            run_bounded(&root, &path, &root, &unreadable);
            let (result, _) = fixture.secret_record();
            assert_eq!(result["status"], json!("unverified"), "{result}");
        }

        for config in ["", "title = 'a'\n", "[[rule]]\nid = 'marker'\n"] {
            fixture.repo.write(".gitleaks.toml", config);
            run_bounded(&root, &path, &root, &root.join("state/s.txt"));
            let (result, _) = fixture.secret_record();
            assert_eq!(
                result["status"],
                json!("unverified"),
                "{config:?}: {result}"
            );
        }
    }
}

#[test]
fn a_later_edit_does_not_repeat_an_earlier_missing_test() {
    let repo = TempRepo::new();
    repo.write(
        ".lgtm/config.json",
        r#"{"version":"2","profile":"default","workspaces":[],"disabled_rules":[],"severity_overrides":{}}"#,
    );
    repo.write(".gitignore", ".lgtm/evidence/\n");
    repo.write("src/a.rs", "pub fn value() -> u8 {\n    1\n}\n");
    repo.write("d.md", "# Title\n");
    for args in [
        &["init", "-q"][..],
        &["config", "maintenance.auto", "false"],
        &["config", "user.email", "tests@users.noreply.github.com"],
        &["config", "user.name", "LGTM tests"],
        &["add", "."],
        &["commit", "-qm", "fixture"],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }
    let edit = |path: &str, content: &str| {
        let payload = |event: &str| {
            json!({
                "hook_event_name": event,
                "session_id": "claude-session",
                "cwd": repo.path(),
                "tool_name": "Write",
                "tool_input": {"file_path": repo.path().join(path)},
            })
            .to_string()
        };
        let mut pre = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["hook", "pre-tool-use"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("pre-tool-use spawns");
        pre.stdin
            .take()
            .expect("stdin")
            .write_all(payload("PreToolUse").as_bytes())
            .expect("payload");
        assert!(pre.wait().expect("pre-tool-use exits").success());
        repo.write(path, content);
        run_hook(&payload("PostToolUse"))
    };
    let (_, _, first) = edit("src/a.rs", "pub fn value() -> u8 {\n    2\n}\n");
    assert!(first.contains("new-behavior-tests-required"), "{first}");
    let (code, _, second) = edit("d.md", "# Title\n\nMore.\n");
    assert_eq!(code, 0);
    assert!(!second.contains("new-behavior-tests-required"), "{second}");
}
