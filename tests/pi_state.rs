use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lgtm::pi_state::{PI_VERSION, PiEnforcementState, assess_at, record_attestation};
use serde_json::{Value, json};

mod common;
use common::TempRepo;

const HOOK_DEADLINE: Duration = Duration::from_secs(30);
const HOOK_POLL_INTERVAL: Duration = Duration::from_millis(20);

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after epoch")
        .as_millis()
}

fn init_project(repo: &TempRepo) {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("LGTM_HOOK_BINARY", env!("CARGO_BIN_EXE_lgtm"))
        .env("HOME", repo.path())
        .output()
        .expect("Pi init runs");
    assert!(output.status.success(), "Pi init failed: {output:?}");
}

/// Record an attestation through the real CLI hook with an isolated HOME, so
/// verified Pi registration lands inside the test repo instead of the user home.
fn run_pi_session_start_hook(repo: &TempRepo, payload: &Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["hook", "session-start", "--adapter", "pi"])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("Pi session-start hook starts");
    child
        .stdin
        .take()
        .expect("hook stdin")
        .write_all(payload.to_string().as_bytes())
        .expect("hook payload");
    let deadline = Instant::now() + HOOK_DEADLINE;
    loop {
        if let Some(status) = child.try_wait().expect("hook status") {
            assert!(status.success(), "Pi session-start hook failed: {status}");
            return;
        }
        if Instant::now() >= deadline {
            child.kill().expect("hook kill after deadline");
            child.wait().expect("hook reap after deadline");
            panic!("Pi session-start hook exceeded {HOOK_DEADLINE:?}");
        }
        std::thread::sleep(HOOK_POLL_INTERVAL);
    }
}

fn record(repo: &TempRepo, trusted: bool, tools_verified: bool) -> PathBuf {
    let session = repo.path().join("pi-session.jsonl");
    let extension =
        fs::read_to_string(repo.path().join(".pi/extensions/lgtm.ts")).expect("extension");
    let extension_digest = extension
        .lines()
        .find_map(|line| line.strip_prefix("const TEMPLATE_DIGEST = "))
        .and_then(|value| value.strip_suffix(';'))
        .and_then(|value| serde_json::from_str::<String>(value).ok())
        .expect("template digest");
    let binary_digest = extension
        .lines()
        .find_map(|line| line.strip_prefix("const BINARY_DIGEST = "))
        .and_then(|value| value.strip_suffix(';'))
        .and_then(|value| serde_json::from_str::<String>(value).ok())
        .expect("binary digest");
    let marker = json!({
        "id": "leaf",
        "customType": "lgtm-runtime",
        "data": {
            "nonce": "nonce",
            "extensionDigest": extension_digest,
            "binaryDigest": binary_digest,
            "scope": "project",
            "sessionId": "session"
        }
    });
    let prefix = "{\"id\":\"old\",\"customType\":\"lgtm\",\"data\":{\"reason\":\"old\"}}\n";
    fs::write(&session, format!("{prefix}{marker}\n")).expect("session fixture writes");
    run_pi_session_start_hook(
        repo,
        &json!({
            "type": "session_start",
            "scope": "project",
            "trusted": trusted,
            "toolContractsVerified": tools_verified,
            "piVersion": PI_VERSION,
            "sessionFile": session,
            "sessionEntryId": "leaf",
            "runtimeNonce": "nonce",
            "binaryDigest": binary_digest,
            "runtimeMarkerPosition": 57,
            "sessionId": "session"
        }),
    );
    session
}

