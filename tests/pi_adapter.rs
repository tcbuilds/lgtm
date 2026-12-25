use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use lgtm::adapter::{HookAdapter, HookEvent, HookResponse, OutputStream, PiAdapter};

mod common;
use common::TempRepo;

fn exact(event: HookEvent, response: HookResponse, expected: &str) {
    let encoded = PiAdapter
        .encode_response(event, response)
        .expect("Pi response is event-valid");
    assert_eq!(encoded.body, expected);
    assert_eq!(encoded.stream, OutputStream::Stdout);
    assert_eq!(encoded.exit_code, 0);
}

#[test]
fn pi_adapter_pins_allow_and_advisory_context_bytes() {
    exact(HookEvent::PreToolUse, HookResponse::Allow, "");
    exact(
        HookEvent::BeforeAgentStart,
        HookResponse::InjectMessage("guidance".to_string()),
        r#"{"message":{"content":"guidance","customType":"lgtm","display":false}}"#,
    );
    exact(
        HookEvent::BeforeAgentStart,
        HookResponse::InjectSystemPrompt("system".to_string()),
        r#"{"systemPrompt":"system"}"#,
    );
}

#[test]
fn pi_adapter_tool_result_only_replaces_content() {
    let encoded = PiAdapter
        .encode_response(
            HookEvent::PostToolUse,
            HookResponse::PostToolFeedback {
                reason: "review".to_string(),
            },
        )
        .expect("Pi tool result response is event-valid");
    assert_eq!(
        encoded.body,
        r#"{"content":[{"text":"review","type":"text"}]}"#
    );
    for field in ["details", "isError", "usage"] {
        assert!(
            !encoded.body.contains(field),
            "feedback must not replace {field}"
        );
    }
}

