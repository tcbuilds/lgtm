use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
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

// Variables inherited from a Pi session would change what the extension and doctor see.
fn isolated(program: &str) -> Command {
    let mut command = Command::new(program);
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if text.starts_with("PI_") || text.starts_with("LGTM_PI_NONCE_") {
            command.env_remove(name);
        }
    }
    command
}

fn init_project(repo: &TempRepo) {
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
    let status = session_start_hook(repo, payload);
    assert!(status.success(), "Pi session-start hook failed: {status}");
}

fn session_start_hook(repo: &TempRepo, payload: &Value) -> ExitStatus {
    let mut child = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
            return status;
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
    let payload = attestation_payload(repo, trusted, tools_verified);
    run_pi_session_start_hook(repo, &payload);
    repo.path().join("pi-session.jsonl")
}

/// Write a session holding a runtime marker and return the matching hook payload.
fn attestation_payload(repo: &TempRepo, trusted: bool, tools_verified: bool) -> Value {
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
    json!({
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
    })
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
    let repo = TempRepo::new();
    let binary = repo.path().join("fake-lgtm");
    common::copy_executable(std::path::Path::new(env!("CARGO_BIN_EXE_lgtm")), &binary);
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
    let mut child = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
    common::write_executable(&binary, "#!/bin/sh\n");
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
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
const registry = [...definitions];
let listingFails = false, appendFails = false;
// Only the runner's own process is a worker. A test passes a foreign PID instead.
if (mode === "worker") process.env.PI_SUBAGENT_RUNNER_PID ??= String(process.pid);
const active = definitions.map((tool) => tool.name);
install({
  on: (name, handler) => { handlers[name] = handler; },
  appendEntry: (customType, data) => {
    if (appendFails && customType === "lgtm-tools") throw new Error("cannot append");
    const entry = { type: "custom", id: "e" + entries.length, customType, data };
    entries.push(entry);
    if (fs.existsSync(sessionFile)) write(entry);
  },
  getActiveTools: () => { if (listingFails || mode === "no-active-tools") throw new Error("unavailable"); return [...active]; },
  getPendingNamespaces: () => mode === "inventory" ? [{ namespace: { name: "github", description: "private" } }] : [],
  getAllTools: () => registry.map((tool) => ({ name: tool.name, exposure: tool.exposure, description: "private", sourceInfo: { source: "builtin", path: "builtin:" + tool.name }, parameters: { type: "object", required: tool.required, properties: tool.properties } })),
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
const dataOf = (customType) => entries.filter((entry) => entry.customType === customType).map((entry) => entry.data);
const markers = () => dataOf("lgtm-runtime").length;
const inventories = () => dataOf("lgtm-tools");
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
      assert.deepEqual(entries.filter((entry) => ["lgtm", "lgtm-runtime"].includes(entry.customType)).map((entry) => entry.customType),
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
      const [first, second] = inventories();
      assert.deepEqual(inventories().map((data) => data.nonce), dataOf("lgtm-runtime").map((data) => data.nonce));
      assert.equal(second.startedAtMs, first.startedAtMs, "a second marker keeps the load's start time");
      assert.equal(entries.at(-1).customType, "lgtm-tools", "the new marker is followed by its inventory");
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
  if (mode === "inventory") {
    registry.push({ name: "search", exposure: "deferred" });
    startConversation();
    await emit("tool_call");
    const [first] = inventories();
    assert.deepEqual(Object.keys(first).sort(), ["nonce", "parentSessionId", "pending", "piVersion",
      "protocolVersion", "root", "sessionId", "startedAtMs", "tools"]);
    assert.equal(first.nonce, dataOf("lgtm-runtime")[0].nonce);
    assert.deepEqual([first.protocolVersion, first.sessionId, first.parentSessionId, first.root, first.piVersion, first.pending],
      [1, mode, null, process.cwd(), null, ["github"]]);
    assert.deepEqual(first.tools, ["bash", "edit", "read", "search", "write"].map((name) =>
      ({ name, exposure: name === "search" ? "deferred" : "direct", active: name !== "search" })));
    await emit("tool_call");
    assert.equal(inventories().length, 1, "an unchanged inventory is not repeated");
    active.push("search");
    await handlers.tool_call({ toolName: "search", input: {}, toolCallId: "search" }, ctx);
    assert.equal(inventories().length, 2, "activating a tool is recorded, whichever tool is called");
    assert.equal(inventories()[1].tools.find((tool) => tool.name === "search").active, true);
    await emit("agent_settled");
    assert.equal(inventories().length, 2);
    return;
  }
  if (mode === "reload") {
    startConversation();
    await emit("tool_call");
    await emit("agent_settled");
    await new Promise((resolve) => setTimeout(resolve, 5));
    fs.rmSync(sessionFile);
    await emit("session_start");
    await emit("tool_call");
    assert.equal(inventories().length, 1, "nothing is recorded under the previous load's nonce");
    startConversation();
    await emit("tool_call");
    await emit("agent_settled");
    const [before, after] = inventories();
    assert.equal(after.nonce, dataOf("lgtm-runtime")[1].nonce);
    assert.notEqual(after.nonce, before.nonce);
    assert.ok(after.startedAtMs > before.startedAtMs, "a reload restarts the clock");
    return;
  }
  if (mode === "live-variable") {
    const live = () => process.env.LGTM_PI_NONCE_live_variable;
    const latest = () => dataOf("lgtm-runtime").at(-1).nonce;
    assert.equal(live(), undefined, "nothing is live before a marker");
    startConversation();
    await emit("tool_call");
    await emit("agent_settled");
    assert.equal(live(), latest());
    appendFails = true;
    active.pop();
    await emit("tool_call");
    assert.equal(live(), undefined, "failed writes revoke stale proof");
    appendFails = false;
    await emit("tool_call");
    assert.equal(live(), latest(), "a saved inventory restores proof");
    await emit("session_shutdown");
    assert.equal(live(), undefined, "shutdown withdraws the proof");
    await emit("session_start");
    assert.deepEqual([markers(), live()], [2, latest()]);
    fs.rmSync(".lgtm/config.json");
    await emit("session_start");
    assert.deepEqual([markers(), live()], [2, undefined], "a load that returns early is not live");
    return;
  }
  if (mode === "listing-fails") {
    startConversation();
    await emit("tool_call");
    listingFails = true;
    await emit("tool_call");
    await emit("tool_call");
    await emit("agent_settled");
    assert.equal(inventories().length, 2, "the old list is withdrawn once");
    const [listed, withdrawn] = inventories();
    assert.deepEqual(withdrawn, { ...listed, tools: null });
    listingFails = false;
    await emit("tool_call");
    assert.equal(inventories().length, 3);
    assert.deepEqual(inventories()[2], listed, "recovery records the list again");
    assert.deepEqual([warnings, failures()], [[], []]);
    return;
  }
  if (mode === "bounds") {
    while (registry.length < 512) registry.push({ name: "tool-" + registry.length });
    startConversation();
    await emit("tool_call");
    assert.equal(inventories()[0].tools.length, 512);
    registry.push({ name: "one-too-many" });
    await emit("tool_call");
    assert.equal(inventories()[1].tools, null, "an oversized list is withheld whole");
    await emit("agent_settled");
    return;
  }
  if (mode === "no-active-tools" || mode === "worker") {
    startConversation();
    assert.equal(await emit("tool_call"), undefined);
    await emit("tool_result");
    await emit("agent_settled");
    assert.deepEqual([warnings, failures()], [[], []]);
    assert.equal(inventories().length, mode === "worker" ? 1 : 0);
    assert.ok(fs.existsSync(attestation));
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
    run_harness(mode, &[])
}

#[cfg(unix)]
fn run_harness(mode: &str, variables: &[(&str, &str)]) -> (TempRepo, PiEnforcementState) {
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
    common::write_executable(&binary, &wrapper);
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("LGTM_HOOK_BINARY", &binary)
        .env("HOME", repo.path())
        .output()
        .expect("Pi init runs");
    assert!(output.status.success(), "Pi init failed: {output:?}");
    repo.write("harness.cjs", ATTESTATION_HARNESS);
    let output = isolated("node")
        .arg("harness.cjs")
        .arg(repo.path().join(".pi/extensions/lgtm.ts"))
        .args([mode.as_ref(), binary.as_os_str()])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .envs(variables.iter().copied())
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

#[cfg(unix)]
#[test]
fn the_tool_inventory_holds_only_names_and_states_and_is_appended_on_change() {
    run_attestation_case("inventory");
}

#[cfg(unix)]
#[test]
fn a_reload_never_records_tools_under_the_previous_nonce() {
    run_attestation_case("reload");
}

#[cfg(unix)]
#[test]
fn more_than_512_tools_records_no_list() {
    run_attestation_case("bounds");
}

#[cfg(unix)]
#[test]
fn a_host_that_cannot_list_active_tools_records_nothing_and_stays_quiet() {
    assert_eq!(
        run_attestation_case("no-active-tools").1,
        PiEnforcementState::Active
    );
}

#[cfg(unix)]
#[test]
fn the_live_nonce_variable_lasts_only_as_long_as_its_extension_load() {
    run_attestation_case("live-variable");
}

#[cfg(unix)]
#[test]
fn a_tool_list_that_can_no_longer_be_read_withdraws_the_recorded_one() {
    run_attestation_case("listing-fails");
}

const CHILD_ATTESTATION: &str = ".lgtm/evidence/pi-child-attestation.json";
const WORKER: [(&str, &str); 2] = [
    ("PI_SUBAGENT_CHILD", "1"),
    ("PI_SUBAGENT_PARENT_SESSION", "parent"),
];

#[cfg(unix)]
fn recorded_parent_session(repo: &TempRepo) -> Value {
    let session = repo.read("session-worker.jsonl");
    let entry: Value = session
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("session line"))
        .rfind(|entry| entry["customType"] == "lgtm-tools")
        .expect("tool inventory");
    entry["data"]["parentSessionId"].clone()
}

#[cfg(unix)]
#[test]
fn only_a_background_worker_links_itself_to_its_parent_session() {
    let (worker, _) = run_harness("worker", &WORKER);
    assert_eq!(recorded_parent_session(&worker), "parent");
    let link = worker.read_json(CHILD_ATTESTATION);
    assert_eq!(link["parent_session_id"], "parent");
    assert_eq!(link["attestation"]["session_id"], "worker");
    let session_file = link["attestation"]["session_file"]
        .as_str()
        .expect("worker session file");
    assert!(session_file.ends_with("session-worker.jsonl"));
    let mode = fs::metadata(worker.path().join(CHILD_ATTESTATION))
        .expect("worker attestation metadata")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let (other, _) = run_harness("worker", &WORKER[1..]);
    assert_eq!(recorded_parent_session(&other), Value::Null);
    assert!(!other.exists(CHILD_ATTESTATION));
}

#[cfg(unix)]
#[test]
fn a_pi_started_from_a_worker_shell_is_not_linked_to_the_parent() {
    // No live process has PID 0, so the runner is always another process.
    let mut inherited = WORKER.to_vec();
    inherited.push(("PI_SUBAGENT_RUNNER_PID", "0"));
    let (shell, _) = run_harness("worker", &inherited);
    assert_eq!(recorded_parent_session(&shell), Value::Null);
    assert!(!shell.exists(CHILD_ATTESTATION));
}

#[cfg(unix)]
#[test]
fn an_invalid_parent_id_or_linked_worker_file_changes_no_worker_evidence() {
    let repo = TempRepo::new();
    init_project(&repo);
    let mut payload = attestation_payload(&repo, true, true);
    payload["parentSessionId"] = json!("p".repeat(256));
    run_pi_session_start_hook(&repo, &payload);
    let evidence = || {
        [
            repo.read(".lgtm/evidence/pi-attestation.json"),
            repo.read(CHILD_ATTESTATION),
        ]
    };
    let before = evidence();
    for invalid in [json!(""), json!("p".repeat(257)), json!(7)] {
        payload["parentSessionId"] = invalid.clone();
        assert!(
            !session_start_hook(&repo, &payload).success(),
            "{invalid} was accepted"
        );
        assert_eq!(evidence(), before, "{invalid} changed evidence");
    }

    let target = repo.path().join("link-target.json");
    fs::write(&target, "untouched").expect("link target");
    let worker_file = repo.path().join(CHILD_ATTESTATION);
    fs::remove_file(&worker_file).expect("remove worker attestation");
    std::os::unix::fs::symlink(&target, &worker_file).expect("symlink worker attestation");
    payload["parentSessionId"] = json!("parent");
    run_pi_session_start_hook(&repo, &payload);
    assert_eq!(repo.read("link-target.json"), "untouched");
    assert!(
        fs::symlink_metadata(&worker_file)
            .expect("worker link")
            .is_symlink()
    );
}

// The nonce a still running extension would hold for this session.
#[cfg(unix)]
fn live_variable(repo: &TempRepo, session_id: &str) -> (String, String) {
    let nonce = repo
        .read(&format!("session-{session_id}.jsonl"))
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("session line"))
        .rfind(|entry| entry["customType"] == "lgtm-runtime")
        .and_then(|marker| marker["data"]["nonce"].as_str().map(str::to_owned))
        .expect("runtime marker nonce");
    let id = session_id.replace(|character: char| !character.is_ascii_alphanumeric(), "_");
    (format!("LGTM_PI_NONCE_{id}"), nonce)
}

#[cfg(unix)]
fn doctor_in_session(repo: &TempRepo, session_id: &str, live: Option<(String, String)>) -> String {
    // An empty PATH keeps the report independent of the tools installed here.
    let output = isolated(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .envs(live)
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .env("PATH", repo.path().join("no-tools"))
        .env("PI_SESSION_ID", session_id)
        .env(
            "PI_SESSION_FILE",
            repo.path().join(format!("session-{session_id}.jsonl")),
        )
        .output()
        .expect("doctor runs");
    assert!(output.status.success(), "doctor failed: {output:?}");
    String::from_utf8(output.stdout).expect("doctor prints UTF-8")
}

#[cfg(unix)]
#[test]
fn doctor_reports_the_access_the_extension_recorded_for_its_session() {
    let (repo, _) = run_attestation_case("inventory");
    let report = doctor_in_session(&repo, "inventory", Some(live_variable(&repo, "inventory")));
    for expected in [
        "runtime tool access (Pi version unknown, this session; access only, not command health):\n",
        "\n  active: bash, edit, read, search, write\n",
        "\n  still connecting: github\n",
        "\nbackground worker access: UNVERIFIED (no background worker is recorded",
    ] {
        assert!(report.contains(expected), "{expected:?} in {report}");
    }

    let (worker, _) = run_harness("worker", &WORKER);
    let report = doctor_in_session(&worker, "worker", Some(live_variable(&worker, "worker")));
    for expected in [
        "runtime tool access (",
        "\nbackground worker access: UNVERIFIED (this session is itself a background worker)",
    ] {
        assert!(report.contains(expected), "{expected:?} in {report}");
    }
}

#[cfg(unix)]
#[test]
fn doctor_distrusts_a_complete_session_file_without_a_live_extension() {
    let (repo, _) = run_attestation_case("inventory");
    let report = doctor_in_session(&repo, "inventory", None);
    let expected = "runtime tool access: UNVERIFIED (the LGTM extension is not active in this session's process)";
    assert!(report.contains(expected), "{expected:?} in {report}");
    assert!(!report.contains("\n  active: "), "{report}");
}