#[test]
fn state_precedence_distinguishes_presence_trust_and_tools() {
    let absent = TempRepo::new();
    assert_eq!(
        assess_at(absent.path(), None, now_ms()).state,
        PiEnforcementState::NotInstalled
    );

    let malformed = TempRepo::new();
    malformed.write(
        ".pi/extensions/lgtm.ts",
        "// lgtm-pi-extension: v1\n// lgtm-pi-scope: project\n",
    );
    assert_eq!(
        assess_at(malformed.path(), None, now_ms()).state,
        PiEnforcementState::InstalledUnloadable
    );

    let installed = TempRepo::new();
    init_project(&installed);
    assert_eq!(
        assess_at(installed.path(), None, now_ms()).state,
        PiEnforcementState::StaleUnverified
    );

    let untrusted = TempRepo::new();
    init_project(&untrusted);
    record(&untrusted, false, true);
    assert_eq!(
        assess_at(untrusted.path(), None, now_ms()).state,
        PiEnforcementState::ProjectUntrusted
    );

    let unverified_tools = TempRepo::new();
    init_project(&unverified_tools);
    record(&unverified_tools, true, false);
    assert_eq!(
        assess_at(unverified_tools.path(), None, now_ms()).state,
        PiEnforcementState::ToolContractUnverified
    );
}

#[test]
fn valid_runtime_attestation_remains_active_after_hours_and_days() {
    let repo = TempRepo::new();
    init_project(&repo);
    record(&repo, true, true);
    let attestation: lgtm::pi_state::PiAttestation =
        serde_json::from_str(&repo.read(".lgtm/evidence/pi-attestation.json"))
            .expect("recorded attestation");
    for elapsed_ms in [
        0,
        10 * 60 * 1000 + 1,
        6 * 60 * 60 * 1000,
        7 * 24 * 60 * 60 * 1000,
    ] {
        let report = assess_at(repo.path(), None, attestation.recorded_at_ms + elapsed_ms);
        assert_eq!(
            report.state,
            PiEnforcementState::Active,
            "{elapsed_ms} ms: {report:?}"
        );
    }
}

#[test]
fn future_runtime_attestation_remains_unverified() {
    let repo = TempRepo::new();
    init_project(&repo);
    record(&repo, true, true);
    let attestation: lgtm::pi_state::PiAttestation =
        serde_json::from_str(&repo.read(".lgtm/evidence/pi-attestation.json"))
            .expect("recorded attestation");
    assert_eq!(
        assess_at(repo.path(), None, attestation.recorded_at_ms - 1).state,
        PiEnforcementState::StaleUnverified
    );
}

#[cfg(unix)]
#[test]
fn replacing_attested_executable_bytes_downgrades_active_state() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    let binary = repo.path().join("fake-lgtm");
    fs::copy(env!("CARGO_BIN_EXE_lgtm"), &binary).expect("binary copy");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).expect("binary mode");
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("LGTM_HOOK_BINARY", &binary)
        .env("HOME", repo.path())
        .output()
        .expect("Pi init runs");
    assert!(output.status.success(), "Pi init failed: {output:?}");
    record(&repo, true, true);
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::Active
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&binary)
        .expect("binary remains writable")
        .write_all(b"changed")
        .expect("binary replacement writes");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::StaleUnverified
    );
}

#[test]
fn session_identity_prevents_session_b_from_inheriting_session_a_state() {
    let repo = TempRepo::new();
    init_project(&repo);
    let session = record(&repo, true, true);
    let marker = repo
        .read("pi-session.jsonl")
        .replace("\"sessionId\":\"session\"", "\"sessionId\":\"session-b\"");
    fs::write(&session, marker).expect("session B fixture");
    let binary_digest = repo
        .read(".pi/extensions/lgtm.ts")
        .lines()
        .find_map(|line| line.strip_prefix("const BINARY_DIGEST = "))
        .and_then(|value| value.strip_suffix(';'))
        .and_then(|value| serde_json::from_str::<String>(value).ok())
        .expect("binary digest");
    run_pi_session_start_hook(
        &repo,
        &json!({
            "type": "session_start",
            "scope": "project",
            "trusted": true,
            "toolContractsVerified": true,
            "piVersion": PI_VERSION,
            "sessionFile": session,
            "sessionEntryId": "leaf",
            "runtimeNonce": "nonce",
            "binaryDigest": binary_digest,
            "runtimeMarkerPosition": 57,
            "sessionId": "session-b"
        }),
    );
    assert_eq!(
        lgtm::pi_state::assess_at_for_session(repo.path(), None, now_ms(), Some("session-a")).state,
        PiEnforcementState::StaleUnverified
    );
    assert_eq!(
        lgtm::pi_state::assess_at_for_session(repo.path(), None, now_ms(), Some("session-b")).state,
        PiEnforcementState::Active
    );
}