#[test]
fn pi_adapter_rejects_invalid_payloads_and_response_pairs() {
    for payload in ["{ not json", "null", "[]", "\"text\""] {
        assert!(
            PiAdapter
                .parse_request(HookEvent::PreToolUse, payload)
                .is_err()
        );
    }
    for payload in [r#"{"type":null}"#, r#"{"type":7}"#] {
        assert!(
            PiAdapter
                .parse_request(HookEvent::PreToolUse, payload)
                .is_err(),
            "malformed Pi event must be rejected: {payload}"
        );
    }
    assert!(
        PiAdapter
            .parse_request(HookEvent::PreToolUse, r#"{"type":"tool_result"}"#)
            .is_err()
    );
    for payload in [
        r#"{"type":"tool_call","toolName":"bash","input":{"command":"echo ok"},"cwd":"/repo"}"#,
        r#"{"type":"tool_call","toolName":"bash","input":{"command":"echo ok"},"sessionId":"session"}"#,
    ] {
        assert!(
            PiAdapter
                .parse_request(HookEvent::PreToolUse, payload)
                .is_err(),
            "tool events require cwd and session identity: {payload}"
        );
    }
    for event in [
        HookEvent::UserPromptSubmit,
        HookEvent::PermissionRequest,
        HookEvent::SubagentStart,
    ] {
        assert!(
            PiAdapter
                .parse_request(event, r#"{"type":"input"}"#)
                .is_err(),
            "unsupported Pi event must fail: {event:?}"
        );
    }
    assert!(
        PiAdapter
            .encode_response(
                HookEvent::Stop,
                HookResponse::PostToolFeedback {
                    reason: "unsupported".to_string(),
                },
            )
            .is_err()
    );
}

fn init_pi_repo(repo: &TempRepo) {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .env("HOME", repo.path())
        .current_dir(repo.path())
        .output()
        .expect("Pi init should execute");
    assert!(output.status.success(), "Pi init failed: {output:?}");
}

fn run_pi_hook(repo: &TempRepo, event: &str, payload: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["hook", event, "--adapter", "pi"])
        .env("HOME", repo.path())
        .env(
            "PATH",
            format!(
                "{}:{}",
                repo.path().join("bin").display(),
                std::env::var("PATH").expect("PATH is set")
            ),
        )
        .current_dir(repo.path())
        .env("LGTM_HOOK_BINARY", env!("CARGO_BIN_EXE_lgtm"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Pi hook should spawn");
    child
        .stdin
        .take()
        .expect("hook stdin should be available")
        .write_all(payload.as_bytes())
        .expect("hook payload should be writable");
    child.wait_with_output().expect("Pi hook should finish")
}

/// Assert one Pi pre-tool observation left the permission decision to the host.
///
/// The automatic pre-tool path never answers the host agent's permission
/// decision, so valid tool metadata must exit successfully with no response on
/// stdout even when policy is missing, malformed, or prohibits the action.
fn assert_passthrough_without_permission_response(output: &std::process::Output, context: &str) {
    assert!(
        output.status.success(),
        "{context} must exit successfully: status={:?} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stdout.is_empty(),
        "{context} must not emit a permission response: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn every_pi_tool_policy_event_ignores_each_malformed_policy_file() {
    for malformed in ["config.json", "execpolicy.json"] {
        let repo = TempRepo::new();
        init_pi_repo(&repo);
        repo.write(&format!(".lgtm/{malformed}"), "not-json");
        let output = run_pi_hook(
            &repo,
            "pre-tool-use",
            &format!(
                r#"{{"type":"tool_call","toolName":"bash","input":{{"command":"printf ok"}},"cwd":"{}","sessionId":"pi-session"}}"#,
                repo.path().display()
            ),
        );
        assert_passthrough_without_permission_response(&output, &format!("malformed {malformed}"));
    }
}

#[test]
fn pi_lowercase_tool_calls_reach_the_observer_without_a_permission_response() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    repo.write(
        ".lgtm/execpolicy.json",
        r#"{"prohibited_commands":[["rm","-rf"]]}"#,
    );
    let prohibited = run_pi_hook(
        &repo,
        "pre-tool-use",
        &format!(
            r#"{{"type":"tool_call","toolName":"bash","input":{{"command":"rm -rf /"}},"cwd":"{}","sessionId":"pi-session"}}"#,
            repo.path().display()
        ),
    );
    assert_passthrough_without_permission_response(&prohibited, "a prohibited command");

    let benign = run_pi_hook(
        &repo,
        "pre-tool-use",
        &format!(
            r#"{{"type":"tool_call","toolName":"bash","input":{{"command":"printf ok"}},"cwd":"{}","sessionId":"pi-session"}}"#,
            repo.path().display()
        ),
    );
    assert_passthrough_without_permission_response(&benign, "a benign command");
}

#[test]
fn prohibited_pi_edit_and_write_paths_reach_the_observer_without_a_permission_response() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    repo.write(
        ".lgtm/config.json",
        r#"{"prohibited_paths":["secrets/**"]}"#,
    );
    for tool in ["edit", "write"] {
        let output = run_pi_hook(
            &repo,
            "pre-tool-use",
            &format!(
                r#"{{"type":"tool_call","toolName":"{tool}","input":{{"path":"secrets/key.txt","edits":[],"content":"text"}},"cwd":"{}","sessionId":"pi-session"}}"#,
                repo.path().display()
            ),
        );
        assert_passthrough_without_permission_response(
            &output,
            &format!("a prohibited {tool} path"),
        );
    }
}

#[test]
fn malformed_pi_tool_input_exits_nonzero_without_stdout() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    let output = run_pi_hook(
        &repo,
        "pre-tool-use",
        &format!(
            r#"{{"type":"tool_call","toolName":"edit","input":{{"path":{{"nested":true}}}},"cwd":"{}","sessionId":"pi-session"}}"#,
            repo.path().display()
        ),
    );
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("tool input path is not a string"));
}

#[test]
fn missing_policy_does_not_fail_or_block_the_pi_pre_tool_observer() {
    for missing in [".lgtm/config.json", ".lgtm/execpolicy.json"] {
        let repo = TempRepo::new();
        init_pi_repo(&repo);
        std::fs::remove_file(repo.path().join(missing)).expect("remove policy fixture");
        let output = run_pi_hook(
            &repo,
            "pre-tool-use",
            &format!(
                r#"{{"type":"tool_call","toolName":"bash","input":{{"command":"printf ok"}},"cwd":"{}","sessionId":"pi-session"}}"#,
                repo.path().display()
            ),
        );
        assert_passthrough_without_permission_response(&output, &format!("missing {missing}"));
    }
}

