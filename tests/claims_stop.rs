mod common;
#[cfg(unix)]
#[path = "../src/test_support.rs"]
mod test_support;

use std::io::Read;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use common::TempRepo;
use serde_json::json;

const TEST_PROCESS_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TEST_CAPTURE_BYTES: u64 = 1024 * 1024;

// Regular-file capture avoids pipe backpressure and waiting for descendant EOF.
fn run_bounded_process(
    repo: &TempRepo,
    mut command: Command,
    input: Option<&str>,
    timeout: Duration,
) -> Output {
    let deadline = Instant::now() + timeout;
    let input = input.unwrap_or_default();
    assert!(input.len() as u64 <= MAX_TEST_CAPTURE_BYTES);
    repo.write(".lgtm/test-process/stdin", input);
    let capture = repo.path().join(".lgtm/test-process");
    command
        .stdin(std::fs::File::open(capture.join("stdin")).expect("fixture input"))
        .stdout(std::fs::File::create(capture.join("stdout")).expect("stdout capture"))
        .stderr(std::fs::File::create(capture.join("stderr")).expect("stderr capture"));
    prepare_fixture_process(&mut command);
    let mut child = command.spawn().expect("fixture process starts");
    let status = loop {
        if let Some(status) = child.try_wait().expect("fixture process status") {
            break status;
        }
        if Instant::now() >= deadline {
            kill_fixture_group(child.id());
            child.kill().expect("timed-out fixture process is killed");
            child.wait().expect("timed-out fixture process is reaped");
            panic!("fixture process exceeded {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    kill_fixture_group(child.id());
    Output {
        status,
        stdout: read_fixture_capture(capture.join("stdout")),
        stderr: read_fixture_capture(capture.join("stderr")),
    }
}

fn read_fixture_capture(path: std::path::PathBuf) -> Vec<u8> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .expect("capture file opens")
        .take(MAX_TEST_CAPTURE_BYTES + 1)
        .read_to_end(&mut bytes)
        .expect("capture file reads");
    assert!(bytes.len() as u64 <= MAX_TEST_CAPTURE_BYTES);
    bytes
}

fn prepare_fixture_process(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        // SAFETY: only async-safe process-local resource limits change after fork.
        unsafe {
            command.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: MAX_TEST_CAPTURE_BYTES as libc::rlim_t,
                    rlim_max: MAX_TEST_CAPTURE_BYTES as libc::rlim_t,
                };
                if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    let _ = command;
}

fn kill_fixture_group(pid: u32) {
    #[cfg(unix)]
    {
        // The owned process group may already be gone; direct-child reaping is separate.
        // SAFETY: the fixture owns the group whose identifier is its child's PID.
        unsafe {
            let _ = libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

fn run_stop(repo: &TempRepo, claim: &str) -> Output {
    repo.write(
        ".lgtm/config.json",
        r#"{"version":"2","profile":"default","workspaces":[{"id":"verify","language":"shell","root":".","commands":[{"argv":["true"],"cwd":".","timeout_seconds":30,"tier":"full","purpose":"verify","source":"test","confidence":"high"}],"coverage":[]}],"disabled_rules":[],"severity_overrides":{}}"#,
    );
    repo.write("transcript.jsonl", &format!("{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":{}}}]}}}}\n", serde_json::to_string(claim).expect("claim serializes")));
    let payload = json!({ "cwd": repo.path(), "session_id": "claims", "transcript_path": repo.path().join("transcript.jsonl"), "tier": "full" });
    let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
    command.current_dir(repo.path()).args(["hook", "stop"]);
    run_bounded_process(
        repo,
        command,
        Some(&format!("{payload}\n")),
        TEST_PROCESS_TIMEOUT,
    )
}

#[cfg(unix)]
#[test]
fn fixture_process_captures_output_larger_than_pipe_capacity() {
    let repo = TempRepo::new();
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        "/usr/bin/head -c 300000 /dev/zero; /usr/bin/head -c 300000 /dev/zero >&2",
    ]);
    let output = run_bounded_process(&repo, command, None, Duration::from_secs(2));
    assert!(output.status.success());
    assert_eq!(output.stdout, vec![0; 300000]);
    assert_eq!(output.stderr, vec![0; 300000]);
}