#[test]
fn attestation_state_registers_inside_the_test_repo_home_only() {
    let repo = TempRepo::new();
    init_project(&repo);
    // Remove init's record so it cannot mask a leak from the attestation hook.
    fs::remove_dir_all(repo.path().join(".local/state/lgtm/pi-installations"))
        .expect("remove init registration");
    let _ = record(&repo, true, true);
    assert!(
        repo.exists(".lgtm/evidence/pi-attestation.json"),
        "attestation must persist inside the test repo"
    );
    assert!(
        repo.exists(".local/state/lgtm/pi-installations"),
        "verified Pi registration must land in the test repo HOME"
    );
    let repo_path = repo.path().to_path_buf();
    drop(repo);
    assert!(
        !repo_path.exists(),
        "dropping the test repo must remove the registered Pi state"
    );
}

#[test]
fn position_proof_accepts_a_session_file_larger_than_five_mib() {
    let repo = TempRepo::new();
    init_project(&repo);
    let session = record(&repo, true, true);
    let mut suffix = Vec::with_capacity(5 * 1024 * 1024 + 1024);
    while suffix.len() <= 5 * 1024 * 1024 {
        suffix.extend_from_slice(b"{\"type\":\"message\"}\n");
    }
    fs::OpenOptions::new()
        .append(true)
        .open(&session)
        .expect("session append")
        .write_all(&suffix)
        .expect("large suffix");
    assert!(fs::metadata(&session).expect("session metadata").len() > 5 * 1024 * 1024);
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::Active
    );
    fs::OpenOptions::new()
        .append(true)
        .open(&session)
        .expect("session append")
        .write_all(
            b"{\"id\":\"late-failure\",\"customType\":\"lgtm\",\"data\":{\"reason\":\"timeout\"}}\n",
        )
        .expect("late failure entry");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::StaleUnverified
    );
}

#[test]
fn oversized_runtime_marker_line_is_rejected_before_unbounded_read() {
    let repo = TempRepo::new();
    init_project(&repo);
    let session = record(&repo, true, true);
    let oversized = format!(
        "{{\"id\":\"old\",\"customType\":\"lgtm\",\"data\":{{\"reason\":\"old\"}}}}\n{{\"id\":\"leaf\",\"customType\":\"lgtm-runtime\",\"data\":{{\"nonce\":\"nonce\",\"extensionDigest\":\"x\",\"binaryDigest\":\"{}\",\"scope\":\"project\",\"sessionId\":\"session\",\"padding\":\"{}\"}}}}\n",
        "0".repeat(64),
        "x".repeat(300 * 1024)
    );
    fs::write(&session, oversized).expect("oversized marker fixture");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::StaleUnverified
    );
}

#[test]
fn active_requires_attested_session_and_downgrades_after_native_failure_entry() {
    let repo = TempRepo::new();
    init_project(&repo);
    let session = record(&repo, true, true);
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::Active
    );

    fs::OpenOptions::new()
        .append(true)
        .open(&session)
        .expect("session remains appendable")
        .write_all(
            b"{\"id\":\"failure\",\"customType\":\"lgtm\",\"data\":{\"reason\":\"timeout\"}}\n",
        )
        .expect("failure entry appends");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::StaleUnverified
    );
}