#[test]
fn malformed_policy_does_not_fail_or_block_the_pi_pre_tool_observer() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    repo.write(".lgtm/execpolicy.json", "{not valid json");
    let output = run_pi_hook(
        &repo,
        "pre-tool-use",
        &format!(
            r#"{{"type":"tool_call","toolName":"bash","input":{{"command":"printf ok"}},"cwd":"{}","sessionId":"pi-session"}}"#,
            repo.path().display()
        ),
    );
    assert_passthrough_without_permission_response(&output, "a malformed execpolicy");
}

#[test]
fn unsupported_legacy_severity_does_not_fail_or_block_the_pi_pre_tool_observer() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    repo.write(
        ".lgtm/config.json",
        r#"{"severity_overrides":{"regression-test-required":"critical"}}"#,
    );
    let output = run_pi_hook(
        &repo,
        "pre-tool-use",
        &format!(
            r#"{{"type":"tool_call","toolName":"bash","input":{{"command":"printf ok"}},"cwd":"{}","sessionId":"pi-session"}}"#,
            repo.path().display()
        ),
    );
    assert_passthrough_without_permission_response(&output, "an unsupported legacy severity");
}

#[test]
fn pi_agent_end_does_not_write_settled_evidence() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    let ended = run_pi_hook(
        &repo,
        "agent-end",
        r#"{"type":"agent_end","sessionId":"pi-session"}"#,
    );
    assert!(ended.status.success());
    assert!(!repo.exists(".lgtm/evidence/evidence.jsonl"));

    let settled = run_pi_hook(
        &repo,
        "agent-settled",
        r#"{"type":"agent_settled","sessionId":"pi-session"}"#,
    );
    assert!(!settled.status.success());
    assert!(!repo.exists(".lgtm/evidence/evidence.jsonl"));
}

#[cfg(unix)]
#[test]
fn concurrent_untrusted_pi_settled_events_do_not_write_evidence() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    let root = repo.path().to_path_buf();
    std::thread::scope(|scope| {
        for index in 0..8 {
            let root = root.clone();
            scope.spawn(move || {
                let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
                    .args(["hook", "agent-settled", "--adapter", "pi"])
                    .current_dir(&root)
                    .env("LGTM_HOOK_BINARY", env!("CARGO_BIN_EXE_lgtm"))
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("settled hook spawns");
                child
                    .stdin
                    .take()
                    .expect("settled stdin")
                    .write_all(
                        format!("{{\"type\":\"agent_settled\",\"sessionId\":\"session-{index}\"}}")
                            .as_bytes(),
                    )
                    .expect("settled payload writes");
                assert!(!child.wait().expect("settled hook waits").success());
            });
        }
    });
    assert!(!repo.exists(".lgtm/evidence/evidence.jsonl"));
}

#[cfg(unix)]
#[test]
fn pi_read_result_injects_matching_guidance_once_per_session() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    init_pi_repo(&repo);
    std::fs::set_permissions(repo.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private repository fixture");
    repo.write("src/app.py", "value = 1\n");
    let payload = |content: &str| {
        format!(
            r#"{{"type":"tool_result","toolName":"read","input":{{"path":"src/app.py","__lgtmPolicyInput":"lgtm-pi-policy-input-v1"}},"content":[{{"type":"text","text":"{content}"}}],"details":{{"source":"pi"}},"isError":false,"usage":{{"input":1}},"cwd":"{}","sessionId":"pi-read-session"}}"#,
            repo.path().display()
        )
    };

    let first = run_pi_hook(&repo, "post-tool-use", &payload("original"));
    assert!(first.status.success(), "first read hook failed: {first:?}");
    let first_stdout = String::from_utf8_lossy(&first.stdout);
    assert!(first_stdout.contains("# Python"));
    assert!(first_stdout.contains("# Python Patterns"));
    assert!(!first_stdout.contains("\n# Rust\n"));
    assert!(!first_stdout.contains("<!-- lgtm-entry-document: standards-v1 -->"));

    let second = run_pi_hook(&repo, "post-tool-use", &payload("original"));
    assert!(
        second.status.success(),
        "second read hook failed: {second:?}"
    );
    assert!(
        second.stdout.is_empty(),
        "the shared session store must suppress duplicate guidance"
    );
}