#[cfg(unix)]
#[test]
fn fixture_process_timeout_kills_and_reaps_stalled_child() {
    let repo = TempRepo::new();
    let mut command = Command::new("/bin/sleep");
    command.arg("20");
    let started = Instant::now();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_bounded_process(&repo, command, None, Duration::from_millis(100))
    }));
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[cfg(unix)]
#[test]
fn fixture_process_does_not_wait_for_descendant_output_eof() {
    test_support::run_in_isolated_process(
        "fixture_process_does_not_wait_for_descendant_output_eof",
        || {
            let repo = TempRepo::new();
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "/bin/sleep 20 & printf 'retained\\n'; exit 0"]);
            let started = Instant::now();
            let output = run_bounded_process(&repo, command, None, Duration::from_secs(2));
            assert!(output.status.success());
            assert_eq!(output.stdout, b"retained\n");
            assert!(started.elapsed() < Duration::from_secs(1));
        },
    );
}

#[test]
fn unsupported_success_claim_does_not_veto_completion() {
    let repo = TempRepo::new();
    let output = run_stop(&repo, "`cargo test` passed");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("no checks ran"));
    assert!(output.stderr.is_empty());
    assert!(!repo.exists(".lgtm/evidence/evidence.jsonl"));
}

#[test]
fn matching_command_claim_does_not_trigger_verification() {
    let repo = TempRepo::new();
    let output = run_stop(&repo, "`true` passed successfully");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("no checks ran"));
    assert!(!repo.exists(".lgtm/evidence/evidence.jsonl"));
}

#[test]
fn operational_lgtm_claim_does_not_block_stop() {
    let repo = TempRepo::new();
    let output = run_stop(&repo, "`lgtm doctor` passed; the hook probe succeeded.");
    assert!(output.status.success());
}

/// `lgtm check` uses its process directory as the payload cwd, so these run the
/// real binary from the root and from a nested directory (issues #87 and #118).
#[cfg(unix)]
mod repository_config {
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    use serde_json::{Value, json};

    use super::{TEST_PROCESS_TIMEOUT, TempRepo, run_bounded_process};

    const EVIDENCE: &str = ".lgtm/evidence/evidence.jsonl";
    const SENTINEL: &str = "LGTMFAKESENTINEL_DO_NOT_ECHO";