#[test]
fn global_attestation_wins_when_project_and_global_extensions_exist() {
    let root = TempRepo::new();
    init_project(&root);
    let home = TempRepo::new();
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "-g"])
        .current_dir(root.path())
        .env("HOME", home.path())
        .env("LGTM_HOOK_BINARY", env!("CARGO_BIN_EXE_lgtm"))
        .output()
        .expect("global Pi init runs");
    assert!(output.status.success(), "global Pi init failed: {output:?}");
    let extension = home.read(".pi/agent/extensions/lgtm.ts");
    let digest = extension
        .lines()
        .find_map(|line| line.strip_prefix("const TEMPLATE_DIGEST = "))
        .and_then(|value| value.strip_suffix(';'))
        .and_then(|value| serde_json::from_str::<String>(value).ok())
        .expect("global template digest");
    let binary_digest = extension
        .lines()
        .find_map(|line| line.strip_prefix("const BINARY_DIGEST = "))
        .and_then(|value| value.strip_suffix(';'))
        .and_then(|value| serde_json::from_str::<String>(value).ok())
        .expect("global binary digest");
    let session = root.path().join("global-session.jsonl");
    fs::write(
        &session,
        format!(
            "{{\"id\":\"global-leaf\",\"customType\":\"lgtm-runtime\",\"data\":{{\"nonce\":\"global-nonce\",\"extensionDigest\":\"{digest}\",\"binaryDigest\":\"{binary_digest}\",\"scope\":\"global\",\"sessionId\":\"global-session\"}}}}\n"
        ),
    )
    .expect("global session fixture");
    let payload = serde_json::json!({
        "type": "session_start",
        "scope": "global",
        "trusted": true,
        "toolContractsVerified": true,
        "piVersion": PI_VERSION,
        "sessionFile": session,
        "sessionEntryId": "global-leaf",
        "runtimeNonce": "global-nonce",
        "binaryDigest": binary_digest,
        "runtimeMarkerPosition": 0,
        "sessionId": "global-session"
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["hook", "session-start", "--adapter", "pi"])
        .current_dir(root.path())
        .env("HOME", home.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("global attestation hook starts");
    child
        .stdin
        .take()
        .expect("hook stdin")
        .write_all(payload.to_string().as_bytes())
        .expect("hook payload");
    let result = child.wait_with_output().expect("hook exits");
    assert!(
        result.status.success(),
        "global attestation failed: {result:?}"
    );
    let report = assess_at(root.path(), Some(home.path()), now_ms());
    assert_eq!(report.scope.as_deref(), Some("global"));
    assert_eq!(report.state, PiEnforcementState::Active, "{report:?}");
}

#[test]
fn global_scope_is_reported_without_project_extension() {
    let root = TempRepo::new();
    let home = TempRepo::new();
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "-g"])
        .current_dir(root.path())
        .env("HOME", home.path())
        .env("LGTM_HOOK_BINARY", env!("CARGO_BIN_EXE_lgtm"))
        .output()
        .expect("global Pi init runs");
    assert!(output.status.success(), "global Pi init failed: {output:?}");
    let report = assess_at(root.path(), Some(home.path()), now_ms());
    assert_eq!(report.scope.as_deref(), Some("global"));
    assert_eq!(report.state, PiEnforcementState::StaleUnverified);
}

#[test]
fn edited_owned_extension_is_not_runtime_valid() {
    let repo = TempRepo::new();
    init_project(&repo);
    record(&repo, true, true);
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::Active
    );
    let path = repo.path().join(".pi/extensions/lgtm.ts");
    let edited = repo.read(".pi/extensions/lgtm.ts").replace(
        "findInitializedRoot(cwd)",
        "findInitializedRoot(cwd) /* edited */",
    );
    fs::write(&path, edited).expect("edit extension");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::InstalledUnloadable
    );
}

#[test]
fn edited_project_extension_does_not_shadow_valid_global_extension() {
    let root = TempRepo::new();
    init_project(&root);
    let home = TempRepo::new();
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "-g"])
        .current_dir(root.path())
        .env("HOME", home.path())
        .env("LGTM_HOOK_BINARY", env!("CARGO_BIN_EXE_lgtm"))
        .output()
        .expect("global Pi init runs");
    assert!(output.status.success(), "global Pi init failed: {output:?}");
    let edited = root.read(".pi/extensions/lgtm.ts").replace(
        "findInitializedRoot(cwd)",
        "findInitializedRoot(cwd) /* edited */",
    );
    root.write(".pi/extensions/lgtm.ts", &edited);
    let report = assess_at(root.path(), Some(home.path()), now_ms());
    assert_eq!(report.scope.as_deref(), Some("global"));
    assert_eq!(report.state, PiEnforcementState::StaleUnverified);
}