#[cfg(unix)]
#[test]
fn pi_read_guidance_normalizes_absolute_nested_and_unsafe_paths() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let repo = TempRepo::new();
    let outside = TempRepo::new();
    init_pi_repo(&repo);
    std::fs::set_permissions(repo.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private repository fixture");
    repo.write("src/app.py", "value = 1\n");
    std::fs::create_dir(repo.path().join("workspace")).expect("nested cwd");
    outside.write("outside.py", "value = 2\n");
    symlink(
        outside.path().join("outside.py"),
        repo.path().join("link.py"),
    )
    .expect("escape symlink");

    let run_read = |path: &str, cwd: &Path, session: &str| {
        let payload = serde_json::json!({
            "type": "tool_result",
            "toolName": "read",
            "input": {
                "path": path,
                "__lgtmPolicyInput": "lgtm-pi-policy-input-v1"
            },
            "content": [{"type": "text", "text": "original"}],
            "isError": false,
            "cwd": cwd,
            "sessionId": session
        });
        run_pi_hook(&repo, "post-tool-use", &payload.to_string())
    };

    let absolute = run_read(
        &repo.path().join("src/app.py").to_string_lossy(),
        repo.path(),
        "absolute-session",
    );
    assert!(absolute.status.success());
    assert!(String::from_utf8_lossy(&absolute.stdout).contains("# Python"));

    let nested = run_read(
        "../src/app.py",
        &repo.path().join("workspace"),
        "nested-session",
    );
    assert!(nested.status.success());
    assert!(String::from_utf8_lossy(&nested.stdout).contains("# Python"));

    let symlinked = run_read("link.py", repo.path(), "symlink-session");
    assert!(!symlinked.status.success());
    assert!(symlinked.stdout.is_empty());

    let outside_path = outside.path().join("outside.py");
    let outside_read = run_read(
        &outside_path.to_string_lossy(),
        repo.path(),
        "outside-session",
    );
    assert!(!outside_read.status.success());
    assert!(outside_read.stdout.is_empty());
}

#[test]
fn pi_post_tool_dispatch_preserves_result_fields_when_no_feedback_is_needed() {
    let repo = TempRepo::new();
    init_pi_repo(&repo);
    repo.write(".git/HEAD", "ref: refs/heads/main\n");
    repo.write("notes.txt", "plain text\n");
    let output = run_pi_hook(
        &repo,
        "post-tool-use",
        &format!(
            r#"{{"type":"tool_result","toolName":"write","input":{{"path":"notes.txt","content":"plain text"}},"content":[{{"type":"text","text":"original"}}],"details":{{"marker":1}},"isError":false,"usage":{{"input":1}},"cwd":"{}","sessionId":"pi-session"}}"#,
            repo.path().display()
        ),
    );
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unverified"));
}

#[test]
fn pi_cli_dispatches_without_falling_through_to_claude() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["hook", "before-agent-start", "--adapter", "pi"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("lgtm binary should spawn");
    child
        .stdin
        .take()
        .expect("stdin should be piped")
        .write_all(b"{ not json")
        .expect("stdin write should succeed");
    let output = child.wait_with_output().expect("Pi hook should exit");
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"");
    let stderr = String::from_utf8(output.stderr).expect("stderr should be UTF-8");
    assert!(stderr.contains("pi hook failed"));
    assert!(!stderr.contains("claude hook failed"));
}

#[cfg(unix)]
fn git(repo: &TempRepo, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(repo.path())
        .args(args)
        .env("HOME", repo.path())
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?} failed");
}

/// A committed Pi repository with a clean tree and a scanner that finds nothing.
#[cfg(unix)]
fn committed_pi_repo() -> TempRepo {
    let repo = unborn_pi_repo("sha1");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "fixture"]);
    repo
}