    // Logs one line per `detect`. Exits 1 when `<binary>.fail` exists, otherwise
    // reports `sub/c.py` only when handed the repository root's config.
    const FAKE_GITLEAKS: &str = r#"#!/bin/sh
[ "$1" = version ] && { echo test-1.0; exit 0; }
{ printf '%s|' "$(pwd -P)" "$@"; echo; } >> "$0.log"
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
[ -e "$0.fail" ] && exit 1
if [ "$source" = sub/c.py ] && [ -n "$config" ] && grep -q ROOT_CONFIG "$config"; then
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
            repo.write(
                ".lgtm/config.json",
                r#"{"version":"2","profile":"default","workspaces":[{"id":"verify","language":"shell","root":".","commands":[{"argv":["true"],"cwd":".","timeout_seconds":30,"tier":"full","purpose":"verify","source":"test","confidence":"high"}],"coverage":[]}],"disabled_rules":[],"severity_overrides":{}}"#,
            );
            repo.write("sub/c.py", "value = 1\n");
            repo.write("nested/n.py", "value = 2\n");
            let tools = TempRepo::new();
            tools.write("gitleaks", FAKE_GITLEAKS);
            std::fs::set_permissions(
                tools.path().join("gitleaks"),
                std::fs::Permissions::from_mode(0o755),
            )
            .expect("fake executable");
            Self { repo, tools }
        }

        fn root(&self) -> PathBuf {
            self.repo.path().canonicalize().expect("canonical root")
        }

        fn check(&self, directory: &Path) -> Output {
            let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
            command
                .args(["check", "--tier", "full"])
                .current_dir(directory)
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", self.tools.path().display()),
                );
            run_bounded_process(&self.repo, command, None, TEST_PROCESS_TIMEOUT)
        }

        /// Scans since the last call, without the per-run report directory.
        fn scans(&self) -> BTreeSet<Vec<(String, String)>> {
            let log = self.tools.path().join("gitleaks.log");
            let lines = std::fs::read_to_string(&log).unwrap_or_default();
            let _ = std::fs::remove_file(log);
            lines
                .lines()
                .map(|line| {
                    let arguments: Vec<_> = line.split('|').collect();
                    assert!(arguments.contains(&"--redact"), "{line}");
                    let value = |flag| {
                        let index = arguments.iter().position(|argument| *argument == flag);
                        index.map_or("", |index| arguments[index + 1])
                    };
                    let mut scan = vec![("cwd".to_string(), arguments[0].to_string())];
                    for flag in ["--source", "--config", "--gitleaks-ignore-path"] {
                        scan.push((flag.to_string(), value(flag).to_string()));
                    }
                    scan
                })
                .collect()
        }

        fn secret_record(&self) -> (Value, String) {
            let ledger = self.repo.read(EVIDENCE);
            let run: Value = serde_json::from_str(ledger.lines().last().expect("a run record"))
                .expect("record is JSON");
            let result = run["results"]
                .as_array()
                .expect("results")
                .iter()
                .find(|result| result["rule_id"] == json!("no-committed-secrets"))
                .expect("a secret-scan result")
                .clone();
            (result, ledger)
        }
    }

    #[test]
    fn root_and_nested_checks_use_the_same_repository_files() {
        let fixture = Fixture::new();
        fixture
            .repo
            .write(".gitleaks.toml", "[extend]\n# ROOT_CONFIG\n");
        fixture.repo.write(".gitleaksignore", "");
        let root = fixture.root();
        let text = |path: PathBuf| path.to_str().expect("utf-8").to_string();
        let mut observed = Vec::new();

        for directory in [root.clone(), root.join("nested")] {
            let output = fixture.check(&directory);
            let scans = fixture.scans();
            let (result, ledger) = fixture.secret_record();
            let label = directory.display();

            for scan in &scans {
                assert_eq!(scan[0].1, text(root.clone()), "{label}");
                assert_eq!(scan[2].1, text(root.join(".gitleaks.toml")), "{label}");
                assert_eq!(scan[3].1, text(root.join(".gitleaksignore")), "{label}");
                assert!(Path::new(&scan[1].1).is_relative(), "{label}");
            }
            assert_eq!(output.status.code(), Some(2), "{label}");
            assert_eq!(result["status"], json!("failed"), "{label}");
            assert_eq!(result["locations"][0]["file"], json!(root.join("sub/c.py")));
            for text in [
                String::from_utf8_lossy(&output.stdout).into_owned(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
                ledger,
            ] {
                assert!(!text.contains(SENTINEL), "{label}: {text}");
            }
            observed.push(scans);
        }
        assert!(!observed[0].is_empty());
        assert_eq!(observed[0], observed[1]);
        assert!(!fixture.repo.exists("nested/.lgtm"));
    }

    #[test]
    fn failed_or_incomplete_scan_is_reported_unverified() {
        type Arrange = fn(&Fixture, &Path) -> bool;
        let cases: [(&str, Arrange); 6] = [
            ("no rules", |_, config| std::fs::write(config, "").is_ok()),
            ("unreadable file", |fixture, _| {
                let git = |arguments: &[&str]| {
                    Command::new("git")
                        .args(arguments)
                        .current_dir(fixture.repo.path())
                        .output()
                        .is_ok_and(|output| output.status.success())
                };
                let tracked = git(&["init", "-q"]) && git(&["add", "sub/c.py"]);
                std::fs::set_permissions(
                    fixture.repo.path().join("sub/c.py"),
                    std::fs::Permissions::from_mode(0o000),
                )
                .expect("mode set");
                tracked
            }),
            ("scanner exits 1", |fixture, _| {
                fixture.tools.write("gitleaks.fail", "");
                true
            }),
            ("directory", |_, config| std::fs::create_dir(config).is_ok()),
            ("fifo", |_, config| {
                Command::new("mkfifo")
                    .arg(config)
                    .status()
                    .is_ok_and(|status| status.success())
            }),
            ("unreadable", |_, config| {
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
            assert!(arrange(&fixture, &config), "{label}: fixture");
            let locked = if label == "unreadable file" {
                root.join("sub/c.py")
            } else {
                config.clone()
            };
            if label.starts_with("unreadable") && std::fs::File::open(locked).is_ok() {
                eprintln!("skipping unreadable case: this user can read any file");
                continue;
            }
            for directory in [root.clone(), root.join("nested")] {
                let output = fixture.check(&directory);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let (result, _) = fixture.secret_record();

                assert_eq!(result["status"], json!("unverified"), "{label}");
                assert!(
                    stdout.contains("UNVERIFIED no-committed-secrets:"),
                    "{label}: {stdout}"
                );
                assert!(!stdout.contains("lgtm: passed"), "{label}: {stdout}");
                // Files that can be scanned still are when another cannot.
                let scanned = matches!(label, "scanner exits 1" | "unreadable file");
                assert_eq!(!fixture.scans().is_empty(), scanned, "{label}");
            }
        }
    }
}