#[test]
fn missing_policy_prevents_pi_attestation_persistence() {
    for missing in [".lgtm/config.json", ".lgtm/execpolicy.json"] {
        let repo = TempRepo::new();
        init_project(&repo);
        let session = repo.path().join("missing-policy-session.jsonl");
        fs::write(
            &session,
            "{\"id\":\"leaf\",\"customType\":\"lgtm-runtime\",\"data\":{\"nonce\":\"nonce\",\"scope\":\"project\"}}\n",
        )
        .expect("session fixture");
        fs::remove_file(repo.path().join(missing)).expect("remove policy fixture");
        record_attestation(
            repo.path(),
            &json!({
                "scope": "project",
                "trusted": true,
                "toolContractsVerified": true,
                "piVersion": PI_VERSION,
                "sessionFile": session,
                "sessionEntryId": "leaf",
                "runtimeNonce": "nonce"
            }),
        )
        .expect_err("missing policy must not persist attestation");
        assert!(!repo.exists(".lgtm/evidence/pi-attestation.json"));
    }
}

#[test]
fn schema_invalid_json_policy_downgrades_existing_pi_attestation() {
    let repo = TempRepo::new();
    init_project(&repo);
    record(&repo, true, true);
    repo.write(
        ".lgtm/config.json",
        r#"{"version":"2","profile":"default","workspaces":[]}"#,
    );
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::StaleUnverified
    );
}

#[test]
fn caller_flags_without_runtime_marker_remain_stale() {
    let repo = TempRepo::new();
    init_project(&repo);
    let session = repo.path().join("unmarked-session.jsonl");
    fs::write(&session, "{\"id\":\"leaf\",\"type\":\"message\"}\n").expect("session");
    record_attestation(
        repo.path(),
        &json!({
            "scope": "project",
            "trusted": true,
            "toolContractsVerified": true,
            "piVersion": PI_VERSION,
            "sessionFile": session,
            "sessionEntryId": "leaf",
            "runtimeNonce": "caller-supplied"
        }),
    )
    .expect_err("attestation requires the runtime marker before persistence");
    assert!(!repo.exists(".lgtm/evidence/pi-attestation.json"));
}

#[test]
fn user_project_file_does_not_shadow_valid_global_extension() {
    let root = TempRepo::new();
    let home = TempRepo::new();
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "-g"])
        .current_dir(root.path())
        .env("HOME", home.path())
        .env("LGTM_HOOK_BINARY", env!("CARGO_BIN_EXE_lgtm"))
        .output()
        .expect("global Pi init runs");
    assert!(output.status.success(), "global Pi init failed: {output:?}");
    root.write(
        ".pi/extensions/lgtm.ts",
        "export default function user() {}\n",
    );
    let report = assess_at(root.path(), Some(home.path()), now_ms());
    assert_eq!(report.scope.as_deref(), Some("global"));
    assert_eq!(report.state, PiEnforcementState::StaleUnverified);
}

#[test]
fn unknown_attestation_schema_is_stale() {
    let repo = TempRepo::new();
    init_project(&repo);
    let _ = record(&repo, true, true);
    let path = repo.path().join(".lgtm/evidence/pi-attestation.json");
    let changed = repo
        .read(".lgtm/evidence/pi-attestation.json")
        .replace("\"schema_version\": 1", "\"schema_version\": 999");
    fs::write(path, changed).expect("mutate attestation schema");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::StaleUnverified
    );
}

#[cfg(unix)]
#[test]
fn non_executable_embedded_binary_is_unloadable() {
    let repo = TempRepo::new();
    let binary = repo.path().join("fake-lgtm");
    fs::write(&binary, "#!/bin/sh\n").expect("binary fixture");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).expect("binary mode");
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("LGTM_HOOK_BINARY", &binary)
        .env("HOME", repo.path())
        .output()
        .expect("Pi init runs");
    assert!(output.status.success(), "Pi init failed: {output:?}");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o644)).expect("binary mode");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::InstalledUnloadable
    );
}