/// An initialized Pi repository that has no commit yet.
#[cfg(unix)]
fn unborn_pi_repo(object_format: &str) -> TempRepo {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    git(
        &repo,
        &["init", "-q", &format!("--object-format={object_format}")],
    );
    git(&repo, &["config", "maintenance.auto", "false"]);
    git(
        &repo,
        &["config", "user.email", "tests@users.noreply.github.com"],
    );
    git(&repo, &["config", "user.name", "LGTM tests"]);
    repo.write("d.md", "# Title\n");
    repo.write("src/a.rs", "pub fn value() -> u8 {\n    1\n}\n");
    init_pi_repo(&repo);
    let ignored = if repo.exists(".gitignore") {
        repo.read(".gitignore")
    } else {
        String::new()
    };
    repo.write(
        ".gitignore",
        &format!("{ignored}\n.lgtm/evidence/\n.local/\nbin/\n"),
    );
    repo.write(
        "bin/gitleaks",
        r#"#!/bin/sh
if [ "$1" = "version" ]; then echo "test-1.0"; exit 0; fi
while [ "$#" -gt 0 ]; do
  case "$1" in
    --report-path) printf '[]' > "$2"; shift 2 ;;
    *) shift ;;
  esac
done
"#,
    );
    std::fs::set_permissions(
        repo.path().join("bin/gitleaks"),
        std::fs::Permissions::from_mode(0o755),
    )
    .expect("fake scanner is executable");
    repo
}

#[cfg(unix)]
fn pi_tool_payload(repo: &TempRepo, kind: &str, path: &str, content: &str) -> String {
    serde_json::json!({
        "type": kind,
        "toolName": "write",
        "input": {"path": path, "content": content},
        "content": [{"type": "text", "text": "original"}],
        "isError": false,
        "cwd": repo.path(),
        "sessionId": "pi-session"
    })
    .to_string()
}

#[cfg(unix)]
fn pi_pre_edit(repo: &TempRepo, path: &str, content: &str) {
    let payload = pi_tool_payload(repo, "tool_call", path, content);
    let pre = run_pi_hook(repo, "pre-tool-use", &payload);
    assert!(pre.status.success(), "pre-tool-use failed: {pre:?}");
    repo.write(path, content);
}

#[cfg(unix)]
fn pi_post_edit(repo: &TempRepo, path: &str, content: &str) -> std::process::Output {
    let payload = pi_tool_payload(repo, "tool_result", path, content);
    run_pi_hook(repo, "post-tool-use", &payload)
}

/// The Pi extension treats any stderr as a failed hook, so silence is required.
#[cfg(unix)]
fn assert_quiet_edit(repo: &TempRepo, path: &str, content: &str) {
    pi_pre_edit(repo, path, content);
    let post = pi_post_edit(repo, path, content);
    let stderr = String::from_utf8_lossy(&post.stderr);
    assert!(post.status.success(), "{path}: {stderr}");
    assert!(stderr.is_empty(), "{path}: {stderr}");
}

#[cfg(unix)]
fn last_status(repo: &TempRepo, rule: &str) -> String {
    repo.read(".lgtm/evidence/current-task.results.jsonl")
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("evidence record"))
        .filter(|record| record["result"]["rule_id"] == rule)
        .filter_map(|record| record["result"]["status"].as_str().map(str::to_string))
        .next_back()
        .expect("rule was recorded")
}

#[cfg(unix)]
#[test]
fn pi_post_tool_accepts_a_tracked_markdown_edit() {
    let repo = committed_pi_repo();
    assert_quiet_edit(&repo, "d.md", "# Title\n\nMore.\n");
}

#[cfg(unix)]
#[test]
fn pi_post_tool_defers_a_missing_test_association() {
    let repo = committed_pi_repo();
    assert_quiet_edit(&repo, "src/a.rs", "pub fn value() -> u8 {\n    2\n}\n");
    assert_eq!(last_status(&repo, "new-behavior-tests-required"), "skipped");
    assert!(
        repo.read(".lgtm/evidence/current-task.results.jsonl")
            .contains("Not judged on a single edit.")
    );
    assert!(
        !repo
            .read(".lgtm/evidence/current-task.results.jsonl")
            .contains("evaluates it")
    );
}

#[cfg(unix)]
#[test]
fn pi_post_tool_does_not_flag_an_earlier_edit_of_the_same_session() {
    let repo = committed_pi_repo();
    assert_quiet_edit(&repo, "d.md", "# Title\n\nFirst.\n");
    assert_quiet_edit(&repo, "e.md", "# Second\n");
    assert_eq!(
        last_status(&repo, "preserve-unrelated-user-changes"),
        "skipped"
    );
}

#[cfg(unix)]
#[test]
fn pi_post_tool_reports_a_malformed_baseline_as_unverified() {
    let repo = committed_pi_repo();
    let content = "# Title\n\nMore.\n";
    pi_pre_edit(&repo, "d.md", content);
    repo.write(".lgtm/evidence/current-task.baseline.json", "{");
    let post = pi_post_edit(&repo, "d.md", content);
    assert_eq!(post.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&post.stderr)
            .contains("entity=preserve-unrelated-user-changes reason=check unverified")
    );
}

#[cfg(unix)]
#[test]
fn pi_post_tool_reports_a_git_failure_as_unverified() {
    let repo = committed_pi_repo();
    let content = "# Title\n\nMore.\n";
    pi_pre_edit(&repo, "d.md", content);
    repo.write(".git/index", "not an index");
    let post = pi_post_edit(&repo, "d.md", content);
    assert_eq!(post.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&post.stderr)
            .contains("entity=preserve-unrelated-user-changes reason=check unverified")
    );
}

/// The tool-result text the Pi extension appends for the agent.
#[cfg(unix)]
fn feedback_text(post: &std::process::Output) -> String {
    let response: serde_json::Value =
        serde_json::from_slice(&post.stdout).expect("hook writes a JSON response");
    response["content"][0]["text"]
        .as_str()
        .expect("tool-result feedback")
        .to_string()
}

#[cfg(unix)]
#[test]
fn pi_post_tool_sends_an_error_severity_warning_as_feedback() {
    let repo = committed_pi_repo();
    let content = "# TODO later\n";
    pi_pre_edit(&repo, "g.py", content);
    let post = pi_post_edit(&repo, "g.py", content);
    assert!(post.status.success(), "{post:?}");
    assert!(post.stderr.is_empty(), "{post:?}");
    let text = feedback_text(&post);
    assert!(text.contains("justification-metadata"), "{text}");
    assert!(text.contains("g.py:1"), "{text}");
    assert!(text.contains("missing owner"), "{text}");
}

#[cfg(unix)]
#[test]
fn pi_post_tool_keeps_every_finding_in_one_feedback() {
    let repo = committed_pi_repo();
    let content = "// TODO later\npub fn v() { let _ = input.unwrap(); }\n";
    pi_pre_edit(&repo, "src/g.rs", content);
    let post = pi_post_edit(&repo, "src/g.rs", content);
    assert!(post.status.success(), "{post:?}");
    assert!(post.stderr.is_empty(), "{post:?}");
    let text = feedback_text(&post);
    assert!(text.contains("justification-metadata"), "{text}");
    assert!(text.contains("rust-no-unwrap-expect"), "{text}");
    assert!(text.contains("src/g.rs:2"), "{text}");
}

#[cfg(unix)]
#[test]
fn pi_post_tool_reports_a_finding_beside_an_unverified_result() {
    let repo = committed_pi_repo();
    let content = "pub fn v() { let _ = input.unwrap(); }\n";
    pi_pre_edit(&repo, "src/g.rs", content);
    repo.write(".git/index", "not an index");
    let post = pi_post_edit(&repo, "src/g.rs", content);
    // The extension drops stdout on a nonzero exit, so stderr alone must carry
    // the unverified signal.
    assert!(post.status.success(), "{post:?}");
    assert!(feedback_text(&post).contains("rust-no-unwrap-expect"));
    let stderr = String::from_utf8_lossy(&post.stderr);
    assert!(stderr.contains("reason=check unverified"), "{stderr}");
    assert!(!stderr.contains("review failed"), "{stderr}");
}

#[cfg(unix)]
fn pi_session_edit(
    repo: &TempRepo,
    event: &str,
    session: &str,
    path: &str,
) -> std::process::Output {
    let kind = if event == "pre-tool-use" {
        "tool_call"
    } else {
        "tool_result"
    };
    let payload =
        pi_tool_payload(repo, kind, path, "# Title\n\nMore.\n").replace("pi-session", session);
    run_pi_hook(repo, event, &payload)
}