#[test]
fn foreign_global_file_is_not_classified_as_lgtm() {
    let root = TempRepo::new();
    let home = TempRepo::new();
    home.write(
        ".pi/agent/extensions/lgtm.ts",
        "export default function user() {}\n",
    );
    assert_eq!(
        assess_at(root.path(), Some(home.path()), now_ms()).state,
        PiEnforcementState::NotInstalled
    );
}

#[cfg(unix)]
#[test]
fn attestation_file_is_private() {
    let repo = TempRepo::new();
    init_project(&repo);
    let _ = record(&repo, true, true);
    let mode = fs::metadata(repo.path().join(".lgtm/evidence/pi-attestation.json"))
        .expect("attestation metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn symlinked_attestation_or_extension_never_becomes_active() {
    use std::os::unix::fs::symlink;

    let repo = TempRepo::new();
    init_project(&repo);
    let target = repo.path().join("real-extension.ts");
    fs::copy(repo.path().join(".pi/extensions/lgtm.ts"), &target).expect("copy extension");
    fs::remove_file(repo.path().join(".pi/extensions/lgtm.ts")).expect("remove extension");
    symlink(&target, repo.path().join(".pi/extensions/lgtm.ts")).expect("symlink extension");
    assert_eq!(
        assess_at(repo.path(), None, now_ms()).state,
        PiEnforcementState::InstalledUnloadable
    );
}

// Runs the generated extension against a session manager that, like Pi, writes
// the session file only once a conversation exists.
const ATTESTATION_HARNESS: &str = r#"const fs = require("node:fs"), assert = require("node:assert/strict");
const [extension, mode, binary] = process.argv.slice(2);
const source = fs.readFileSync(extension, "utf8")
  .replace(/^import \{([^\n]+)\} from "([^"]+)";$/gm, 'const {$1} = require("$2");')
  .replaceAll("new URL(import.meta.url)", JSON.stringify(extension))
  .replace("export default function lgtm", "function lgtm");
const install = new Function("require", "process", source + "\nreturn lgtm;")(require, process);
const handlers = {}, entries = [], warnings = [];
const sessionFile = process.cwd() + "/session-" + mode + ".jsonl";
const attestation = ".lgtm/evidence/pi-attestation.json";
const write = (entry) => fs.appendFileSync(sessionFile, JSON.stringify(entry) + "\n");
const startConversation = () => [{ type: "session" }, ...entries, { type: "message" }].forEach(write);
const definitions = [
  { name: "read", required: ["path"], properties: { path: { type: "string" }, offset: { type: "number" }, limit: { type: "number" } } },
  { name: "bash", required: ["command"], properties: { command: { type: "string" }, timeout: { type: "number" } } },
  { name: "write", required: ["path", "content"], properties: { path: { type: "string" }, content: { type: "string" } } },
  { name: "edit", required: ["path", "edits"], properties: { path: { type: "string" }, edits: { type: "array", items: { type: "object", required: ["oldText", "newText"], properties: { oldText: { type: "string" }, newText: { type: "string" } } } } } },
];
install({
  on: (name, handler) => { handlers[name] = handler; },
  appendEntry: (customType, data) => {
    const entry = { type: "custom", id: "e" + entries.length, customType, data };
    entries.push(entry);
    if (fs.existsSync(sessionFile)) write(entry);
  },
  getAllTools: () => definitions.map((tool) => ({ name: tool.name, sourceInfo: { source: "builtin", path: "builtin:" + tool.name }, parameters: { type: "object", required: tool.required, properties: tool.properties } })),
});
const ctx = { cwd: process.cwd(), isProjectTrusted: () => true, ui: { notify: (message) => warnings.push(message) },
  sessionManager: { getSessionId: () => mode, getSessionFile: () => mode === "no-session" ? undefined : sessionFile, getEntries: () => entries } };