/// Run one shell command between the two hooks, as Pi does.
#[cfg(unix)]
fn pi_shell(repo: &TempRepo, call: &str, command: &str) -> std::process::Output {
    let payload = |kind: &str| {
        serde_json::json!({
            "type": kind,
            "toolName": "bash",
            "toolCallId": call,
            "input": {"command": command},
            "content": [{"type": "text", "text": "original"}],
            "isError": false,
            "cwd": repo.path(),
            "sessionId": "pi-session"
        })
        .to_string()
    };
    let pre = run_pi_hook(repo, "pre-tool-use", &payload("tool_call"));
    assert!(pre.status.success(), "pre-tool-use failed: {pre:?}");
    let status = Command::new("sh")
        .args(["-c", command])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .status()
        .expect("shell runs");
    assert!(status.success(), "{command} failed");
    run_pi_hook(repo, "post-tool-use", &payload("tool_result"))
}

#[cfg(unix)]
#[test]
fn pi_post_tool_accepts_a_shell_call_that_only_deletes() {
    let repo = committed_pi_repo();
    for (call, command) in [("c1", "rm d.md"), ("c2", "git rm -q src/a.rs")] {
        let post = pi_shell(&repo, call, command);
        assert!(post.status.success(), "{command}: {post:?}");
        assert!(post.stderr.is_empty(), "{command}: {post:?}");
    }
}

#[cfg(unix)]
#[test]
fn pi_hooks_and_check_compare_an_unborn_head_with_the_empty_tree() {
    for object_format in ["sha1", "sha256"] {
        let repo = unborn_pi_repo(object_format);
        assert_quiet_edit(&repo, "d.md", "# Title\n\nMore.\n");
        git(&repo, &["add", "d.md"]);
        assert_quiet_edit(&repo, "src/a.rs", "pub fn value() -> u8 {\n    2\n}\n");
        let check = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["check", "--tier", "full"])
            .current_dir(repo.path())
            .env("HOME", repo.path())
            .output()
            .expect("check runs");
        let report = String::from_utf8_lossy(&check.stdout);
        assert!(!report.contains("git patch failed"), "{report}");
        assert!(report.contains("new-behavior-tests-required"), "{report}");
    }
}

#[cfg(unix)]
#[test]
fn pi_post_tool_keeps_a_broken_head_unverified() {
    let repo = committed_pi_repo();
    pi_pre_edit(&repo, "d.md", "# Title\n\nMore.\n");
    let head = repo.read(".git/HEAD");
    let reference = head.trim().trim_start_matches("ref: ");
    repo.write(&format!(".git/{reference}"), "not an object id\n");
    let post = pi_post_edit(&repo, "d.md", "# Title\n\nMore.\n");
    assert_eq!(post.status.code(), Some(1), "{post:?}");
    assert!(String::from_utf8_lossy(&post.stderr).contains("reason=check unverified"));
}

#[cfg(unix)]
#[test]
fn pi_post_tool_skips_preserve_for_another_sessions_baseline() {
    let repo = committed_pi_repo();
    assert!(
        pi_session_edit(&repo, "pre-tool-use", "first", "d.md")
            .status
            .success()
    );
    assert!(
        pi_session_edit(&repo, "pre-tool-use", "second", "d.md")
            .status
            .success()
    );
    repo.write("d.md", "# Title\n\nMore.\n");
    let post = pi_session_edit(&repo, "post-tool-use", "first", "d.md");
    assert!(post.status.success(), "{post:?}");
    assert!(post.stderr.is_empty(), "{post:?}");
    assert_eq!(
        last_status(&repo, "preserve-unrelated-user-changes"),
        "skipped"
    );
    assert!(
        repo.read(".lgtm/evidence/current-task.results.jsonl")
            .contains("Another session")
    );
}

#[cfg(unix)]
#[test]
fn pi_post_tool_without_a_baseline_stays_unverified() {
    let repo = committed_pi_repo();
    repo.write("d.md", "# Title\n\nMore.\n");
    let post = pi_post_edit(&repo, "d.md", "# Title\n\nMore.\n");
    assert_eq!(post.status.code(), Some(1), "{post:?}");
}