const emit = (name) => handlers[name]({ toolName: "read", input: { path: "harness.cjs" }, toolCallId: "call", content: [], isError: false }, ctx);
// A bash call whose hook answers with junk, so it then runs unchecked.
const failingBash = async () => {
  process.env.FAIL_HOOK = "pre-tool-use";
  const pending = handlers.tool_call({ toolName: "bash", input: { command: "true" }, toolCallId: "bash" }, ctx);
  delete process.env.FAIL_HOOK;
  await pending;
};
const reasons = () => warnings.map((message) => /\(([a-z_]+)\)/.exec(message)?.[1] ?? message);
const attested = () => JSON.parse(fs.readFileSync(attestation, "utf8")).session_id;
const otherSessionAttests = () => {
  const other = require("node:child_process").spawnSync(process.execPath, [__filename, extension, "other", binary], { encoding: "utf8" });
  assert.equal(other.status, 0, other.stderr);
  assert.equal(attested(), "other");
};
const markers = () => entries.filter((entry) => entry.customType === "lgtm-runtime").length;
const failures = () => entries.filter((entry) => entry.customType === "lgtm").map((entry) => entry.data.reason);
(async () => {
  if (mode === "resume") startConversation();
  await emit("session_start");
  if (mode === "no-session") {
    assert.deepEqual(reasons(), ["nonzero"], "a session without a file warns at start");
    await emit("agent_settled");
    assert.deepEqual(reasons(), ["nonzero"]);
    return;
  }
  assert.deepEqual([warnings, failures()], [[], []], "startup must be quiet");
  if (mode === "resume") {
    assert.ok(fs.existsSync(attestation), "an existing session file attests at once");
    return;
  }
  assert.equal(markers(), 0, "no marker while pending");
  if (mode !== "other") assert.ok(!fs.existsSync(attestation), "a pending session is never recorded");
  if (mode === "failed-while-pending" || mode === "failed-with-file") {
    if (mode === "failed-with-file") startConversation();
    await failingBash();
    if (mode === "failed-while-pending") startConversation();
    await emit("tool_result");
    await emit("agent_settled");
    await emit("agent_settled");
    assert.deepEqual([reasons(), failures()], [["malformed_output"], ["malformed_output"]]);
    if (mode === "failed-while-pending") {
      assert.equal(markers(), 0, "a failure before attesting is never forgiven");
    } else {
      assert.deepEqual(entries.filter((entry) => entry.customType.startsWith("lgtm")).map((entry) => entry.customType),
        ["lgtm-runtime", "lgtm"], "the failure lands after the marker");
    }
    assert.ok(!fs.existsSync(attestation), "no evidence is written");
    return;
  }
  if (mode === "shared" || mode === "shared-failed") {
    startConversation();
    await emit("tool_result");
    await emit("agent_settled");
    if (mode === "shared-failed") await failingBash();
    otherSessionAttests();
    await emit("agent_settled");
    if (mode === "shared") {
      assert.deepEqual([reasons(), failures()], [[], []]);
      assert.equal(attested(), mode, "the settling session attests again");
      assert.equal(markers(), 2);
    } else {
      assert.deepEqual(reasons(), ["malformed_output", "nonzero"]);
      assert.equal(attested(), "other", "a failed session is not attested again");
      assert.equal(markers(), 1);
    }
    return;
  }
  if (mode === "other") {
    startConversation();
    await emit("tool_result");
    await emit("agent_settled");
    assert.deepEqual(reasons(), []);
    return;
  }
  if (mode === "never-written") {
    assert.equal(await emit("tool_call"), undefined);
    assert.deepEqual(warnings, [], "a tool call does not give up on the file");
    await emit("agent_settled");
    await emit("agent_settled");
    assert.deepEqual([reasons(), failures()], [["session_evidence_unavailable"], ["session_evidence_unavailable"]]);
    assert.equal(markers(), 0);
    assert.ok(!fs.existsSync(attestation));
    return;
  }
  if (mode === "changed") fs.appendFileSync(binary, '# changed\n');
  startConversation();
  const position = fs.statSync(sessionFile).size;
  const result = await emit(mode === "changed" ? "tool_call" : mode);
  if (mode !== "tool_result") assert.equal(result, undefined, "the tool event result is unchanged");
  assert.equal(markers(), 1, "the first event with a session file attests");
  await emit("tool_result");
  await emit("agent_settled");
  await emit("agent_settled");
  assert.equal(markers(), 1, "the attestation is sent once");
  if (mode === "changed") {
    assert.deepEqual(reasons(), ["nonzero"]);
    assert.ok(!fs.existsSync(attestation), "changed evidence is never recorded");
    return;
  }
  assert.deepEqual([warnings, failures()], [[], []]);
  assert.equal(JSON.parse(fs.readFileSync(attestation, "utf8")).runtime_marker_position, position);
})().catch((error) => { console.error(error); process.exitCode = 1; });
"#;

#[cfg(unix)]
fn run_attestation_case(mode: &str) -> (TempRepo, PiEnforcementState) {
    let repo = TempRepo::new();
    let binary = repo.path().join("hook-binary");
    // A small stand-in keeps the repeated executable digests fast.
    // `FAIL_HOOK` breaks one hook and delays the attestation, so that the
    // failure is always recorded while the attestation is in flight.
    let wrapper = format!(
        "#!/bin/sh\n\
         if [ -n \"$FAIL_HOOK\" ]; then\n\
         [ \"$2\" = \"$FAIL_HOOK\" ] && cat >/dev/null && echo junk && exit 0\n\
         [ \"$2\" = session-start ] && sleep 1\n\
         fi\n\
         exec '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_lgtm")
    );
    fs::write(&binary, wrapper).expect("hook wrapper");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).expect("binary mode");
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("LGTM_HOOK_BINARY", &binary)
        .env("HOME", repo.path())
        .output()
        .expect("Pi init runs");
    assert!(output.status.success(), "Pi init failed: {output:?}");
    repo.write("harness.cjs", ATTESTATION_HARNESS);
    let output = Command::new("node")
        .arg("harness.cjs")
        .arg(repo.path().join(".pi/extensions/lgtm.ts"))
        .args([mode.as_ref(), binary.as_os_str()])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("attestation harness runs");
    assert!(
        output.status.success(),
        "{mode}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let state = assess_at(repo.path(), None, now_ms()).state;
    (repo, state)
}

#[cfg(unix)]
#[test]
fn a_fresh_session_attests_quietly_once_its_session_file_exists() {
    for first_event in ["tool_call", "tool_result", "agent_settled"] {
        let (_repo, state) = run_attestation_case(first_event);
        assert_eq!(state, PiEnforcementState::Active, "{first_event}");
    }
}

#[cfg(unix)]
#[test]
fn an_existing_session_file_attests_at_session_start() {
    assert_eq!(run_attestation_case("resume").1, PiEnforcementState::Active);
}

#[cfg(unix)]
#[test]
fn missing_or_changed_evidence_warns_once_and_stays_unverified() {
    for mode in ["never-written", "no-session", "changed"] {
        let (_repo, state) = run_attestation_case(mode);
        assert_eq!(state, PiEnforcementState::StaleUnverified, "{mode}");
    }
}

#[cfg(unix)]
#[test]
fn a_failed_hook_is_never_forgiven_by_a_later_or_concurrent_attestation() {
    for mode in ["failed-while-pending", "failed-with-file"] {
        let (_repo, state) = run_attestation_case(mode);
        assert_eq!(state, PiEnforcementState::StaleUnverified, "{mode}");
    }
}

#[cfg(unix)]
#[test]
fn a_session_attests_again_after_another_one_unless_it_had_a_failure() {
    // Both end active: for `shared-failed` the file still names the other session.
    for mode in ["shared", "shared-failed"] {
        let (_repo, state) = run_attestation_case(mode);
        assert_eq!(state, PiEnforcementState::Active, "{mode}");
    }
}
