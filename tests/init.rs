//! Integration tests for `lgtm init`.
//!
//! Each test runs the compiled binary inside a throwaway temporary directory so
//! filesystem effects are exercised end to end without touching the repo. The
//! temp directory is created with a process- and counter-unique name and removed
//! on drop so tests stay isolated and leave no residue. It is also the child
//! `HOME`, so registration-capable commands record their installation under the
//! temp root instead of the developer's real installation registry.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod common;
use common::{TempRepo, bounded_output};

fn rust_rule_backup_path(contents: &str) -> String {
    format!(
        ".claude/rules/rust.md.{:x}.bak",
        Sha256::digest(contents.as_bytes())
    )
}

/// Run `lgtm init` with the temp directory as its working directory.
fn run_init(repo: &TempRepo) -> std::process::Output {
    bounded_output(
        Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["init", "--accept-guesses"])
            .current_dir(repo.path())
            .env("HOME", repo.path()),
    )
}

/// Run `lgtm init` for Claude alone, for cases about that selection.
fn run_init_claude(repo: &TempRepo) -> std::process::Output {
    bounded_output(
        Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["init", "--agent", "claude", "--accept-guesses"])
            .current_dir(repo.path())
            .env("HOME", repo.path()),
    )
}

fn run_init_dry_run(repo: &TempRepo) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--dry-run"])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("lgtm init dry-run should execute")
}

fn run_init_codex(repo: &TempRepo) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "codex", "--accept-guesses"])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("Codex init should execute")
}

fn run_init_pi(repo: &TempRepo) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("PI_SUBAGENT_EXTRA_AGENT_DIRS")
        .output()
        .expect("Pi init should execute")
}

fn run_init_pi_dry_run(repo: &TempRepo) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--dry-run"])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("Pi dry-run should execute")
}

fn run_migrate(repo: &TempRepo, dry_run: bool) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
    command.arg("init").arg("--migrate-config");
    if dry_run {
        command.arg("--dry-run");
    }
    command
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("lgtm config migration should execute")
}

#[test]
fn fresh_python_repo_creates_all_files() {
    let repo = TempRepo::new();
    repo.write(
        "pyproject.toml",
        "[tool.ruff]\nline-length = 88\n\n[tool.pytest.ini_options]\nminversion = \"7.0\"\n",
    );

    let output = run_init(&repo);
    assert!(output.status.success(), "init must succeed on a fresh repo");

    assert!(repo.exists(".lgtm/config.json"), "config must be written");
    assert!(repo.exists(".lgtm/evidence"), "evidence dir must exist");
    assert!(repo.exists(".gitignore"), "gitignore must exist");
    assert!(
        repo.exists(".claude/settings.json"),
        "settings must be written"
    );

    let config = repo.read_json(".lgtm/config.json");
    assert_eq!(config["profile"], "default");
    assert_eq!(config["version"], "2");
    let python = config["workspaces"]
        .as_array()
        .expect("workspaces")
        .iter()
        .find(|workspace| workspace["language"] == "python")
        .expect("python workspace");
    let commands = python["commands"].as_array().expect("commands");
    assert!(
        commands
            .iter()
            .any(|command| command["argv"] == serde_json::json!(["ruff", "check"])),
        "detected ruff config must yield a ruff command"
    );

    let gitignore = repo.read(".gitignore");
    assert!(
        gitignore.contains(".lgtm/evidence/"),
        "evidence dir must be gitignored"
    );

    let settings = repo.read_json(".claude/settings.json");
    for event in [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "Stop",
    ] {
        assert!(
            settings["hooks"][event].is_array(),
            "settings must wire {event}"
        );
    }
    assert_eq!(
        settings["enabledPlugins"]["rust-analyzer-lsp@claude-plugins-official"],
        json!(true)
    );
    assert!(
        settings["permissions"]["deny"]
            .as_array()
            .expect("deny permissions")
            .contains(&json!("Edit(**/settings.local.json)"))
    );
}

#[test]
fn reinit_retires_legacy_write_denies_and_keeps_owner_rules() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    repo.write(
        ".claude/settings.json",
        r#"{
  "permissions": {
    "allow": ["Write"],
    "deny": [
      "Bash(rm:*)",
      "Edit(**/*.lock)",
      "Edit(**/*.tfstate.backup)",
      "Edit(**/package-lock.json)",
      "Edit(**/settings.local.json)",
      "Write(**/*.lock)",
      "Write(**/*.tfstate.backup)",
      "Write(**/package-lock.json)",
      "Write(**/settings.local.json)",
      "Write(secrets/**)"
    ]
  }
}"#,
    );

    let output = run_init(&repo);
    assert!(output.status.success(), "{output:?}");

    let settings = repo.read_json(".claude/settings.json");
    assert_eq!(settings["permissions"]["allow"], json!(["Write"]));
    assert_eq!(
        settings["permissions"]["deny"],
        json!([
            "Bash(rm:*)",
            "Edit(**/*.lock)",
            "Edit(**/*.tfstate.backup)",
            "Edit(**/package-lock.json)",
            "Edit(**/settings.local.json)",
            "Write(secrets/**)"
        ])
    );
}

#[cfg(unix)]
#[test]
fn fresh_init_creates_private_evidence_ancestry() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    assert!(run_init(&repo).status.success(), "init must succeed");

    for path in [".lgtm", ".lgtm/evidence"] {
        let mode = std::fs::metadata(repo.path().join(path))
            .expect("evidence ancestry metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "{path} must be private");
    }
}

/// Keep an empty compatibility policy without installing command bans.
#[test]
fn fresh_init_seeds_an_empty_compatibility_execpolicy() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");

    let output = run_init(&repo);
    assert!(output.status.success(), "init must succeed on a fresh repo");
    assert!(
        repo.exists(".lgtm/execpolicy.json"),
        "a fresh repo must get its compatibility marker"
    );

    let policy = repo.read_json(".lgtm/execpolicy.json");
    let commands = policy["prohibited_commands"]
        .as_array()
        .expect("prohibited_commands array");
    assert!(commands.is_empty(), "LGTM must not seed command bans");

    let settings = repo.read_json(".claude/settings.json");
    assert_eq!(
        settings["hooks"]["PreToolUse"][0]["matcher"], "Bash|Edit|Write",
        "Bash observation must remain wired without a permission gate"
    );
}

/// Re-init must never clobber or reorder a hand-authored command policy, the
/// same guarantee `.lgtm/config.json` already carries.
#[test]
fn existing_execpolicy_is_preserved_on_reinit() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let authored = "{\"prohibited_commands\":[[\"terraform\",\"destroy\"]]}\n";
    repo.write(".lgtm/execpolicy.json", authored);

    let output = run_init(&repo);
    assert!(output.status.success(), "init must succeed");
    assert_eq!(
        repo.read(".lgtm/execpolicy.json"),
        authored,
        "a user-authored execpolicy must survive byte-for-byte"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("preserved existing .lgtm/execpolicy.json")
    );
}

/// Fresh Codex installs must not create native permission rules.
#[test]
fn codex_init_does_not_create_native_command_rules() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");

    let output = run_init_codex(&repo);
    assert!(output.status.success(), "Codex init must succeed");
    assert!(repo.exists(".lgtm/execpolicy.json"));
    assert!(!repo.exists(".codex/rules/lgtm.rules"));
}

#[test]
fn codex_init_creates_and_idempotently_merges_project_hooks() {
    let repo = TempRepo::new();
    repo.write("pyproject.toml", "[project]\nname = \"fixture\"\n");
    repo.write(
        ".codex/hooks.json",
        &serde_json::to_string_pretty(&json!({
            "permissions": {"allow": ["Bash"]},
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": "other"}]}]
            }
        }))
        .expect("fixture serializes"),
    );

    let first = run_init_codex(&repo);
    assert!(first.status.success(), "Codex init must succeed");
    let hooks = repo.read_json(".codex/hooks.json");
    assert_eq!(hooks["permissions"], json!({"allow": ["Bash"]}));
    assert_eq!(
        hooks["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "lgtm hook pre-tool-use --adapter codex"
    );
    assert_eq!(
        hooks["hooks"]["PreToolUse"][0]["matcher"],
        "^(apply_patch|Edit|Write|exec_command|unified_exec|Bash)$"
    );
    assert_eq!(
        hooks["hooks"]["PermissionRequest"][0]["hooks"][0]["command"],
        "lgtm hook permission-request --adapter codex"
    );
    assert_eq!(
        hooks["hooks"]["SubagentStart"][0]["hooks"][0]["command"],
        "lgtm hook subagent-start --adapter codex"
    );
    let first_bytes = repo.read(".codex/hooks.json");

    let second = run_init_codex(&repo);
    assert!(second.status.success(), "second Codex init must succeed");
    assert_eq!(repo.read(".codex/hooks.json"), first_bytes);
}

#[test]
fn codex_init_preserves_legacy_policy_without_generating_native_rules() {
    let repo = TempRepo::new();
    repo.write(
        ".lgtm/execpolicy.json",
        r#"{"prohibited_commands":[["git","reset","--hard"]],"prohibited_paths":["secrets/**"]}"#,
    );
    let output = run_init_codex(&repo);
    assert!(output.status.success(), "Codex init must succeed");
    assert!(!repo.exists(".codex/rules/lgtm.rules"));
    assert_eq!(
        repo.read_json(".lgtm/execpolicy.json"),
        json!({"prohibited_commands":[["git","reset","--hard"]],"prohibited_paths":["secrets/**"]})
    );
}

#[test]
fn codex_init_retires_generated_rules_even_without_a_legacy_policy() {
    let repo = TempRepo::new();
    repo.write(
        ".codex/rules/lgtm.rules",
        "# Generated by lgtm from .lgtm/execpolicy.json\nprefix_rule(pattern=[\"git\",\"reset\",\"--hard\"],decision=\"forbidden\")\n",
    );

    let cleared = run_init_codex(&repo);
    assert!(
        cleared.status.success(),
        "legacy-rule retirement must succeed"
    );
    let retired_rules = repo.read(".codex/rules/lgtm.rules");
    assert_eq!(
        retired_rules,
        "# Generated by lgtm from .lgtm/execpolicy.json\n# lgtm no longer writes Codex command bans; use `lgtm check` or CI for policy checks\n"
    );
    assert!(!retired_rules.contains("prefix_rule("));
    let stdout = String::from_utf8_lossy(&cleared.stdout);
    assert!(stdout.contains("cleared retired lgtm-generated Codex command bans"));

    let stable = run_init_codex(&repo);
    assert!(stable.status.success(), "idempotent re-init must succeed");
    assert_eq!(repo.read(".codex/rules/lgtm.rules"), retired_rules);
    assert!(
        !String::from_utf8_lossy(&stable.stdout).contains("regenerating .codex/rules/lgtm.rules")
    );
}

#[test]
fn codex_init_preserves_user_written_rules_byte_for_byte() {
    let repo = TempRepo::new();
    let authored = "# user-owned Codex rules\nprefix_rule(pattern=[\"ls\"], decision=\"allow\")\n";
    repo.write(
        ".lgtm/execpolicy.json",
        r#"{"prohibited_commands":[["git","reset","--hard"]]}"#,
    );
    repo.write(".codex/rules/lgtm.rules", authored);

    let output = run_init_codex(&repo);
    assert!(
        output.status.success(),
        "Codex init must preserve user rules"
    );
    assert_eq!(repo.read(".codex/rules/lgtm.rules"), authored);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("preserving existing "));
    assert!(stdout.contains(".codex/rules/lgtm.rules"));
    assert!(!stdout.contains("regenerating "));
}

#[test]
fn codex_hook_command_runs_from_subdirectory_without_path_lookup() {
    let repo = TempRepo::new();
    repo.write("nested/.keep", "fixture\n");
    let binary = env!("CARGO_BIN_EXE_lgtm");
    let output = Command::new(binary)
        .args(["init", "--agent", "codex", "--accept-guesses"])
        .env("LGTM_HOOK_BINARY", binary)
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("Codex init should execute");
    assert!(output.status.success(), "Codex init must succeed");

    let hooks = repo.read_json(".codex/hooks.json");
    let command = hooks["hooks"]["SessionStart"][0]["hooks"][0]["command"]
        .as_str()
        .expect("session hook command");
    let argv = shlex::split(command).expect("hook command quoting");
    let mut hook = Command::new(&argv[0]);
    hook.args(&argv[1..])
        .current_dir(repo.path().join("nested"))
        .env("PATH", "/nonexistent")
        .env("HOME", repo.path());
    let mut child = hook
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("absolute hook command should launch");
    std::io::Write::write_all(
        &mut child.stdin.take().expect("hook stdin"),
        br#"{"hookEventName":"SessionStart","cwd":"."}"#,
    )
    .expect("hook payload writes");
    let result = child.wait_with_output().expect("hook completes");
    assert!(result.status.success());
    assert!(
        !result.stdout.is_empty(),
        "session hook should emit context"
    );
}

#[test]
fn init_dry_run_reports_plan_without_writing_files() {
    let repo = TempRepo::new();
    repo.write("backend/pyproject.toml", "[tool.ruff]\n");
    let output = run_init_dry_run(&repo);
    assert!(output.status.success(), "dry-run must succeed");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("dry-run: no files changed"));
    assert!(text.contains(
        "files: .lgtm/config.json, .lgtm/execpolicy.json, .gitignore, .claude/settings.json"
    ));
    assert!(!repo.exists(".lgtm/config.json"));
    assert!(!repo.exists(".lgtm/execpolicy.json"));
    assert!(!repo.exists(".claude/settings.json"));
}

#[test]
fn init_accepts_declared_pytest_without_guessing_other_tools() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "pytest\n");
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("init")
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("init executes");
    assert!(
        output.status.success(),
        "declared pytest should be accepted"
    );
    let config = repo.read_json(".lgtm/config.json");
    assert_eq!(
        config["workspaces"][0]["commands"][0]["argv"],
        json!(["pytest"])
    );
}

#[test]
fn migrate_config_backs_up_v1_and_writes_validated_v2() {
    let repo = TempRepo::new();
    let original = r#"{
  "version": "1",
  "profile": "strict",
  "languages": ["python"],
  "required_commands": {"python": ["uv run pytest"]},
  "disabled_rules": ["example"],
  "severity_overrides": {"example": "warning"}
}"#;
    repo.write(".lgtm/config.json", original);
    let output = run_migrate(&repo, false);
    assert!(output.status.success(), "migration must succeed");
    assert_eq!(repo.read(".lgtm/config.v1.bak.json"), original);
    let config = repo.read_json(".lgtm/config.json");
    assert_eq!(config["version"], "2");
    assert_eq!(
        config["workspaces"][0]["commands"][0]["argv"],
        serde_json::json!(["uv", "run", "pytest"])
    );
    assert_eq!(config["disabled_rules"], serde_json::json!(["example"]));
}

#[test]
fn migrate_config_dry_run_preserves_v1_bytes() {
    let repo = TempRepo::new();
    let original = r#"{"version":"1","required_commands":{"python":["pytest"]}}"#;
    repo.write(".lgtm/config.json", original);
    let output = run_migrate(&repo, true);
    assert!(output.status.success(), "migration dry-run must succeed");
    assert_eq!(repo.read(".lgtm/config.json"), original);
    assert!(!repo.exists(".lgtm/config.v1.bak.json"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("dry-run: no files changed"));
}

#[test]
fn init_reports_nested_workspaces_without_executing_commands() {
    let repo = TempRepo::new();
    repo.write("backend/pyproject.toml", "[tool.ruff]\n");
    repo.write(
        "frontend/package.json",
        "{\"scripts\":{\"lint\":\"eslint .\"}}\n",
    );

    let output = run_init(&repo);
    assert!(
        output.status.success(),
        "init must discover nested workspaces"
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("workspaces: 2"));
    assert!(text.contains("backend (python) cwd=backend"));
    assert!(text.contains("frontend (typescript) cwd=frontend"));
}

#[test]
fn uv_repo_gets_uv_pytest_while_plain_repo_gets_bare_pytest() {
    let uv_repo = TempRepo::new();
    uv_repo.write("pyproject.toml", "[tool.pytest.ini_options]\n");
    uv_repo.write("uv.lock", "version = 1\n");
    assert!(run_init(&uv_repo).status.success());
    assert_eq!(
        uv_repo.read_json(".lgtm/config.json")["workspaces"][0]["commands"][0]["argv"],
        serde_json::json!(["uv", "run", "pytest"])
    );

    let plain_repo = TempRepo::new();
    plain_repo.write("pyproject.toml", "[tool.pytest.ini_options]\n");
    assert!(run_init(&plain_repo).status.success());
    assert_eq!(
        plain_repo.read_json(".lgtm/config.json")["workspaces"][0]["commands"][0]["argv"],
        serde_json::json!(["pytest"])
    );
}

#[test]
fn merge_preserves_existing_unrelated_hook() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    repo.write(
        ".claude/settings.json",
        r#"{
  "permissions": {"allow": ["Bash(ls:*)"]},
  "hooks": {
    "SessionStart": [
      {"hooks": [{"type": "command", "command": "echo existing"}]}
    ]
  }
}"#,
    );

    let output = run_init(&repo);
    assert!(output.status.success(), "init must succeed when merging");

    let settings = repo.read_json(".claude/settings.json");
    assert_eq!(
        settings["permissions"]["allow"],
        serde_json::json!(["Bash(ls:*)"]),
        "unrelated settings must be preserved"
    );

    let session_start = settings["hooks"]["SessionStart"]
        .as_array()
        .expect("SessionStart array");
    assert_eq!(
        session_start.len(),
        2,
        "pre-existing hook kept and lgtm entry added"
    );
    let commands: Vec<&str> = session_start
        .iter()
        .filter_map(|entry| entry["hooks"][0]["command"].as_str())
        .collect();
    assert!(commands.contains(&"echo existing"));
    assert!(commands.contains(&"lgtm hook session-start"));
}

#[test]
fn double_init_does_not_duplicate_entries() {
    let repo = TempRepo::new();
    repo.write("pyproject.toml", "[tool.pytest.ini_options]\n");

    assert!(run_init(&repo).status.success(), "first init must succeed");
    let first_settings = repo.read(".claude/settings.json");
    let first_gitignore = repo.read(".gitignore");

    assert!(run_init(&repo).status.success(), "second init must succeed");
    let second_settings = repo.read(".claude/settings.json");
    let second_gitignore = repo.read(".gitignore");

    assert_eq!(
        first_settings, second_settings,
        "re-running init must not change settings.json"
    );
    assert_eq!(
        first_gitignore, second_gitignore,
        "re-running init must not duplicate gitignore lines"
    );

    let settings = repo.read_json(".claude/settings.json");
    assert_eq!(
        settings["hooks"]["SessionStart"]
            .as_array()
            .expect("array")
            .len(),
        1,
        "idempotent merge must leave exactly one lgtm SessionStart entry"
    );
}

#[test]
fn malformed_settings_are_refused_and_untouched() {
    let repo = TempRepo::new();
    let malformed = "{ this is not valid json ]";
    repo.write(".claude/settings.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "malformed settings must cause a non-zero exit"
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr utf-8");
    assert!(
        stderr.contains("malformed"),
        "stderr must explain the malformed settings, got: {stderr}"
    );
    assert_eq!(
        repo.read(".claude/settings.json"),
        malformed,
        "malformed settings must not be overwritten"
    );
}

#[test]
fn settings_root_non_object_is_refused() {
    let repo = TempRepo::new();
    let non_object = "[1, 2, 3]";
    repo.write(".claude/settings.json", non_object);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-object settings root must cause a non-zero exit"
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr utf-8");
    assert!(
        stderr.contains("not a JSON object"),
        "stderr must explain the non-object settings, got: {stderr}"
    );
    assert_eq!(
        repo.read(".claude/settings.json"),
        non_object,
        "refused settings must not be overwritten"
    );
    assert!(
        !repo.exists(".lgtm/config.json"),
        "no writes may occur when settings validation fails"
    );
}

#[test]
fn settings_hooks_wrong_type_is_refused() {
    let repo = TempRepo::new();
    let bad_hooks = r#"{"hooks": "not an object"}"#;
    repo.write(".claude/settings.json", bad_hooks);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-object hooks value must cause a non-zero exit"
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr utf-8");
    assert!(
        stderr.contains("hooks"),
        "stderr must explain the malformed hooks value, got: {stderr}"
    );
    assert_eq!(
        repo.read(".claude/settings.json"),
        bad_hooks,
        "refused settings must not be overwritten"
    );
    assert!(
        !repo.exists(".lgtm/config.json"),
        "no writes may occur when settings validation fails"
    );
}

#[test]
fn settings_event_value_wrong_type_is_refused() {
    let repo = TempRepo::new();
    let bad_event = r#"{"hooks": {"SessionStart": "not an array"}}"#;
    repo.write(".claude/settings.json", bad_event);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-array event value must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".claude/settings.json"),
        bad_event,
        "refused settings must not be overwritten"
    );
    assert!(
        !repo.exists(".lgtm/config.json"),
        "no writes may occur when settings validation fails"
    );
}

#[test]
fn existing_lgtm_entry_with_wrong_matcher_is_corrected() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    repo.write(
        ".claude/settings.json",
        r#"{
  "hooks": {
    "PreToolUse": [
      {"matcher": "Edit|Write", "hooks": [{"type": "command", "command": "lgtm hook pre-tool-use"}]}
    ]
  }
}"#,
    );

    let output = run_init(&repo);
    assert!(
        output.status.success(),
        "init must succeed while correcting"
    );

    let settings = repo.read_json(".claude/settings.json");
    let entries = settings["hooks"]["PreToolUse"]
        .as_array()
        .expect("PreToolUse array");
    assert_eq!(
        entries.len(),
        1,
        "the existing lgtm entry must be corrected in place, not duplicated"
    );
    assert_eq!(
        entries[0]["matcher"],
        serde_json::json!("Bash|Edit|Write"),
        "the wrong matcher must be corrected to the expected value"
    );
}

#[test]
fn existing_path_qualified_lgtm_command_is_not_duplicated() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    repo.write(
        ".claude/settings.json",
        r#"{
  "hooks": {
    "Stop": [
      {"hooks": [{"type": "command", "command": "/usr/local/bin/lgtm hook stop"}]}
    ]
  }
}"#,
    );

    let output = run_init(&repo);
    assert!(output.status.success(), "init must succeed");

    let settings = repo.read_json(".claude/settings.json");
    let entries = settings["hooks"]["Stop"].as_array().expect("Stop array");
    assert_eq!(
        entries.len(),
        1,
        "a path-qualified lgtm command must be recognized and not duplicated"
    );
    assert_eq!(
        entries[0]["hooks"][0]["command"],
        serde_json::json!("/usr/local/bin/lgtm hook stop"),
        "the already-correct path-qualified entry must be left as authored"
    );
}

#[test]
fn gitignore_without_trailing_newline_gets_clean_append() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    repo.write(".gitignore", "target/");

    let output = run_init(&repo);
    assert!(
        output.status.success(),
        "init must succeed appending gitignore"
    );

    let gitignore = repo.read(".gitignore");
    assert_eq!(
        gitignore, "target/\n**/.lgtm/evidence/\n",
        "the evidence line must be appended on its own line after a missing newline"
    );
}

#[test]
fn claude_existing_as_file_errors_without_panic() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    repo.write(".claude", "this is a file, not a directory");

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "init must fail cleanly when .claude is a file, not panic"
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr utf-8");
    assert!(
        stderr.contains("init failed"),
        "stderr must report a typed init failure, got: {stderr}"
    );
}

#[test]
fn config_is_preserved_on_reinit() {
    let repo = TempRepo::new();
    repo.write("pyproject.toml", "[tool.pytest.ini_options]\n");

    assert!(run_init(&repo).status.success(), "first init must succeed");

    let mut config = repo.read_json(".lgtm/config.json");
    config["disabled_rules"] = serde_json::json!(["PY-NO-BARE-EXCEPT"]);
    config["severity_overrides"] = serde_json::json!({"PY-LINE-LENGTH": "warning"});
    repo.write(
        ".lgtm/config.json",
        &serde_json::to_string_pretty(&config).expect("config serializes"),
    );

    let output = run_init(&repo);
    assert!(output.status.success(), "re-init must succeed");

    let after = repo.read_json(".lgtm/config.json");
    assert_eq!(
        after["disabled_rules"],
        serde_json::json!(["PY-NO-BARE-EXCEPT"]),
        "user-edited disabled_rules must be preserved across re-init"
    );
    assert_eq!(
        after["severity_overrides"],
        serde_json::json!({"PY-LINE-LENGTH": "warning"}),
        "user-edited severity_overrides must be preserved across re-init"
    );
    assert!(
        after.get("languages").is_none(),
        "V2 re-init must not add legacy languages"
    );
    assert!(
        after.get("required_commands").is_none(),
        "V2 re-init must not add legacy required_commands"
    );

    let stdout = String::from_utf8(output.stdout).expect("stdout utf-8");
    assert!(
        stdout.contains("preserved existing .lgtm/config.json"),
        "summary must report that config was preserved, got: {stdout}"
    );
}

#[test]
fn v2_config_with_legacy_fields_is_repaired() {
    let repo = TempRepo::new();
    let config = r#"{
        "version": "2",
        "profile": "default",
        "workspaces": [],
        "disabled_rules": [],
        "severity_overrides": {},
        "languages": ["python"],
        "required_commands": {"python": ["pytest"]}
    }"#;
    repo.write(".lgtm/config.json", config);

    let output = run_init(&repo);
    assert!(output.status.success());
    let repaired = repo.read_json(".lgtm/config.json");
    assert!(repaired.get("languages").is_none());
    assert!(repaired.get("required_commands").is_none());
    assert!(
        String::from_utf8(output.stdout)
            .expect("stderr utf-8")
            .contains("removed obsolete V1 languages and required_commands")
    );
}

#[test]
fn v2_config_with_unrelated_unknown_field_is_refused_without_mutation() {
    let repo = TempRepo::new();
    let config = r#"{
        "version": "2",
        "profile": "default",
        "workspaces": [],
        "disabled_rules": [],
        "severity_overrides": {},
        "unexpected": true
    }"#;
    repo.write(".lgtm/config.json", config);

    let output = run_init(&repo);
    assert!(!output.status.success());
    assert_eq!(repo.read(".lgtm/config.json"), config);
    assert!(
        String::from_utf8(output.stderr)
            .expect("stderr utf-8")
            .contains("Additional properties are not allowed")
    );
}

#[test]
fn reinit_adds_missing_version_but_refuses_mismatch() {
    let repo = TempRepo::new();
    repo.write(
        ".lgtm/config.json",
        r#"{"profile":"strict","languages":[],"required_commands":{}}"#,
    );
    assert!(run_init(&repo).status.success());
    let migrated = repo.read_json(".lgtm/config.json");
    assert_eq!(migrated["version"], "2");
    assert_eq!(migrated["profile"], "strict");

    repo.write(".lgtm/config.json", r#"{"version":"3","profile":"strict"}"#);
    let before = repo.read(".lgtm/config.json");
    let output = run_init(&repo);
    assert!(!output.status.success());
    assert_eq!(repo.read(".lgtm/config.json"), before);
    assert!(
        String::from_utf8(output.stderr)
            .expect("UTF-8 stderr")
            .contains("config version mismatch")
    );
}

#[test]
fn malformed_config_is_refused_and_untouched() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = "{ not valid json";
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "malformed config must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "malformed config must not be overwritten"
    );
}

#[test]
fn config_with_wrong_typed_languages_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"languages": "python", "profile": "default"}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a wrong-typed languages field must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_non_string_language_element_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"languages": [1, 2]}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a languages array with non-string elements must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_wrong_typed_profile_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"profile": ["default"]}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-string profile must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_wrong_typed_disabled_rules_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"disabled_rules": "PY-NO-BARE-EXCEPT"}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-array disabled_rules must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_non_string_disabled_rule_element_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"disabled_rules": ["ok", 7]}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-string disabled_rules element must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_wrong_typed_severity_overrides_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"severity_overrides": ["PY-LINE-LENGTH"]}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-object severity_overrides must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_non_string_severity_value_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"severity_overrides": {"PY-LINE-LENGTH": 3}}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-string severity value must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_non_object_required_commands_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"required_commands": ["ruff check ."]}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a non-object required_commands must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_required_commands_non_array_value_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"required_commands": {"python": "ruff check ."}}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a required_commands value that is not an array must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[test]
fn config_with_required_commands_non_string_element_is_refused() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    let malformed = r#"{"required_commands": {"python": ["ruff check .", 9]}}"#;
    repo.write(".lgtm/config.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "a required_commands array with a non-string element must cause a non-zero exit"
    );
    assert_eq!(
        repo.read(".lgtm/config.json"),
        malformed,
        "a refused config must not be overwritten"
    );
}

#[cfg(unix)]
#[test]
fn reinit_preserves_existing_settings_file_mode() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");

    assert!(run_init(&repo).status.success(), "first init must succeed");

    let settings_path = repo.path().join(".claude").join("settings.json");
    std::fs::set_permissions(&settings_path, std::fs::Permissions::from_mode(0o600))
        .expect("chmod 0600 must succeed");

    repo.write(
        ".claude/settings.json",
        &format!(
            "{}\n",
            serde_json::to_string_pretty(&serde_json::json!({
                "permissions": {"allow": ["Bash(ls:*)"]}
            }))
            .expect("settings serialize")
        ),
    );
    std::fs::set_permissions(&settings_path, std::fs::Permissions::from_mode(0o600))
        .expect("re-chmod 0600 must succeed");

    let output = run_init(&repo);
    assert!(output.status.success(), "re-init must succeed and rewrite");

    let mode = std::fs::metadata(&settings_path)
        .expect("settings metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o600,
        "re-init must preserve the existing 0600 mode across the atomic rewrite"
    );
}

#[test]
fn negated_evidence_gitignore_rule_triggers_append() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");
    repo.write(".gitignore", ".lgtm/\n!.lgtm/evidence/\n");

    let output = run_init(&repo);
    assert!(
        output.status.success(),
        "init must succeed appending the evidence rule"
    );

    let gitignore = repo.read(".gitignore");
    assert_eq!(
        gitignore, ".lgtm/\n!.lgtm/evidence/\n**/.lgtm/evidence/\n",
        "a wholesale ignore later negated for evidence must get an explicit re-ignore appended"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_config_target_is_refused() {
    use std::os::unix::fs::symlink;

    let repo = TempRepo::new();
    repo.write("requirements.txt", "httpx\n");

    let outside = repo.path().join("outside-config.json");
    std::fs::write(&outside, "{}").expect("outside file writable");
    std::fs::create_dir_all(repo.path().join(".lgtm")).expect(".lgtm dir creatable");
    symlink(&outside, repo.path().join(".lgtm").join("config.json"))
        .expect("symlink should be creatable");

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "init must refuse to write through a symlinked config target"
    );
    assert_eq!(
        std::fs::read_to_string(&outside).expect("outside readable"),
        "{}",
        "the symlink target outside the intended path must be untouched"
    );
    assert!(
        !repo.exists(".gitignore"),
        "no scaffolding may be created when a target is a symlink"
    );
}

#[test]
fn repo_with_no_language_still_scaffolds() {
    let repo = TempRepo::new();

    let output = run_init(&repo);
    assert!(
        output.status.success(),
        "init must succeed with no language"
    );

    let config = repo.read_json(".lgtm/config.json");
    assert_eq!(config["workspaces"], serde_json::json!([]));
    assert!(repo.exists(".claude/settings.json"), "hooks still wired");
}

/// Run `lgtm init --rules-only` for one agent inside the temp repo.
fn run_init_rules_only(repo: &TempRepo, agent: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--rules-only", "--agent", agent])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .output()
        .expect("rules-only init should execute")
}

/// Codex does not read `.claude/rules/`, so writing only there was a silent
/// no-op dressed up as success. It must get an `AGENTS.md` it actually loads.
#[test]
fn codex_rules_only_writes_agents_md_instead_of_claude_rules() {
    let repo = TempRepo::new();

    let output = run_init_rules_only(&repo, "codex");
    assert!(output.status.success(), "rules-only init must succeed");
    assert!(
        repo.exists("AGENTS.md"),
        "Codex guidance must land in the file Codex reads"
    );
    assert!(
        !repo.exists(".claude/rules"),
        "Codex must not be given a directory it never reads"
    );

    let agents = repo.read("AGENTS.md");
    assert!(
        !agents.starts_with("---"),
        "Claude-specific paths frontmatter must be stripped"
    );
    assert!(
        !agents.contains("\npaths:\n"),
        "no template's paths frontmatter may survive concatenation"
    );
    for marker in ["# Rust", "# Python", "# TypeScript"] {
        assert!(
            agents.contains(marker),
            "every standard must be inlined; missing {marker}"
        );
    }

    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("no path-scoped rules mechanism"),
        "the lost lazy loading must be stated, not hidden"
    );
    assert!(text.contains("every Codex session"));
}

/// An existing `AGENTS.md` is repository content; rules-only must keep it, the
/// same way it keeps a locally edited rules file.
#[test]
fn codex_rules_only_keeps_an_existing_agents_md() {
    let repo = TempRepo::new();
    repo.write("AGENTS.md", "# House rules\n");

    let output = run_init_rules_only(&repo, "codex");
    assert!(output.status.success(), "rules-only init must succeed");
    assert_eq!(
        repo.read("AGENTS.md"),
        "# House rules\n",
        "a hand-authored AGENTS.md must never be clobbered"
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("kept (locally edited): AGENTS.md"));
}

#[test]
fn pi_init_merges_only_compact_guidance_and_is_idempotent() {
    let repo = TempRepo::new();
    repo.write(
        "AGENTS.md",
        "# House rules\r\n\r\nKeep this byte-for-byte.\r\n",
    );

    let first = run_init_pi(&repo);
    assert!(first.status.success(), "Pi init must succeed");
    let first_agents = repo.read("AGENTS.md");
    assert!(first_agents.contains("<!-- lgtm-pi-guidance:start -->"));
    assert!(first_agents.contains("<!-- lgtm-entry-document: standards-v1 -->"));
    assert!(first_agents.contains("# Engineering Standards"));
    assert!(
        !first_agents.contains("# Rust"),
        "Pi must not inline rule bodies"
    );
    assert!(!repo.exists(".claude/settings.json"));
    assert!(!repo.exists(".codex/hooks.json"));
    assert!(first_agents.starts_with("# House rules\r\n\r\nKeep this byte-for-byte.\r\n"));

    let second = run_init_pi(&repo);
    assert!(second.status.success(), "Pi re-init must succeed");
    assert_eq!(repo.read("AGENTS.md"), first_agents);
}

#[cfg(unix)]
#[test]
fn pi_init_installs_package_and_lsp_configuration_idempotently() {
    let repo = TempRepo::new();
    let bin = tool_path(false);

    init_pi_with_path(&repo, &bin);
    let settings = repo.read_json(".pi/settings.json");
    assert_eq!(
        settings["packages"],
        json!([
            "npm:@narumitw/pi-lsp",
            "npm:@narumitw/pi-worktree",
            "npm:@the-forge-flow/pi-rules",
            "npm:pi-ask-user",
            "npm:pi-subagents",
            "npm:pi-web-search",
            "npm:@narumitw/pi-github-pr",
            "npm:@narumitw/pi-goal",
            "npm:@upstash/context7-pi",
            "npm:pi-intercom",
            "npm:pi-execution-time"
        ])
    );
    assert_eq!(
        settings["defaultTools"],
        json!(["+codemode", "+grep", "+find", "+ls"])
    );
    let lsp = repo.read_json(".pi/pi-lsp.json");
    assert_eq!(lsp["timeout"], json!(30000));
    assert!(lsp["servers"]["rust-analyzer"].is_object());
    assert!(lsp["servers"]["typescript-language-server"].is_object());

    let settings_bytes = repo.read(".pi/settings.json");
    let lsp_bytes = repo.read(".pi/pi-lsp.json");
    init_pi_with_path(&repo, &bin);
    assert_eq!(repo.read(".pi/settings.json"), settings_bytes);
    assert_eq!(repo.read(".pi/pi-lsp.json"), lsp_bytes);
}

#[cfg(unix)]
#[test]
fn pi_init_merges_existing_package_and_lsp_configuration() {
    let repo = TempRepo::new();
    let bin = tool_path(false);
    repo.write(
        ".pi/settings.json",
        r#"{"theme":"dark","packages":["npm:@narumitw/pi-lsp@0.49.6","custom-package"]}"#,
    );
    repo.write(
        ".pi/pi-lsp.json",
        r#"{"timeout":12345,"servers":{"custom":{"command":["custom-lsp"],"extensions":[".custom"]},"rust-analyzer":{"command":["rustup","run","stable","rust-analyzer"],"extensions":[".rs"]}}}"#,
    );

    init_pi_with_path(&repo, &bin);
    let settings = repo.read_json(".pi/settings.json");
    assert_eq!(settings["theme"], json!("dark"));
    assert_eq!(
        settings["packages"]
            .as_array()
            .expect("packages")
            .iter()
            .filter(|package| package.to_string().contains("@narumitw/pi-lsp"))
            .count(),
        1
    );
    let lsp = repo.read_json(".pi/pi-lsp.json");
    assert_eq!(lsp["timeout"], json!(12345));
    assert_eq!(lsp["servers"]["custom"]["command"], json!(["custom-lsp"]));
    assert_eq!(
        lsp["servers"]["rust-analyzer"]["command"],
        json!(["rustup", "run", "stable", "rust-analyzer"])
    );
    assert!(lsp["servers"]["pyright"].is_object());
}

#[cfg(unix)]
fn marksman_route() -> serde_json::Value {
    json!({
        "command": ["marksman", "server"],
        "extensions": [".md", ".markdown"],
        "pushDiagnosticsGraceMs": 3000
    })
}

// A PATH holding nothing but stand-ins for the shipped language servers, with
// `marksman` optional, so the result does not depend on this machine.
#[cfg(unix)]
fn tool_path(with_marksman: bool) -> TempRepo {
    let shipped: serde_json::Value =
        serde_json::from_str(include_str!("../templates/pi/pi-lsp.json")).expect("LSP template");
    let bin = TempRepo::new();
    for (name, server) in shipped["servers"].as_object().expect("servers") {
        if name == "marksman" && !with_marksman {
            continue;
        }
        let program = server["command"][0].as_str().expect("program");
        bin.write_executable(program, "#!/bin/sh\n");
    }
    bin
}

#[cfg(unix)]
fn init_pi_with_path(repo: &TempRepo, bin: &TempRepo) {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .env("PATH", bin.path())
        .output()
        .expect("Pi init should execute");
    assert!(output.status.success(), "{output:?}");
}

#[cfg(unix)]
#[test]
fn pi_init_routes_only_installed_servers_and_adds_later_installs() {
    let repo = TempRepo::new();
    let bin = TempRepo::new();
    let install = |program: &str| {
        bin.write_executable(program, "#!/bin/sh\n");
    };
    let routed = || {
        let lsp = repo.read_json(".pi/pi-lsp.json");
        let servers = lsp["servers"].as_object().expect("servers").clone();
        servers.keys().cloned().collect::<Vec<_>>()
    };

    init_pi_with_path(&repo, &bin);
    assert!(!repo.exists(".pi/pi-lsp.json"), "no server, no file");

    install("ruff");
    bin.write("gopls", "not executable");
    init_pi_with_path(&repo, &bin);
    assert_eq!(routed(), ["ruff"]);

    install("pyright-langserver");
    init_pi_with_path(&repo, &bin);
    assert_eq!(routed(), ["pyright", "ruff"]);

    std::fs::remove_file(bin.path().join("ruff")).expect("uninstall");
    init_pi_with_path(&repo, &bin);
    assert_eq!(routed(), ["pyright", "ruff"], "existing routes are kept");
}

#[cfg(unix)]
#[test]
fn pi_init_routes_markdown_to_an_installed_marksman() {
    let repo = TempRepo::new();

    init_pi_with_path(&repo, &tool_path(true));

    let lsp = repo.read_json(".pi/pi-lsp.json");
    assert_eq!(lsp["servers"]["marksman"], marksman_route());
}

#[cfg(unix)]
#[test]
fn pi_init_adds_no_marksman_route_without_the_command() {
    let repo = TempRepo::new();

    init_pi_with_path(&repo, &tool_path(false));

    let lsp = repo.read_json(".pi/pi-lsp.json");
    assert_eq!(lsp["servers"].get("marksman"), None);
    assert!(lsp["servers"]["pyright"].is_object());
}

#[cfg(unix)]
#[test]
fn pi_reinit_keeps_an_owner_marksman_route_byte_for_byte() {
    for installed in [true, false] {
        let repo = TempRepo::new();
        let bin = tool_path(installed);
        init_pi_with_path(&repo, &bin);
        let mut lsp = repo.read_json(".pi/pi-lsp.json");
        lsp["servers"]["marksman"] = json!({"command":["owner-marksman"],"extensions":[]});
        let owned = serde_json::to_string(&lsp).expect("serializes");
        repo.write(".pi/pi-lsp.json", &owned);

        init_pi_with_path(&repo, &bin);

        assert_eq!(repo.read(".pi/pi-lsp.json"), owned, "{installed}");
    }
}

#[cfg(unix)]
#[test]
fn pi_init_skips_marksman_when_the_owner_already_routes_markdown() {
    let bin = tool_path(true);
    for extension in [".md", "md", ".markdown", "markdown"] {
        let repo = TempRepo::new();
        let owner = json!({"command":["owner-markdown-lsp"],"extensions":[extension]});
        repo.write(
            ".pi/pi-lsp.json",
            &json!({"servers":{"owner-markdown": owner}}).to_string(),
        );

        init_pi_with_path(&repo, &bin);

        let lsp = repo.read_json(".pi/pi-lsp.json");
        assert_eq!(lsp["servers"]["owner-markdown"], owner, "{extension}");
        assert_eq!(lsp["servers"].get("marksman"), None, "{extension}");
        assert!(lsp["servers"]["pyright"].is_object(), "{extension}");
    }
}

#[test]
fn pi_init_adds_default_tools_without_overriding_owner_choices() {
    let all = json!(["+codemode", "+grep", "+find", "+ls"]);
    let native = json!(["+grep", "+find", "+ls"]);
    let disabled = json!(["-builtin:codemode"]);
    // (case, extensions, existing defaultTools, expected defaultTools)
    let cases = [
        ("missing", None, None, all.clone()),
        ("empty", None, Some(json!([])), json!([])),
        (
            "earlier release",
            None,
            Some(json!(["+codemode"])),
            all.clone(),
        ),
        (
            "partial deltas",
            None,
            Some(json!(["-bash", "+find"])),
            json!(["-bash", "+find", "+codemode", "+grep", "+ls"]),
        ),
        (
            "removed codemode",
            None,
            Some(json!(["-codemode"])),
            json!(["-codemode", "+grep", "+find", "+ls"]),
        ),
        (
            "removals and additions",
            None,
            Some(json!(["+ls", "-find"])),
            json!(["+ls", "-find", "+codemode", "+grep"]),
        ),
        (
            "existing powershell",
            None,
            Some(json!(["+powershell"])),
            json!(["+powershell", "+codemode", "+grep", "+find", "+ls"]),
        ),
        (
            "custom list",
            None,
            Some(json!(["read", "bash"])),
            json!(["read", "bash", "+codemode"]),
        ),
        (
            "mixed custom list",
            None,
            Some(json!(["+grep", "read"])),
            json!(["+grep", "read", "+codemode"]),
        ),
        (
            "custom without codemode",
            None,
            Some(json!(["read", "-codemode"])),
            json!(["read", "-codemode"]),
        ),
        ("disabled, missing", Some(&disabled), None, native.clone()),
        (
            "disabled, earlier release",
            Some(&disabled),
            Some(json!(["+codemode"])),
            json!(["+codemode", "+grep", "+find", "+ls"]),
        ),
        (
            "disabled, custom list",
            Some(&disabled),
            Some(json!(["read"])),
            json!(["read"]),
        ),
    ];
    for (case, extensions, tools, expected) in cases {
        let repo = TempRepo::new();
        let mut existing = json!({"theme":"dark"});
        if let Some(extensions) = extensions {
            existing["extensions"] = extensions.clone();
        }
        if let Some(tools) = tools {
            existing["defaultTools"] = tools;
        }
        repo.write(".pi/settings.json", &existing.to_string());

        assert!(run_init_pi(&repo).status.success(), "{case}");
        let settings = repo.read_json(".pi/settings.json");
        assert_eq!(settings["defaultTools"], expected, "{case}");
        assert_eq!(settings["theme"], "dark", "{case}");

        let once = repo.read(".pi/settings.json");
        assert!(run_init_pi(&repo).status.success(), "{case}");
        assert_eq!(repo.read(".pi/settings.json"), once, "{case}");
    }
}

#[test]
fn pi_init_does_not_reenable_tools_the_owner_excluded_globally() {
    let all = ["+codemode", "+grep", "+find", "+ls"];
    let natives_only = json!(["+grep", "+find", "+ls"]);
    // (case, global settings, project defaultTools, expected project defaultTools)
    let cases = [
        ("no global file", None, None, Some(json!(all))),
        (
            "no global list",
            Some(r#"{"theme":"x"}"#),
            None,
            Some(json!(all)),
        ),
        (
            "global additions",
            Some(r#"{"defaultTools":["+grep","+codemode"]}"#),
            None,
            Some(json!(all)),
        ),
        (
            "global removals",
            Some(r#"{"defaultTools":["-grep","-ls"]}"#),
            None,
            Some(json!(["+codemode", "+find"])),
        ),
        (
            "global codemode removal",
            Some(r#"{"defaultTools":["-codemode"]}"#),
            None,
            Some(natives_only.clone()),
        ),
        ("global empty", Some(r#"{"defaultTools":[]}"#), None, None),
        (
            "global empty keeps project",
            Some(r#"{"defaultTools":[]}"#),
            Some(json!(["+grep"])),
            Some(json!(["+grep"])),
        ),
        (
            "global custom",
            Some(r#"{"defaultTools":["read"]}"#),
            None,
            Some(json!(["+codemode"])),
        ),
        (
            "global custom without codemode",
            Some(r#"{"defaultTools":["read","-codemode"]}"#),
            None,
            None,
        ),
        (
            "global disabled codemode",
            Some(r#"{"extensions":["-builtin:codemode"]}"#),
            None,
            Some(natives_only),
        ),
        (
            "project entry outlives global removal",
            Some(r#"{"defaultTools":["-grep"]}"#),
            Some(json!(["+grep"])),
            Some(json!(["+grep", "+codemode", "+find", "+ls"])),
        ),
        ("invalid JSON", Some("{not json"), None, Some(json!(all))),
        (
            "wrong root type",
            Some(r#"["-grep"]"#),
            None,
            Some(json!(all)),
        ),
        (
            "wrong list type",
            Some(r#"{"defaultTools":"read"}"#),
            None,
            Some(json!(all)),
        ),
        (
            "non-string entry",
            Some(r#"{"defaultTools":["-grep",1]}"#),
            None,
            Some(json!(all)),
        ),
    ];
    for (case, global, tools, expected) in cases {
        let home = TempRepo::new();
        let repo = TempRepo::new();
        if let Some(global) = global {
            home.write(".pi/agent/settings.json", global);
        }
        if let Some(tools) = tools {
            repo.write(
                ".pi/settings.json",
                &json!({"defaultTools":tools}).to_string(),
            );
        }
        let init = || init_pi_with_home(&repo, &home);

        assert!(init().status.success(), "{case}");
        let settings = repo.read_json(".pi/settings.json");
        assert_eq!(settings.get("defaultTools"), expected.as_ref(), "{case}");
        if let Some(global) = global {
            assert_eq!(home.read(".pi/agent/settings.json"), global, "{case}");
        }

        let once = repo.read(".pi/settings.json");
        assert!(init().status.success(), "{case}");
        assert_eq!(repo.read(".pi/settings.json"), once, "{case}");
    }
}

#[test]
fn pi_init_adds_the_worker_default_only_when_nobody_decided_about_it() {
    let inherit = json!({"agentOverrides":{"worker":{"tools":"inherit"}}});
    let added = Some(inherit.clone());
    // (case, global `subagents`, project `subagents`, expected project `subagents`)
    let cases = [
        ("clean", None, None, added.clone()),
        (
            "other keys and roles",
            None,
            Some(json!({"defaultModel":"m", "agentOverrides":{"reviewer":{"tools":["read"]}}})),
            Some(json!({"defaultModel":"m", "agentOverrides":{
                "reviewer":{"tools":["read"]}, "worker":{"tools":"inherit"}}})),
        ),
        (
            "own worker tools",
            None,
            Some(json!({"agentOverrides":{"worker":{"tools":["read"]}}})),
            Some(json!({"agentOverrides":{"worker":{"tools":["read"]}}})),
        ),
        (
            "worker without tools",
            None,
            Some(json!({"agentOverrides":{"worker":{"model":"m"}}})),
            Some(json!({"agentOverrides":{"worker":{"model":"m"}}})),
        ),
        (
            "project disables builtins",
            None,
            Some(json!({"disableBuiltins":true})),
            Some(json!({"disableBuiltins":true})),
        ),
        (
            "global disables builtins",
            Some(json!({"disableBuiltins":true})),
            None,
            None,
        ),
        (
            "global worker tools",
            Some(json!({"agentOverrides":{"worker":{"tools":["read"]}}})),
            None,
            None,
        ),
        (
            "global worker tools false",
            Some(json!({"agentOverrides":{"worker":{"tools":false}}})),
            None,
            None,
        ),
        (
            "global worker exclusions",
            Some(json!({"agentOverrides":{"worker":{"excludeTools":["bash"]}}})),
            None,
            None,
        ),
        (
            "global worker disabled",
            Some(json!({"agentOverrides":{"worker":{"disabled":true}}})),
            None,
            None,
        ),
        (
            "global worker inherits",
            Some(inherit.clone()),
            None,
            added.clone(),
        ),
        (
            "global worker model and other role",
            Some(json!({"agentOverrides":{
                "worker":{"model":"m"}, "reviewer":{"disabled":true}}})),
            None,
            added.clone(),
        ),
        (
            "non-object global subagents",
            Some(json!("off")),
            None,
            None,
        ),
        (
            "non-object global overrides",
            Some(json!({"agentOverrides":[]})),
            None,
            None,
        ),
        (
            "null global provider overrides",
            Some(json!({"agentOverridesByProvider":null})),
            None,
            None,
        ),
        (
            "empty global override objects",
            Some(json!({"agentOverrides":{}, "agentOverridesByProvider":{}})),
            None,
            added,
        ),
        (
            "non-object subagents",
            None,
            Some(json!("off")),
            Some(json!("off")),
        ),
        (
            "non-object overrides",
            None,
            Some(json!({"agentOverrides":[]})),
            Some(json!({"agentOverrides":[]})),
        ),
        (
            "non-object worker",
            None,
            Some(json!({"agentOverrides":{"worker":null}})),
            Some(json!({"agentOverrides":{"worker":null}})),
        ),
    ];
    for (case, global, project, expected) in cases {
        let home = TempRepo::new();
        let repo = TempRepo::new();
        if let Some(global) = global {
            let settings = json!({"subagents":global}).to_string();
            home.write(".pi/agent/settings.json", &settings);
        }
        if let Some(project) = project {
            let settings = json!({"subagents":project}).to_string();
            repo.write(".pi/settings.json", &settings);
        }
        let init = || init_pi_with_home(&repo, &home);

        assert!(init().status.success(), "{case}");
        let settings = repo.read_json(".pi/settings.json");
        assert_eq!(settings.get("subagents"), expected.as_ref(), "{case}");

        let once = repo.read(".pi/settings.json");
        assert!(init().status.success(), "{case}");
        assert_eq!(repo.read(".pi/settings.json"), once, "{case}");
    }
}

#[cfg(unix)]
#[test]
fn pi_init_leaves_a_worker_the_owner_may_have_defined_or_limited() {
    let agent = |name: &str| format!("---\nname: {name}\ndescription: d\n---\nBody\n");
    let provider = |role: &str, value: Value| {
        json!({"subagents":{"agentOverridesByProvider":{"openai":{role:value}}}}).to_string()
    };
    let scan = |directories: Value| json!({"subagents":{"agentScanDirs":directories}}).to_string();
    let oversized = format!("---\nfiller: {}\nname: scout\n---\n", "x".repeat(70_000));
    let long_body = format!("{}{}", agent("scout"), "x".repeat(70_000));
    let user = ".pi/agent/settings.json";
    let project = ".pi/settings.json";
    let limit = json!({"tools":["read"]});
    // (case, written under HOME, path, contents, whether the default is added)
    let mut cases = vec![
        (
            "project provider worker",
            false,
            project,
            provider("worker", json!({})),
            false,
        ),
        (
            "project provider other role",
            false,
            project,
            provider("scout", limit.clone()),
            true,
        ),
        (
            "global provider tools",
            true,
            user,
            provider("worker", limit.clone()),
            false,
        ),
        (
            "global provider disabled",
            true,
            user,
            provider("worker", json!({"disabled":true})),
            false,
        ),
        (
            "global provider exclusions",
            true,
            user,
            provider("worker", json!({"excludeTools":[]})),
            false,
        ),
        (
            "global provider inherits",
            true,
            user,
            provider("worker", json!({"tools":"inherit"})),
            true,
        ),
        (
            "global provider other role",
            true,
            user,
            provider("scout", limit),
            true,
        ),
        (
            "project scan directories",
            false,
            project,
            scan(json!(["x"])),
            false,
        ),
        (
            "global scan directories",
            true,
            user,
            scan(json!(["x"])),
            false,
        ),
        ("empty project scan", false, project, scan(json!([])), true),
        ("empty global scan", true, user, scan(json!([])), true),
        ("linked name", true, ".agents/a.md", String::new(), false),
        (
            "quoted name",
            false,
            ".pi/agents/a.md",
            agent("\"worker\""),
            false,
        ),
        (
            "indented name",
            false,
            ".pi/agents/a.md",
            agent("\n  worker"),
            false,
        ),
        (
            "CRLF name",
            false,
            ".pi/agents/a.md",
            agent("worker").replace('\n', "\r\n"),
            false,
        ),
        (
            "commented value",
            false,
            ".pi/agents/a.md",
            agent("\n  # note\n  worker"),
            false,
        ),
        (
            "commented out name",
            false,
            ".pi/agents/a.md",
            agent("\n  # worker\n  scout"),
            true,
        ),
        (
            "similar name",
            false,
            ".pi/agents/a.md",
            agent("worker-two"),
            true,
        ),
        (
            "name in body",
            false,
            ".pi/agents/a.md",
            format!("{}name: worker\n", agent("scout")),
            true,
        ),
        (
            "chain file",
            false,
            ".pi/agents/a.chain.md",
            agent("worker"),
            true,
        ),
        (
            "other extension",
            false,
            ".pi/agents/worker.txt",
            agent("worker"),
            true,
        ),
        (
            "nested agent",
            false,
            ".pi/agents/team/worker.md",
            agent("worker"),
            true,
        ),
        (
            "oversized frontmatter",
            false,
            ".pi/agents/a.md",
            oversized,
            false,
        ),
        ("long body", false, ".pi/agents/a.md", long_body, true),
    ];
    for (in_home, directory) in [
        (false, ".pi/agents"),
        (false, ".agents"),
        (true, ".pi/agent/agents"),
        (true, ".agents"),
    ] {
        let file = |name: &str| -> &'static str { format!("{directory}/{name}").leak() };
        cases.push((
            "worker file name",
            in_home,
            file("worker.md"),
            String::new(),
            false,
        ));
        cases.push((
            "worker frontmatter",
            in_home,
            file("a.md"),
            agent("worker"),
            false,
        ));
        cases.push(("another agent", in_home, file("a.md"), agent("scout"), true));
    }
    for (case, in_home, path, contents, added) in cases {
        let home = TempRepo::new();
        let repo = TempRepo::new();
        let target = if in_home { &home } else { &repo };
        if case == "linked name" {
            target.write("elsewhere/source", &agent("worker"));
            fs::create_dir_all(target.path().join(".agents")).expect("agent directory");
            std::os::unix::fs::symlink(
                target.path().join("elsewhere/source"),
                target.path().join(path),
            )
            .expect("agent link");
        } else {
            target.write(path, &contents);
        }

        assert_worker_default(&repo, &home, added, &format!("{case}: {path}"));
    }
}

#[cfg(unix)]
#[test]
fn pi_init_skips_the_worker_default_when_agents_cannot_be_fully_inspected() {
    use std::os::unix::fs::PermissionsExt;

    for (files, added) in [(256, true), (257, false)] {
        let home = TempRepo::new();
        let repo = TempRepo::new();
        for index in 0..files {
            repo.write(&format!(".agents/{index}.txt"), "");
        }
        assert_worker_default(&repo, &home, added, &format!("{files} entries"));
    }

    // Init itself refuses an unreadable project directory, so this one is under HOME.
    let home = TempRepo::new();
    let repo = TempRepo::new();
    home.write(".agents/.keep", "");
    let directory = home.path().join(".agents");
    let mode = |mode| fs::set_permissions(&directory, fs::Permissions::from_mode(mode));
    mode(0o000).expect("make unreadable");
    // Privileged users can read the directory anyway, which proves nothing.
    if fs::read_dir(&directory).is_err() {
        assert_worker_default(&repo, &home, false, "unreadable directory");
    }
    mode(0o700).expect("restore");
}

#[cfg(unix)]
fn assert_worker_default(repo: &TempRepo, home: &TempRepo, added: bool, case: &str) {
    let output = init_pi_with_home(repo, home);
    assert!(output.status.success(), "{case}: {output:?}");
    let settings = repo.read_json(".pi/settings.json");
    let worker = &settings["subagents"]["agentOverrides"]["worker"];
    assert_eq!(*worker == json!({"tools":"inherit"}), added, "{case}");
    assert!(added || worker.is_null(), "{case}");
    assert_repeat_keeps_bytes(repo, home, case);
}

#[cfg(unix)]
fn assert_repeat_keeps_bytes(repo: &TempRepo, home: &TempRepo, case: &str) {
    let once = repo.read(".pi/settings.json");
    assert!(
        init_pi_with_home(repo, home).status.success(),
        "{case}: repeat"
    );
    assert_eq!(repo.read(".pi/settings.json"), once, "{case}: repeat");
}

fn init_pi_with_home(repo: &TempRepo, home: &TempRepo) -> std::process::Output {
    init_pi_command(repo, home)
        .output()
        .expect("Pi init should execute")
}

// The developer's shell must not move Pi's directories under these tests.
fn init_pi_command(repo: &TempRepo, home: &TempRepo) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
    command
        .args(["init", "--agent", "pi", "--accept-guesses"])
        .current_dir(repo.path())
        .env("HOME", home.path())
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("PI_SUBAGENT_EXTRA_AGENT_DIRS");
    command
}

#[cfg(unix)]
#[test]
fn pi_init_skips_the_worker_default_when_default_tools_would_narrow_the_worker() {
    // (defaultTools as the owner wrote it, whether the worker default is added)
    let mut cases = vec![
        (json!([]), false),
        (json!(["read", "grep"]), false),
        (json!(["+grep", "read"]), false),
        (json!("read"), false),
        (json!(["+grep", 1]), false),
        (json!(["-codemode"]), true),
        (json!(["-powershell", "-tool_search"]), true),
        (json!(["+codemode", "+powershell"]), true),
    ];
    for tool in ["read", "grep", "find", "ls", "bash", "edit", "write"] {
        cases.push((json!([format!("-{tool}")]), false));
    }
    for (tools, added) in cases {
        for global in [false, true] {
            // A malformed project list fails init before any write.
            let malformed = !tools
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string));
            if malformed && !global {
                continue;
            }
            let home = TempRepo::new();
            let repo = TempRepo::new();
            let settings = json!({"defaultTools":tools}).to_string();
            if global {
                home.write(".pi/agent/settings.json", &settings);
            } else {
                repo.write(".pi/settings.json", &settings);
            }
            assert_worker_default(&repo, &home, added, &format!("global {global}: {tools}"));
        }
    }
}

#[cfg(unix)]
#[test]
fn pi_init_adds_the_worker_default_only_beside_harmless_global_entries() {
    let worker = |entry: &Value| json!({"agentOverrides":{"worker":entry}});
    let provider = |entry: &Value| json!({"agentOverridesByProvider":{"openai":{"worker":entry}}});
    let mut cases = vec![(json!("worker"), false), (json!(null), false)];
    for key in [
        "excludeTools",
        "disabled",
        "extensions",
        "subagentOnlyExtensions",
        "toolBudget",
        "allowedAgents",
        "allowNestedSubagents",
        "unknownKey",
    ] {
        cases.push((json!({ key: false }), false));
    }
    for entry in [
        json!({}),
        json!({"description":"d"}),
        json!({"model":"m"}),
        json!({"defaultProvider":"p"}),
        json!({"fast":true}),
        json!({"thinking":"high"}),
        json!({"tools":"inherit", "model":"m"}),
    ] {
        cases.push((entry, true));
    }
    for (entry, added) in cases {
        for subagents in [worker(&entry), provider(&entry)] {
            let home = TempRepo::new();
            let repo = TempRepo::new();
            let settings = json!({"subagents":subagents}).to_string();
            home.write(".pi/agent/settings.json", &settings);
            assert_worker_default(&repo, &home, added, &settings);
        }
    }
}

#[cfg(unix)]
#[test]
fn pi_init_reads_global_settings_as_pi_does_and_skips_the_worker_when_it_cannot() {
    let limit = r#"{"subagents":{"agentOverrides":{"worker":{"disabled":true}}}}"#;
    let oversized = format!(r#"{{"theme":"{}"}}"#, "x".repeat(256 * 1024));
    let cases = [
        ("malformed", "{not json".to_string(), false),
        ("not an object", "[]".to_string(), false),
        ("oversized", oversized, false),
        ("BOM limit", format!("\u{feff}{limit}"), false),
        ("BOM harmless", "\u{feff}{}".to_string(), true),
        ("empty", String::new(), true),
    ];
    for (case, contents, added) in cases {
        let home = TempRepo::new();
        let repo = TempRepo::new();
        home.write(".pi/agent/settings.json", &contents);
        assert_worker_default(&repo, &home, added, case);
    }

    let home = TempRepo::new();
    let repo = TempRepo::new();
    home.write(".pi/agent/settings.json/child", "");
    assert_worker_default(&repo, &home, false, "a directory");
}

#[cfg(unix)]
#[test]
fn pi_init_honors_a_linked_global_settings_file_without_changing_it() {
    let limits =
        r#"{"defaultTools":["-grep"],"subagents":{"agentOverrides":{"worker":{"disabled":true}}}}"#;
    let home = TempRepo::new();
    let repo = TempRepo::new();
    home.write("dotfiles/settings.json", limits);
    let target = home.path().join("dotfiles/settings.json");
    let link = home.path().join(".pi/agent/settings.json");
    fs::create_dir_all(link.parent().expect("parent")).expect("agent directory");
    std::os::unix::fs::symlink(&target, &link).expect("link");

    assert_worker_default(&repo, &home, false, "linked file");
    assert_eq!(
        repo.read_json(".pi/settings.json")["defaultTools"],
        json!(["+codemode", "+find", "+ls"])
    );
    assert_eq!(fs::read_link(&link).expect("still a link"), target);
    assert_eq!(home.read("dotfiles/settings.json"), limits);

    fs::remove_file(&target).expect("leave the link dangling");
    let repo = TempRepo::new();
    assert_worker_default(&repo, &home, false, "dangling file");
}

#[test]
fn pi_init_leaves_globally_pinned_or_filtered_packages_undeclared() {
    let defaults = [
        "npm:pi-intercom",
        "npm:pi-execution-time",
        "npm:@upstash/context7-pi",
    ];
    // (case, global entry, default package, whether the project declares it)
    let cases = [
        ("pinned", json!("npm:pi-intercom@0.1.0"), defaults[0], false),
        (
            "pinned object",
            json!({"source":"npm:pi-intercom@0.1.0"}),
            defaults[0],
            false,
        ),
        (
            "filtered",
            json!({"source":"npm:pi-execution-time", "extensions":[]}),
            defaults[1],
            false,
        ),
        (
            "pinned context7",
            json!("npm:@upstash/context7-pi@0.1.0"),
            defaults[2],
            false,
        ),
        (
            "filtered context7",
            json!({"source":"npm:@upstash/context7-pi", "skills":[]}),
            defaults[2],
            false,
        ),
        ("plain", json!("npm:pi-intercom"), defaults[0], true),
        (
            "plain object",
            json!({"source":"npm:pi-intercom"}),
            defaults[0],
            true,
        ),
        ("plain context7", json!(defaults[2]), defaults[2], true),
        ("other package", json!("npm:other@1.0.0"), defaults[0], true),
    ];
    for (case, entry, package, declared) in cases {
        let home = TempRepo::new();
        let repo = TempRepo::new();
        let global = json!({"packages":[entry]}).to_string();
        home.write(".pi/agent/settings.json", &global);

        assert!(init_pi_with_home(&repo, &home).status.success(), "{case}");
        let settings = repo.read_json(".pi/settings.json");
        let packages = settings["packages"].as_array().expect("packages");
        for default in defaults {
            let expected = default != package || declared;
            assert_eq!(
                packages.contains(&json!(default)),
                expected,
                "{case}: {default}"
            );
        }
        assert_eq!(home.read(".pi/agent/settings.json"), global, "{case}");
        let once = repo.read(".pi/settings.json");
        assert!(init_pi_with_home(&repo, &home).status.success(), "{case}");
        assert_eq!(repo.read(".pi/settings.json"), once, "{case}");
    }
}

#[cfg(unix)]
#[test]
fn pi_init_skips_the_worker_default_when_the_environment_moves_agents() {
    for name in ["PI_CODING_AGENT_DIR", "PI_SUBAGENT_EXTRA_AGENT_DIRS"] {
        for (value, added) in [("/elsewhere", false), ("", true)] {
            let home = TempRepo::new();
            let repo = TempRepo::new();
            let output = init_pi_command(&repo, &home)
                .env(name, value)
                .output()
                .expect("Pi init should execute");
            assert!(output.status.success(), "{name}={value}: {output:?}");
            let settings = repo.read_json(".pi/settings.json");
            let worker = &settings["subagents"]["agentOverrides"]["worker"];
            assert_eq!(!worker.is_null(), added, "{name}={value}");
            assert_eq!(settings["defaultTools"][0], "+codemode", "{name}={value}");
        }
    }
}

#[test]
fn pi_init_keeps_owner_versions_and_filters_of_default_packages() {
    let repo = TempRepo::new();
    let owned = [
        json!("npm:pi-intercom@0.19.0"),
        json!({"source":"npm:pi-execution-time@0.3.0", "extensions":[]}),
    ];
    repo.write(".pi/settings.json", &json!({"packages":owned}).to_string());

    assert!(run_init_pi(&repo).status.success());
    let settings = repo.read_json(".pi/settings.json");
    let packages = settings["packages"].as_array().expect("packages");
    assert_eq!(packages[..2], owned);
    for name in ["pi-intercom", "pi-execution-time"] {
        let count = packages
            .iter()
            .filter(|package| package.to_string().contains(name))
            .count();
        assert_eq!(count, 1, "{name}");
    }
}

#[test]
fn malformed_pi_settings_abort_before_any_init_write() {
    let repo = TempRepo::new();
    let malformed = r#"{"packages":{}}"#;
    repo.write(".pi/settings.json", malformed);

    let output = run_init_pi(&repo);
    assert!(!output.status.success(), "malformed Pi settings must fail");
    assert_eq!(repo.read(".pi/settings.json"), malformed);
    assert!(!repo.exists(".pi/pi-lsp.json"));
    assert!(!repo.exists(".pi/extensions/lgtm.ts"));
    assert!(!repo.exists(".lgtm/config.json"));
}

#[test]
fn malformed_pi_lsp_config_aborts_before_any_init_write() {
    let repo = TempRepo::new();
    let malformed =
        r#"{"servers":{"rust-analyzer":{"command":"rust-analyzer","extensions":[".rs"]}}}"#;
    repo.write(".pi/pi-lsp.json", malformed);

    let output = run_init_pi(&repo);
    assert!(
        !output.status.success(),
        "malformed Pi LSP config must fail"
    );
    assert_eq!(repo.read(".pi/pi-lsp.json"), malformed);
    assert!(!repo.exists(".pi/settings.json"));
    assert!(!repo.exists(".pi/extensions/lgtm.ts"));
    assert!(!repo.exists(".lgtm/config.json"));
}

#[test]
fn malformed_claude_plugin_settings_abort_before_any_init_write() {
    let repo = TempRepo::new();
    let malformed = r#"{"enabledPlugins":[]}"#;
    repo.write(".claude/settings.json", malformed);

    let output = run_init(&repo);
    assert!(
        !output.status.success(),
        "malformed Claude settings must fail"
    );
    assert_eq!(repo.read(".claude/settings.json"), malformed);
    assert!(!repo.exists(".lgtm/config.json"));
}

#[test]
fn pi_dry_run_reports_configuration_without_writing_files() {
    let repo = TempRepo::new();

    let output = run_init_pi_dry_run(&repo);
    assert!(output.status.success(), "Pi dry-run must succeed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("dry-run: no files changed"));
    assert!(stdout.contains(".pi/settings.json"));
    assert!(stdout.contains(".pi/pi-lsp.json"));
    assert!(!repo.exists("AGENTS.md"));
    assert!(!repo.exists(".lgtm/config.json"));
    assert!(!repo.exists(".claude/settings.json"));
    assert!(!repo.exists(".pi/settings.json"));
    assert!(!repo.exists(".pi/pi-lsp.json"));
}

#[test]
fn pi_init_reports_agents_override_precedence_in_normal_dry_run_and_rules_only_modes() {
    let repo = TempRepo::new();
    repo.write("AGENTS.override.md", "# higher priority guidance\n");
    let dry_run = run_init_pi_dry_run(&repo);
    assert!(
        String::from_utf8_lossy(&dry_run.stdout).contains("AGENTS.override.md takes precedence")
    );
    let rules_only = run_init_rules_only(&repo, "pi");
    assert!(rules_only.status.success());
    assert!(
        String::from_utf8_lossy(&rules_only.stdout).contains("AGENTS.override.md takes precedence")
    );
    let normal = run_init_pi(&repo);
    assert!(normal.status.success());
    assert!(
        String::from_utf8_lossy(&normal.stdout).contains("AGENTS.override.md takes precedence")
    );
}

#[test]
fn pi_rules_only_rejects_malformed_guidance_before_writing() {
    let cases = [
        "# User\n<!-- lgtm-pi-guidance:start -->\n",
        "<!-- lgtm-pi-guidance:start -->\n<!-- lgtm-pi-guidance:end -->\n<!-- lgtm-pi-guidance:start -->\n<!-- lgtm-pi-guidance:end -->\n",
    ];
    for malformed in cases {
        let repo = TempRepo::new();
        repo.write("AGENTS.md", malformed);

        let output = run_init_rules_only(&repo, "pi");
        assert!(!output.status.success(), "malformed Pi guidance must fail");
        assert_eq!(repo.read("AGENTS.md"), malformed);
    }
}

/// The Claude path is unchanged: rules land under `.claude/rules/` and no
/// `AGENTS.md` is created.
#[test]
fn claude_rules_only_still_writes_claude_rules_and_no_agents_md() {
    let repo = TempRepo::new();

    let output = run_init_rules_only(&repo, "claude");
    assert!(output.status.success(), "rules-only init must succeed");
    assert!(repo.exists(".claude/rules/standards.md"));
    assert!(repo.exists(".claude/rules/patterns/core.md"));
    assert!(
        !repo.exists("AGENTS.md"),
        "the Claude path must not create an AGENTS.md"
    );
}

#[test]
fn init_and_pi_refresh_shipped_rules_with_safe_backups_and_preserve_custom_files() {
    let cases: [(&str, InitRun); 3] = [
        ("default", run_init),
        ("claude", run_init_claude),
        ("pi", run_init_pi),
    ];
    for (agent, run) in cases {
        let repo = TempRepo::new();
        repo.write(
            ".claude/rules/rust.md",
            "---\ndescription: Local Rust rules\n---\n# Local\n",
        );
        repo.write(".claude/rules/custom.md", "# Custom rule\n");
        if agent == "pi" {
            repo.write("AGENTS.md", "# House rules\n");
        }

        let output = run(&repo);
        assert!(output.status.success(), "{agent} init must succeed");
        assert_eq!(
            repo.read(".claude/rules/rust.md"),
            include_str!("../templates/claude-rules/rules/rust.md")
        );
        assert_eq!(
            repo.read(&rust_rule_backup_path(
                "---\ndescription: Local Rust rules\n---\n# Local\n"
            )),
            "---\ndescription: Local Rust rules\n---\n# Local\n"
        );
        assert_eq!(repo.read(".claude/rules/custom.md"), "# Custom rule\n");

        let second = run(&repo);
        assert!(second.status.success(), "{agent} re-init must succeed");
        assert_eq!(
            repo.read(&rust_rule_backup_path(
                "---\ndescription: Local Rust rules\n---\n# Local\n"
            )),
            "---\ndescription: Local Rust rules\n---\n# Local\n"
        );
    }
}

/// Rules-only mode registers no hooks for either agent.
#[test]
fn rules_only_registers_no_hooks_for_codex() {
    let repo = TempRepo::new();

    let output = run_init_rules_only(&repo, "codex");
    assert!(output.status.success(), "rules-only init must succeed");
    assert!(!repo.exists(".codex/hooks.json"));
    assert!(!repo.exists(".lgtm/config.json"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("no hooks registered"));
}

/// List the installation records an `init` run wrote under the temp `HOME`.
fn registry_records(repo: &TempRepo) -> Vec<std::path::PathBuf> {
    let directory = repo.path().join(".local/state/lgtm/pi-installations");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!("registry should be readable: {error}"),
    };
    entries
        .map(|entry| entry.expect("registry entry should be readable").path())
        .collect()
}

/// A registration-capable `init` helper from this file, run inside one temp repo.
type InitRun = fn(&TempRepo) -> std::process::Output;

/// A real `init` registers the installation under the child `HOME`, and dropping
/// the temp root takes the record with it. Without the `HOME` override each run
/// appends a record for an already-deleted root to the developer's real
/// registry, until that registry fills up and real `init` starts failing.
#[test]
fn real_init_registers_under_the_temp_home_and_cleanup_removes_the_record() {
    let cases: [(&str, InitRun); 5] = [
        ("default", run_init),
        ("claude", run_init_claude),
        ("codex", run_init_codex),
        ("pi", run_init_pi),
        ("codex rules-only", |repo| {
            run_init_rules_only(repo, "codex")
        }),
    ];

    for (case, run) in cases {
        let repo = TempRepo::new();
        let output = run(&repo);
        assert!(output.status.success(), "{case} init must succeed");

        let records = registry_records(&repo);
        assert_eq!(
            records.len(),
            1,
            "{case} init must register exactly one installation under the temp HOME"
        );
        let record: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&records[0]).expect("record should be readable"),
        )
        .expect("record should be valid JSON");
        assert_eq!(
            record["managed"]["root"].as_str(),
            std::fs::canonicalize(repo.path())
                .expect("temp root should canonicalize")
                .to_str(),
            "{case} registration must point at the temp root, not the real HOME"
        );

        let registry = repo.path().join(".local/state/lgtm/pi-installations");
        drop(repo);
        assert!(
            !registry.exists(),
            "{case} temp cleanup must remove the registration"
        );
    }
}

#[test]
fn pi_reinit_replaces_an_earlier_managed_block_and_keeps_owner_text() {
    let repo = TempRepo::new();
    repo.write(
        "AGENTS.md",
        "Owner intro.\n\n<!-- lgtm-pi-guidance:start -->\nEarlier managed text.\n<!-- lgtm-pi-guidance:end -->\n\nOwner outro.\n",
    );
    assert!(run_init_pi(&repo).status.success());
    let updated = repo.read("AGENTS.md");
    assert!(updated.starts_with("Owner intro.\n\n<!-- lgtm-pi-guidance:start -->\n"));
    assert!(updated.ends_with("<!-- lgtm-pi-guidance:end -->\n\nOwner outro.\n"));
    assert!(!updated.contains("Earlier managed text."));
    assert!(updated.contains("### Enforced Rules"));
}

const BRIDGE: &str = ".agents/rules.json";
const PROJECT_EXTENSION: &str = ".pi/extensions/lgtm.ts";
const GUIDANCE_START: &str = "<!-- lgtm-pi-guidance:start -->";
const GUIDANCE_END: &str = "<!-- lgtm-pi-guidance:end -->";
const DEFAULT: &[&str] = &["init"];
const CLAUDE: &[&str] = &["init", "--agent", "claude"];
const PI: &[&str] = &["init", "--agent", "pi"];
const ANTIGRAVITY: &[&str] = &["init", "--agent", "antigravity"];
const CODEX: &[&str] = &["init", "--agent", "codex"];
/// The largest existing file init reads, in bytes.
const READ_CAP: usize = 262_144;

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Directory,
    Link(PathBuf),
    File(Vec<u8>),
    /// A FIFO or other node that must not be opened.
    Special,
}

/// Every path below a root with its permissions and content; links stay links.
type Snapshot = BTreeMap<PathBuf, (fs::Permissions, Node)>;

fn snapshot(root: &Path) -> Snapshot {
    let mut entries = Snapshot::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).expect("snapshot metadata");
        let node = if metadata.is_symlink() {
            Node::Link(fs::read_link(&path).expect("snapshot link"))
        } else if metadata.is_dir() {
            for entry in fs::read_dir(&path).expect("snapshot directory") {
                pending.push(entry.expect("snapshot entry").path());
            }
            Node::Directory
        } else if metadata.is_file() {
            Node::File(fs::read(&path).expect("snapshot file"))
        } else {
            Node::Special
        };
        let relative = path.strip_prefix(root).expect("path below root");
        entries.insert(relative.to_path_buf(), (metadata.permissions(), node));
    }
    entries
}

/// Compare snapshots by path, so that a failure does not print file contents.
#[track_caller]
fn assert_same(before: &Snapshot, after: &Snapshot, context: &str) {
    let paths: BTreeSet<&PathBuf> = before.keys().chain(after.keys()).collect();
    let changed: Vec<_> = paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(changed.is_empty(), "{context}: changed {changed:?}");
}

/// Files created or modified between two snapshots.
fn changed_files(before: &Snapshot, after: &Snapshot) -> BTreeSet<String> {
    after
        .iter()
        .filter(|(path, entry)| {
            matches!(entry.1, Node::File(_)) && before.get(*path) != Some(*entry)
        })
        .map(|(path, _)| path.to_str().expect("UTF-8 path").to_string())
        .collect()
}

/// The paths on init's `files` line.
fn reported_files(stdout: &str) -> BTreeSet<String> {
    stdout
        .lines()
        .find_map(|line| line.strip_prefix("  files: "))
        .unwrap_or_else(|| panic!("no files line in {stdout}"))
        .split(", ")
        .map(str::to_string)
        .collect()
}

/// A project with its own HOME, and a PATH that holds only stand-ins for shipped
/// language servers.
struct Project {
    repo: TempRepo,
    home: TempRepo,
    bin: TempRepo,
}

impl Project {
    fn empty() -> Self {
        Self {
            repo: TempRepo::new(),
            home: TempRepo::new(),
            bin: TempRepo::new(),
        }
    }

    /// A project with the marker that init recognizes. Git itself would not
    /// accept it as a repository.
    fn new() -> Self {
        let project = Self::empty();
        project.repo.write(".git/HEAD", "ref: refs/heads/main\n");
        project
    }

    /// An empty repository made by Git, which reports it as clean.
    #[cfg(unix)]
    fn in_clean_git_repository() -> Self {
        let project = Self::empty();
        project.git(&["init", "--quiet", "--template=", "--initial-branch=main"]);
        assert!(project.repo.path().join(".git").is_dir());
        let status = project.git(&["status", "--porcelain=v1", "--untracked-files=all"]);
        assert_eq!(status, "", "the repository must be clean");
        project
    }

    /// Run the host's Git without its configuration, and return its stdout.
    #[cfg(unix)]
    #[track_caller]
    fn git(&self, args: &[&str]) -> String {
        let output = bounded_output(
            Command::new("git")
                .args(args)
                .current_dir(self.repo.path())
                .env_clear()
                .env("PATH", std::env::var_os("PATH").expect("host PATH"))
                .env("HOME", self.home.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0"),
        );
        assert!(output.status.success(), "git {args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("Git output is UTF-8")
    }

    #[cfg(unix)]
    fn with_language_server() -> Self {
        let project = Self::new();
        project.bin.write_executable("rust-analyzer", "#!/bin/sh\n");
        project
    }

    fn run(&self, args: &[&str]) -> Output {
        bounded_output(
            Command::new(env!("CARGO_BIN_EXE_lgtm"))
                .args(args)
                .current_dir(self.repo.path())
                .env("HOME", self.home.path())
                .env("PATH", self.bin.path())
                .env_remove("LGTM_HOOK_BINARY")
                .env_remove("PI_CODING_AGENT_DIR")
                .env_remove("PI_SUBAGENT_EXTRA_AGENT_DIRS"),
        )
    }

    /// Run a command that must succeed, and return its stdout.
    #[track_caller]
    fn succeed(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("stdout is UTF-8")
    }

    fn snapshots(&self) -> (Snapshot, Snapshot) {
        (snapshot(self.repo.path()), snapshot(self.home.path()))
    }

    #[track_caller]
    fn assert_untouched(&self, before: &(Snapshot, Snapshot), context: &str) {
        let after = self.snapshots();
        assert_same(&before.0, &after.0, &format!("{context}: project"));
        assert_same(&before.1, &after.1, &format!("{context}: HOME"));
    }

    /// Project files other than Git's, split into the rule catalog and the rest.
    fn installed(&self) -> (Vec<String>, BTreeSet<String>) {
        changed_files(&Snapshot::new(), &snapshot(self.repo.path()))
            .into_iter()
            .filter(|path| !path.starts_with(".git/"))
            .fold(Default::default(), |(mut catalog, mut rest), path| {
                match path.strip_prefix(".claude/rules/") {
                    Some(rule) => catalog.push(rule.to_string()),
                    None => {
                        rest.insert(path);
                    }
                }
                (catalog, rest)
            })
    }

    fn records(&self) -> Vec<Value> {
        registry_records(&self.home)
            .iter()
            .map(|path| {
                let text = fs::read_to_string(path).expect("record");
                serde_json::from_str(&text).expect("record JSON")
            })
            .collect()
    }

    /// Check the only record against a target below the project and an adapter.
    #[track_caller]
    fn assert_only_record(&self, target: &str, agent: &str) -> Value {
        let mut records = self.records();
        assert_eq!(records.len(), 1, "exactly one record");
        let record = records.remove(0);
        let root = fs::canonicalize(self.repo.path()).expect("project root");
        assert_eq!(record["version"], 1);
        assert_eq!(record["global"], false);
        assert_eq!(record["target"], json!(root.join(target)));
        assert_eq!(record["managed"]["root"], json!(root));
        assert_eq!(record["managed"]["agent"], agent);
        assert_eq!(record["managed"]["rules_only"], false);
        record
    }

    /// Whether a record lists a project file as guidance to refresh.
    fn is_guidance(&self, record: &Value, relative: &str) -> bool {
        let root = fs::canonicalize(self.repo.path()).expect("project root");
        record["managed"]["guidance"]
            .as_array()
            .expect("guidance")
            .contains(&json!(root.join(relative)))
    }

    /// Init and its preview must both fail with `reason` for `culprit`, and
    /// leave the project and HOME exactly as they were.
    #[track_caller]
    fn assert_refused(&self, selection: &[&str], culprit: &str, reason: &str) {
        let before = self.snapshots();
        let preview = [selection, &["--dry-run"]].concat();
        for args in [selection, &preview] {
            let output = self.run(args);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let context = format!("{args:?} with {culprit}, expecting {reason}: {stderr}");
            assert_eq!(output.status.code(), Some(1), "{context}");
            assert!(stderr.starts_with("init failed: "), "{context}");
            assert!(stderr.contains(reason), "{context}");
            let names_culprit = stderr
                .split_whitespace()
                .any(|word| word.trim_start_matches("path=") == format!("./{culprit}"));
            assert!(names_culprit, "{context}");
            self.assert_untouched(&before, &context);
        }
    }
}

fn paths(relative: &[&str]) -> BTreeSet<String> {
    relative.iter().map(|path| path.to_string()).collect()
}

/// The manifest beside an `AGENTS.md` that already supplies the entry rule.
fn bridge_with_entry() -> Value {
    json!({"entries": [
        {"path": ".claude/rules", "exclude": ["standards.md"]},
        {"path": ".claude/rules/patterns"},
    ]})
}

/// The manifest of a project where Antigravity loads the entry rule itself.
fn bridge_without_entry() -> Value {
    json!({"entries": [{"path": ".claude/rules"}, {"path": ".claude/rules/patterns"}]})
}

/// The default selection's project files outside the catalog, with a server.
const DEFAULT_FILES: &[&str] = &[
    ".agents/rules.json",
    ".claude/settings.json",
    ".gitignore",
    ".lgtm/config.json",
    ".lgtm/execpolicy.json",
    ".pi/extensions/lgtm.ts",
    ".pi/pi-lsp.json",
    ".pi/settings.json",
    "AGENTS.md",
];

#[cfg(unix)]
#[test]
fn bare_init_installs_claude_pi_and_antigravity_from_one_catalog() {
    let project = Project::in_clean_git_repository();
    project.bin.write_executable("rust-analyzer", "#!/bin/sh\n");

    project.succeed(DEFAULT);

    // The exact file set rules out Codex files and copies of the catalog.
    let (catalog, rest) = project.installed();
    assert_eq!(rest, paths(DEFAULT_FILES));
    assert_eq!(catalog.len(), 34, "{catalog:?}");
    let patterns = catalog.iter().filter(|rule| rule.starts_with("patterns/"));
    assert_eq!(patterns.count(), 8, "{catalog:?}");
    assert!(catalog.contains(&"standards.md".to_string()));
    assert!(project.repo.exists(".lgtm/evidence"));

    assert_eq!(project.repo.read_json(BRIDGE), bridge_with_entry());
    let lsp = project.repo.read_json(".pi/pi-lsp.json");
    let servers = lsp["servers"].as_object().expect("servers");
    assert_eq!(servers.keys().collect::<Vec<_>>(), ["rust-analyzer"]);
    let agents = project.repo.read("AGENTS.md");
    assert_eq!(agents.matches(GUIDANCE_START).count(), 1);
    assert_eq!(agents.matches(GUIDANCE_END).count(), 1);

    let record = project.assert_only_record(PROJECT_EXTENSION, "pi");
    for guidance in [BRIDGE, "AGENTS.md", ".claude/rules/standards.md"] {
        assert!(project.is_guidance(&record, guidance), "{guidance}");
    }
}

#[cfg(unix)]
#[test]
fn a_second_bare_init_changes_no_byte_of_the_project_or_home() {
    let project = Project::with_language_server();
    project.succeed(DEFAULT);
    let before = project.snapshots();

    let second = project.succeed(DEFAULT);

    assert!(second.contains("files: already up to date"), "{second}");
    project.assert_untouched(&before, "second init");
    assert_eq!(project.records().len(), 1);
}

#[test]
fn bare_init_without_a_language_server_writes_no_server_file() {
    let project = Project::new();

    let preview = project.succeed(&["init", "--dry-run"]);
    let install = project.succeed(DEFAULT);

    assert!(!preview.contains("pi-lsp.json"), "{preview}");
    assert!(!install.contains("pi-lsp.json"), "{install}");
    let mut expected = paths(DEFAULT_FILES);
    expected.remove(".pi/pi-lsp.json");
    assert_eq!(project.installed().1, expected);
}

/// Preview, check that nothing moved, then install and compare the two.
#[track_caller]
fn assert_preview_matches_install(project: &Project, selection: &[&str], context: &str) {
    let before = project.snapshots();
    let preview = project.succeed(&[selection, &["--dry-run"]].concat());
    assert!(preview.contains("note: dry-run: no files changed"));
    project.assert_untouched(&before, context);

    let install = project.succeed(selection);
    let planned = reported_files(&preview);
    assert_eq!(planned, reported_files(&install), "{context}");
    let changed = changed_files(&before.0, &snapshot(project.repo.path()));
    assert_eq!(planned, changed, "{context}");
}

#[cfg(unix)]
#[test]
fn preview_lists_exactly_what_each_selection_writes() {
    for selection in [DEFAULT, CLAUDE, PI, ANTIGRAVITY, CODEX] {
        let fresh = Project::with_language_server();
        assert_preview_matches_install(&fresh, selection, &format!("fresh {selection:?}"));
    }

    // Drift that needs both kinds of backup, and an owner manifest to merge.
    let drifted = Project::with_language_server();
    drifted.succeed(DEFAULT);
    let current = drifted.repo.read(PROJECT_EXTENSION);
    let older = current.replace(env!("CARGO_BIN_EXE_lgtm"), "/older/lgtm");
    assert_ne!(older, current);
    drifted.repo.write(PROJECT_EXTENSION, &older);
    drifted.repo.write(".claude/rules/rust.md", "# Local\n");
    drifted.repo.write(BRIDGE, r#"{"entries":[]}"#);
    assert_preview_matches_install(&drifted, DEFAULT, "drifted");
    assert_eq!(drifted.repo.read(".pi/extensions/lgtm.ts.bak"), older);
    let rule_backup = rust_rule_backup_path("# Local\n");
    assert_eq!(drifted.repo.read(&rule_backup), "# Local\n");

    let collision = Project::with_language_server();
    collision.repo.write(PROJECT_EXTENSION, "export {};\n");
    assert_preview_matches_install(&collision, DEFAULT, "collision");
}

#[cfg(unix)]
#[test]
fn an_explicit_agent_installs_only_its_own_files() {
    const SHARED: &[&str] = &[".gitignore", ".lgtm/config.json", ".lgtm/execpolicy.json"];
    let pi_files = [
        PROJECT_EXTENSION,
        ".pi/pi-lsp.json",
        ".pi/settings.json",
        "AGENTS.md",
    ];
    // Selection, files beside the shared ones, rule count, and record target.
    let cases: [(&[&str], &[&str], usize, &str); 4] = [
        (
            CLAUDE,
            &[".claude/settings.json"],
            34,
            ".claude/settings.json",
        ),
        (PI, &pi_files, 34, PROJECT_EXTENSION),
        (ANTIGRAVITY, &[BRIDGE], 34, BRIDGE),
        (
            CODEX,
            &[".codex/hooks.json", "AGENTS.md"],
            0,
            ".codex/hooks.json",
        ),
    ];
    for (selection, own, rules, target) in cases {
        let project = Project::with_language_server();
        project.succeed(selection);

        let (catalog, rest) = project.installed();
        assert_eq!(rest, paths(&[SHARED, own].concat()), "{selection:?}");
        assert_eq!(catalog.len(), rules, "{selection:?}");
        let agent = selection.last().expect("agent");
        project.assert_only_record(target, agent);
        if selection == ANTIGRAVITY {
            assert_eq!(project.repo.read_json(BRIDGE), bridge_without_entry());
        }
        if selection == CODEX {
            let agents = project.repo.read("AGENTS.md");
            assert!(!agents.contains(GUIDANCE_START), "Codex text is unmarked");
        }

        let before = project.snapshots();
        project.succeed(selection);
        project.assert_untouched(&before, &format!("second {selection:?}"));
    }
}

#[test]
fn explicit_antigravity_ignores_settings_of_agents_it_does_not_install() {
    let project = Project::new();
    for unrelated in [
        ".claude/settings.json",
        ".pi/settings.json",
        ".pi/pi-lsp.json",
        ".codex/hooks.json",
    ] {
        project.repo.write(unrelated, "{ malformed");
    }

    project.succeed(ANTIGRAVITY);

    assert_eq!(project.repo.read_json(BRIDGE), bridge_without_entry());
    assert_eq!(project.repo.read(".claude/settings.json"), "{ malformed");
}

#[test]
fn default_init_after_antigravity_moves_the_entry_rule_to_agents_md() {
    let project = Project::new();
    project.succeed(ANTIGRAVITY);
    assert_eq!(project.repo.read_json(BRIDGE), bridge_without_entry());

    project.succeed(DEFAULT);

    assert_eq!(project.repo.read_json(BRIDGE), bridge_with_entry());
    let agents = project.repo.read("AGENTS.md");
    assert_eq!(agents.matches(GUIDANCE_START).count(), 1);

    let before = project.snapshots();
    project.succeed(DEFAULT);
    project.assert_untouched(&before, "second default init");
}

#[test]
fn explicit_antigravity_excludes_the_entry_rule_only_beside_a_managed_entry() {
    let managed = Project::new();
    managed.succeed(PI);
    let agents = managed.repo.read("AGENTS.md");
    managed.succeed(ANTIGRAVITY);
    assert_eq!(managed.repo.read_json(BRIDGE), bridge_with_entry());
    assert_eq!(managed.repo.read("AGENTS.md"), agents);

    let owned = Project::new();
    owned.repo.write("AGENTS.md", "# House rules\n");
    owned.succeed(ANTIGRAVITY);
    assert_eq!(owned.repo.read_json(BRIDGE), bridge_without_entry());
    assert_eq!(owned.repo.read("AGENTS.md"), "# House rules\n");

    // The entry marker alone brings none of the standards.
    let marker = "<!-- lgtm-entry-document: standards-v1 -->";
    let marked = Project::new();
    let document = format!("{GUIDANCE_START}\n{marker}\n{GUIDANCE_END}\n");
    marked.repo.write("AGENTS.md", &document);
    for _ in 0..2 {
        marked.succeed(ANTIGRAVITY);
        assert_eq!(marked.repo.read_json(BRIDGE), bridge_without_entry());
        assert_eq!(marked.repo.read("AGENTS.md"), document);
    }
}

#[cfg(unix)]
#[test]
fn default_init_completes_an_earlier_single_agent_install() {
    let fresh = Project::with_language_server();
    fresh.succeed(DEFAULT);
    let expected = snapshot(fresh.repo.path());
    // A Pi install shares the default record; a Claude one keeps its own.
    for (selection, records) in [(CLAUDE, 2), (PI, 1)] {
        let project = Project::with_language_server();
        project.succeed(selection);

        project.succeed(DEFAULT);

        let context = format!("{selection:?} then default");
        assert_same(&expected, &snapshot(project.repo.path()), &context);
        assert_eq!(project.records().len(), records, "{context}");
    }
}

#[test]
fn default_init_keeps_a_foreign_pi_extension_and_installs_the_rest() {
    let project = Project::new();
    let extension = "export default function owner() {}\n";
    project.repo.write(PROJECT_EXTENSION, extension);

    let stdout = project.succeed(DEFAULT);

    let note = "note: preserved existing .pi/extensions/lgtm.ts; \
                Pi enforcement is not installed at project scope";
    assert_eq!(stdout.matches(note).count(), 1, "{stdout}");
    assert_eq!(project.repo.read(PROJECT_EXTENSION), extension);
    assert!(!project.repo.exists(".pi/extensions/lgtm.ts.bak"));
    assert!(project.repo.exists(".claude/settings.json"));
    assert!(project.repo.read("AGENTS.md").contains(GUIDANCE_START));
    assert_eq!(project.repo.read_json(BRIDGE), bridge_with_entry());
    let record = project.assert_only_record(".claude/settings.json", "claude");
    for guidance in [BRIDGE, "AGENTS.md"] {
        assert!(project.is_guidance(&record, guidance), "{guidance}");
    }
}

#[test]
fn default_init_appends_its_entry_after_owner_and_codex_guidance() {
    let codex = Project::new();
    codex.succeed(CODEX);
    let owner = Project::new();
    owner.repo.write("AGENTS.md", "# House rules\n\nKeep this.");
    for (project, case) in [(codex, "Codex"), (owner, "owner")] {
        let existing = project.repo.read("AGENTS.md");
        let hooks = project.repo.path().join(".codex/hooks.json");
        let hooks_before = fs::read(&hooks).ok();

        project.succeed(DEFAULT);

        let merged = project.repo.read("AGENTS.md");
        let appended = merged.strip_prefix(&existing).expect(case);
        assert!(appended.trim_start().starts_with(GUIDANCE_START), "{case}");
        assert_eq!(merged.matches(GUIDANCE_START).count(), 1, "{case}");
        assert_eq!(fs::read(&hooks).ok(), hooks_before, "{case}");
        let before = project.snapshots();
        project.succeed(DEFAULT);
        project.assert_untouched(&before, case);
    }
}

#[test]
fn an_agents_override_warning_appears_only_where_the_entry_is_installed() {
    let warning = "AGENTS.override.md takes precedence over AGENTS.md";
    for (selection, is_warned) in [(DEFAULT, true), (PI, true), (ANTIGRAVITY, false)] {
        let project = Project::new();
        project.repo.write("AGENTS.override.md", "# Override\n");
        for args in [&[selection, &["--dry-run"]].concat()[..], selection] {
            let stdout = project.succeed(args);
            assert_eq!(stdout.contains(warning), is_warned, "{args:?}: {stdout}");
        }
        assert_eq!(project.repo.read("AGENTS.override.md"), "# Override\n");
    }
}

#[test]
fn default_init_leaves_a_pi_worker_the_owner_decided_about() {
    let worker = |project: &Project| {
        let settings = project.repo.read_json(".pi/settings.json");
        settings["subagents"]["agentOverrides"]["worker"].clone()
    };
    let undecided = Project::new();
    undecided.succeed(DEFAULT);
    assert_eq!(worker(&undecided), json!({"tools": "inherit"}));

    let defined = Project::new();
    let agent = "---\nname: worker\ndescription: Owner worker\n---\nWork.\n";
    defined.repo.write(".pi/agents/worker.md", agent);
    defined.succeed(DEFAULT);
    assert_eq!(worker(&defined), Value::Null);
    assert_eq!(defined.repo.read(".pi/agents/worker.md"), agent);

    let disabled = Project::new();
    disabled.home.write(
        ".pi/agent/settings.json",
        r#"{"subagents":{"disableBuiltins":true}}"#,
    );
    disabled.succeed(DEFAULT);
    assert_eq!(worker(&disabled), Value::Null);
}

#[test]
fn default_init_appends_to_an_owner_bridge_without_reordering_it() {
    let project = Project::new();
    let mut expected = json!({
        "custom": {"keep": [3, 1, 2]},
        "inherits": [{"path": ".claude/rules", "exclude": ["a.md"], "note": "kept"}],
        "entries": [
            {"path": "docs/z", "exclude": ["b.md", "a.md"], "extra": null},
            {"path": "docs/a", "include_only": ["only.md"]},
            {"path": "docs/z", "exclude": ["b.md", "a.md"], "extra": null},
        ],
    });
    project.repo.write(BRIDGE, &expected.to_string());

    project.succeed(DEFAULT);

    let ours = bridge_with_entry()["entries"].clone();
    expected["entries"]
        .as_array_mut()
        .expect("entries")
        .extend(ours.as_array().expect("entries").iter().cloned());
    assert_eq!(project.repo.read_json(BRIDGE), expected);
    let before = project.snapshots();
    project.succeed(DEFAULT);
    project.assert_untouched(&before, "second init");
}

#[test]
fn owner_bridge_filters_are_kept_and_never_bypassed() {
    // Owner filters on the top directory, and the exclusions the default adds.
    let cases = [
        (json!({}), Some(json!(["standards.md"]))),
        (
            json!({"exclude": ["z.md", "a.md"]}),
            Some(json!(["z.md", "a.md", "standards.md"])),
        ),
        (
            json!({"exclude": ["standards"]}),
            Some(json!(["standards"])),
        ),
        (json!({"include_only": ["rust.md"]}), None),
        (json!({"include_only": []}), None),
        (
            json!({"include_only": ["rust.md"], "exclude": ["a.md"]}),
            Some(json!(["a.md"])),
        ),
        (
            json!({"include_only": ["standards.md", "rust.md"]}),
            Some(json!(["standards.md"])),
        ),
    ];
    for (filters, exclude) in cases {
        let mut top = filters.clone();
        top["path"] = json!(".claude/rules");
        let patterns = json!({"path": ".claude/rules/patterns", "include_only": ["rust.md"]});
        let owner = json!({"entries": [patterns, top]}).to_string();

        // Without a managed entry, no filter needs to change.
        let explicit = Project::new();
        explicit.repo.write(BRIDGE, &owner);
        explicit.succeed(ANTIGRAVITY);
        assert_eq!(explicit.repo.read(BRIDGE), owner, "explicit {filters}");

        let project = Project::new();
        project.repo.write(BRIDGE, &owner);
        project.succeed(DEFAULT);
        if exclude.as_ref() == filters.get("exclude") {
            assert_eq!(project.repo.read(BRIDGE), owner, "{filters}: rewritten");
        }
        if let Some(exclude) = exclude {
            top["exclude"] = exclude;
        }
        assert_eq!(
            project.repo.read_json(BRIDGE),
            json!({"entries": [patterns, top]}),
            "{filters}"
        );
    }
}

#[test]
fn other_spellings_of_the_rule_directories_are_not_duplicated() {
    let project = Project::new();
    let root = fs::canonicalize(project.repo.path()).expect("project root");
    let root = root.to_str().expect("UTF-8 root");
    let absolute = format!("{root}/.claude/rules");
    for top in [
        "./.claude/rules",
        ".claude/rules/",
        ".claude//rules",
        &absolute,
    ] {
        let patterns = format!("{}/patterns/", top.trim_end_matches('/'));
        let owner = json!({"entries": [
            {"path": top, "exclude": ["standards.md"]},
            {"path": patterns},
            {"path": top, "exclude": ["standards.md"]},
        ]})
        .to_string();
        project.repo.write(BRIDGE, &owner);

        project.succeed(DEFAULT);

        assert_eq!(project.repo.read(BRIDGE), owner, "{top}");
    }
}

#[test]
fn an_unreadable_bridge_is_refused_without_touching_the_project_or_home() {
    let malformed = "existing settings are malformed";
    let not_object = "existing settings are not a JSON object";
    let cases: [(&[u8], &str); 13] = [
        (b"", malformed),
        (b"{\"custom\": 01}", malformed),
        (b"{\"custom\": 1.}", malformed),
        (b"{\"custom\": 1e+}", malformed),
        (b"{\"custom\": -}", malformed),
        (b" \n\t", malformed),
        (b"{\"entries\": [}", malformed),
        (b"[]", not_object),
        (b"\"text\"", not_object),
        (b"7", not_object),
        (b"null", not_object),
        (b"{\"custom\":\"\xff\"}", "read failed"),
        (b"\xff\xfe{\0}\0", "read failed"),
    ];
    for (contents, reason) in cases {
        let project = Project::new();
        project.repo.write(BRIDGE, "");
        fs::write(project.repo.path().join(BRIDGE), contents).expect("bridge bytes");
        for selection in [DEFAULT, ANTIGRAVITY] {
            project.assert_refused(selection, BRIDGE, reason);
        }
    }
}

#[test]
fn a_mistyped_bridge_field_is_named_without_touching_the_project_or_home() {
    let cases = [
        (json!({"exclude": false}), "exclude"),
        (json!({"exclude": "a.md"}), "exclude"),
        (json!({"exclude": ["ok", 1]}), "exclude"),
        (json!({"include_only": null}), "include_only"),
        (json!({"include_only": {}}), "include_only"),
        (json!({"include_only": ["ok", 1]}), "include_only"),
        (json!({"entries": {}}), "entries"),
        (json!({"entries": null}), "entries"),
        (json!({"inherits": "a"}), "inherits"),
        (json!({"entries": ["a"]}), "entries[0]"),
        (json!({"entries": [{"path": "a"}, {}]}), "entries[1].path"),
        (json!({"entries": [{"path": 1}]}), "entries[0].path"),
        (json!({"entries": [{"path": " "}]}), "entries[0].path"),
        (json!({"inherits": [null]}), "inherits[0]"),
        (json!({"inherits": [{"path": []}]}), "inherits[0].path"),
        (
            json!({"entries": [{"path": "a", "exclude": "b"}]}),
            "entries[0].exclude",
        ),
        (
            json!({"entries": [{"path": "a", "include_only": [1]}]}),
            "entries[0].include_only",
        ),
        (
            json!({"inherits": [{"path": "a", "exclude": null}]}),
            "inherits[0].exclude",
        ),
    ];
    for (manifest, field) in cases {
        let project = Project::new();
        project.repo.write(BRIDGE, &manifest.to_string());
        for selection in [DEFAULT, ANTIGRAVITY] {
            project.assert_refused(selection, BRIDGE, &format!("field={field} "));
        }
    }
}

/// Serialize `manifest` with a filler field that brings it to `length` bytes.
fn padded(mut manifest: Value, length: usize) -> String {
    manifest["pad"] = json!("");
    let filler = length - manifest.to_string().len();
    manifest["pad"] = json!("x".repeat(filler));
    let text = manifest.to_string();
    assert_eq!(text.len(), length);
    text
}

#[test]
fn the_size_cap_applies_to_guidance_before_and_after_its_merge() {
    let too_large = "file exceeds maximum size";
    let project = Project::new();

    project
        .repo
        .write(BRIDGE, &padded(bridge_with_entry(), READ_CAP + 1));
    project.assert_refused(DEFAULT, BRIDGE, too_large);

    // Readable at exactly the cap, but the missing entries no longer fit.
    project
        .repo
        .write(BRIDGE, &padded(json!({"entries": []}), READ_CAP));
    project.assert_refused(DEFAULT, BRIDGE, too_large);

    let at_cap = padded(bridge_with_entry(), READ_CAP);
    project.repo.write(BRIDGE, &at_cap);
    project.repo.write("AGENTS.md", &"x".repeat(READ_CAP));
    project.assert_refused(DEFAULT, "AGENTS.md", too_large);

    project.repo.write("AGENTS.md", "# House rules\n");
    project.succeed(DEFAULT);
    assert!(
        project.repo.read(BRIDGE) == at_cap,
        "a full-size file stays"
    );
}

#[cfg(unix)]
#[test]
fn a_linked_or_special_bridge_is_refused_without_following_it() {
    // Workspace discovery walks the project first and already refuses the link.
    let link_refused = "discovery refused symlink";
    // Links lead into HOME, whose snapshot then shows any write.
    for (link, redirected) in [(BRIDGE, "elsewhere"), (".agents", "elsewhere/rules.json")] {
        let project = Project::new();
        project.home.write(redirected, r#"{"entries":[]}"#);
        let path = project.repo.path().join(link);
        fs::create_dir_all(path.parent().expect("parent")).expect("link parent");
        std::os::unix::fs::symlink(project.home.path().join("elsewhere"), path).expect("link");
        for selection in [DEFAULT, ANTIGRAVITY] {
            project.assert_refused(selection, link, link_refused);
        }
    }

    let not_regular = "file destination exists and is not a regular file";
    let directory = Project::new();
    directory.repo.write(".agents/rules.json/owner.txt", "keep");
    directory.assert_refused(DEFAULT, BRIDGE, not_regular);

    let fifo = Project::new();
    fs::create_dir(fifo.repo.path().join(".agents")).expect("parent");
    let made = bounded_output(Command::new("mkfifo").arg(fifo.repo.path().join(BRIDGE))).status;
    assert!(made.success(), "mkfifo failed: {made}");
    fifo.assert_refused(DEFAULT, BRIDGE, not_regular);

    let parent = Project::new();
    parent.repo.write(".agents", "a file");
    parent.assert_refused(
        DEFAULT,
        ".agents",
        "parent path exists and is not a directory",
    );
}

#[test]
fn malformed_guidance_markers_are_refused_without_touching_the_project_or_home() {
    let partial = "found only one Pi managed-block marker";
    let duplicate = "found duplicate Pi managed-block markers";
    let cases = [
        (format!("# Owner\n{GUIDANCE_START}\n"), partial),
        (format!("# Owner\n{GUIDANCE_END}\n"), partial),
        (format!("{GUIDANCE_END}\n{GUIDANCE_START}\n"), partial),
        (
            format!("{GUIDANCE_START}\n{GUIDANCE_END}\n").repeat(2),
            duplicate,
        ),
        (
            format!("{GUIDANCE_START}\n{GUIDANCE_START}\n{GUIDANCE_END}\n"),
            duplicate,
        ),
    ];
    for (agents, reason) in cases {
        let project = Project::new();
        project.repo.write("AGENTS.md", &agents);
        // Antigravity alone reads the markers to choose its manifest.
        for selection in [DEFAULT, PI, ANTIGRAVITY] {
            project.assert_refused(selection, "AGENTS.md", reason);
        }
    }
}

#[test]
fn any_invalid_default_input_stops_every_selected_agent() {
    let cases = [
        (".lgtm/config.json", "{", "existing config is malformed"),
        (
            ".lgtm/execpolicy.json",
            "[]",
            "execpolicy config is malformed",
        ),
        (
            ".claude/settings.json",
            "{",
            "existing settings are malformed",
        ),
        (
            ".claude/settings.json",
            r#"{"hooks":[]}"#,
            "existing settings have a non-object hooks value",
        ),
        (".pi/settings.json", "{", "existing Pi config is malformed"),
        (".pi/pi-lsp.json", "[]", "existing Pi config is malformed"),
    ];
    for (path, contents, reason) in cases {
        let project = Project::new();
        project.repo.write(path, contents);
        project.assert_refused(DEFAULT, path, reason);
    }
}

#[test]
fn an_unsafe_backup_is_refused_without_replacing_the_file_it_protects() {
    let rule = Project::new();
    let rule_backup = rust_rule_backup_path("# Local\n");
    rule.repo.write(".claude/rules/rust.md", "# Local\n");
    rule.repo.write(&rule_backup, "something else\n");
    rule.assert_refused(DEFAULT, &rule_backup, "existing rule backup differs");

    let extension = Project::new();
    extension.succeed(DEFAULT);
    let current = extension.repo.read(PROJECT_EXTENSION);
    let older = current.replace(env!("CARGO_BIN_EXE_lgtm"), "/older/lgtm");
    assert_ne!(older, current);
    extension.repo.write(PROJECT_EXTENSION, &older);
    let extension_backup = format!("{PROJECT_EXTENSION}.bak");
    extension.repo.write(&extension_backup, "owner notes\n");
    extension.assert_refused(
        DEFAULT,
        &extension_backup,
        "existing Pi backup is not a canonical LGTM extension",
    );
}

#[cfg(unix)]
#[test]
fn a_linked_rule_backup_is_refused_without_following_it() {
    let project = Project::new();
    let backup = rust_rule_backup_path("# Local\n");
    project.repo.write(".claude/rules/rust.md", "# Local\n");
    project.home.write("elsewhere", "# Local\n");
    std::os::unix::fs::symlink(
        project.home.path().join("elsewhere"),
        project.repo.path().join(&backup),
    )
    .expect("link");
    project.assert_refused(DEFAULT, &backup, "refusing to write through a symlink");
}

#[test]
fn an_unreadable_compatibility_policy_stops_only_the_new_full_selections() {
    const POLICY: &str = ".lgtm/execpolicy.json";
    let repeated = r#"{"custom":1,"\u0063ustom":2}"#;
    for contents in ["{", "[]", "legacy text\n", repeated] {
        for (agent, is_rejected) in [
            (None, true),
            (Some("antigravity"), true),
            (Some("claude"), false),
            (Some("pi"), false),
            (Some("codex"), false),
        ] {
            let repo = TempRepo::new();
            let home = TempRepo::new();
            repo.write(POLICY, contents);
            let mut args = vec!["init", "--accept-guesses"];
            if let Some(agent) = agent {
                args.extend(["--agent", agent]);
            }

            let output = bounded_output(
                Command::new(env!("CARGO_BIN_EXE_lgtm"))
                    .args(&args)
                    .current_dir(repo.path())
                    .env("HOME", home.path()),
            );

            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.success(), !is_rejected, "{args:?}: {stderr}");
            assert_eq!(repo.read(POLICY), contents, "{args:?}");
            if is_rejected {
                assert!(
                    stderr.contains("execpolicy config is malformed"),
                    "{stderr}"
                );
                let files = fs::read_dir(repo.path()).expect("project").count();
                let policy_files = fs::read_dir(repo.path().join(".lgtm")).expect("policy");
                assert_eq!((files, policy_files.count()), (1, 1), "{args:?}");
                assert_eq!(fs::read_dir(home.path()).expect("HOME").count(), 0);
            }
        }
    }
}

/// A manifest that needs a merge, whose numbers no native type can hold, and
/// its merged form. Both omit whitespace; the merge sorts object keys.
fn exact_number_manifests(rules: &str, patterns: &str) -> (String, String) {
    const LOOKALIKE: &str = r#""lookalike":"-0\"1.2300E+040\"\\7""#;
    const PRIVATE: &str = r#""private":{"$serde_json::private::Number":"17"}"#;
    const TOKENS: &str =
        r#""tokens":[-9223372036854775809,0.12345678901234567890100,-0,1.2300E+040]"#;
    let owner = format!(
        r#"{{"weight":18446744073709551617,"custom":{{{TOKENS},{PRIVATE},{LOOKALIKE}}},"inherits":[{{"path":"/shared","order":1.2300E+040}}],"entries":[{{"path":"{rules}","weight":-0}}]}}"#
    );
    let merged = format!(
        r#"{{"custom":{{{LOOKALIKE},{PRIVATE},{TOKENS}}},"entries":[{{"exclude":["standards.md"],"path":"{rules}","weight":-0}},{{"path":"{patterns}"}}],"inherits":[{{"order":1.2300E+040,"path":"/shared"}}],"weight":18446744073709551617}}"#
    );
    (owner, merged)
}

/// Drop the layout of a document whose strings hold no whitespace.
fn without_whitespace(document: &str) -> String {
    document.split_whitespace().collect()
}

#[test]
fn default_init_keeps_the_exact_text_of_owner_numbers() {
    let project = Project::new();
    let (owner, merged) = exact_number_manifests(".claude/rules", ".claude/rules/patterns");
    project.repo.write(BRIDGE, &owner);
    let before = project.snapshots();
    project.succeed(&["init", "--dry-run"]);
    project.assert_untouched(&before, "preview");

    project.succeed(DEFAULT);

    assert_eq!(without_whitespace(&project.repo.read(BRIDGE)), merged);
    let before = project.snapshots();
    project.succeed(DEFAULT);
    project.assert_untouched(&before, "second init");
}

#[test]
fn a_long_owner_number_counts_in_full_towards_the_size_cap() {
    let manifest = |digits: usize| format!(r#"{{"long":{}}}"#, "7".repeat(digits));
    let merged = |digits: usize| {
        let bridge = bridge_with_entry().to_string();
        let open = bridge.strip_suffix('}').expect("JSON object");
        format!("{open},\"long\":{}}}\n", "7".repeat(digits))
    };
    let largest = READ_CAP - merged(0).len();
    let project = Project::new();

    project.repo.write(BRIDGE, &manifest(largest + 1));
    project.assert_refused(DEFAULT, BRIDGE, "file exceeds maximum size");

    project.repo.write(BRIDGE, &manifest(largest));
    project.succeed(DEFAULT);
    let written = project.repo.read(BRIDGE);
    assert_eq!(written.len(), READ_CAP);
    assert!(written == merged(largest), "compact output differs");
    project.succeed(DEFAULT);
    assert!(project.repo.read(BRIDGE) == written, "second init");
}

#[test]
fn a_repeated_key_is_refused_before_it_can_drop_owner_content() {
    // The last two already hold LGTM's entries, so no merge would touch them.
    let complete = bridge_with_entry().to_string();
    let complete = complete.strip_suffix('}').expect("JSON object");
    let cases = [
        (r#"{"custom":1,"custom":2}"#.to_string(), "custom"),
        (
            r#"{"entries":[{"path":"docs/owner"}],"entries":[]}"#.to_string(),
            "entries",
        ),
        (r#"{"exclude":false,"exclude":[]}"#.to_string(), "exclude"),
        (
            r#"{"custom":{"flag":true,"\u0066lag":false}}"#.to_string(),
            "flag",
        ),
        (
            r#"{"entries":[{"path":"docs/a","path":"docs/b"}]}"#.to_string(),
            "path",
        ),
        (format!(r#"{complete},"custom":[[{{"a":1,"a":1}}]]}}"#), "a"),
        (format!(r#"{complete},"entries":[]}}"#), "entries"),
    ];
    for (contents, key) in cases {
        let project = Project::new();
        project.repo.write(BRIDGE, &contents);
        for selection in [DEFAULT, ANTIGRAVITY] {
            let reason = format!("malformed: path=./{BRIDGE} reason=duplicate key `{key}`");
            project.assert_refused(selection, BRIDGE, &reason);
        }
    }
}

#[test]
fn equal_keys_of_separate_objects_and_repeated_items_are_kept() {
    let project = Project::new();
    let complete = bridge_with_entry().to_string();
    let complete = complete.strip_suffix('}').expect("JSON object");
    let owner = format!(
        r#"{complete},"a":{{"a":{{"a":1}}}},"list":[{{"a":1}},{{"a":1}},18446744073709551617,18446744073709551617]}}"#
    );
    project.repo.write(BRIDGE, &owner);
    project.succeed(DEFAULT);
    assert_eq!(project.repo.read(BRIDGE), owner);
}

#[test]
fn default_init_keeps_valid_root_filters_and_unknown_fields() {
    let project = Project::new();
    let mut expected = json!({
        "exclude": ["z.md", "a.md"],
        "include_only": [],
        "custom": {"exclude": false, "include_only": null},
    });
    project.repo.write(BRIDGE, &expected.to_string());
    expected["entries"] = bridge_with_entry()["entries"].clone();
    for _ in 0..2 {
        project.succeed(DEFAULT);
        assert_eq!(project.repo.read_json(BRIDGE), expected);
    }
}

#[test]
fn init_never_uses_up_its_own_discovery_budget() {
    const ENTRY_LIMIT: usize = 4_096;
    let ignore = Some("**/.lgtm/evidence/\n");
    for (ordinary, ignore) in [(ENTRY_LIMIT - 3, ignore), (ENTRY_LIMIT, None)] {
        let project = Project::new();
        for index in 0..ordinary {
            project.repo.write(&format!("owner-{index}.txt"), "");
        }
        if let Some(ignore) = ignore {
            project.repo.write(".gitignore", ignore);
        }
        project.succeed(DEFAULT);

        let before = project.snapshots();
        let preview = project.succeed(&["init", "--dry-run"]);
        assert!(preview.contains("files: already up to date"), "{preview}");
        project.assert_untouched(&before, "preview");
        project.succeed(DEFAULT);
        project.assert_untouched(&before, "second init");
        project.assert_only_record(PROJECT_EXTENSION, "pi");

        // Everything else below `.agents` still counts.
        for index in ordinary..=ENTRY_LIMIT {
            project
                .repo
                .write(&format!(".agents/owner-{index}.txt"), "");
        }
        let before = project.snapshots();
        for args in [DEFAULT, &["init", "--dry-run"]] {
            let output = project.run(args);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
            let reason = "discovery exceeded 4096 admitted entries";
            assert!(stderr.contains(reason), "{args:?}: {stderr}");
            project.assert_untouched(&before, "over the limit");
        }
    }
}

#[test]
fn a_workspace_below_the_agents_directory_is_still_discovered() {
    let repo = TempRepo::new();
    repo.write(BRIDGE, "{}");
    repo.write(".agents/tool/Cargo.toml", "[package]\nname = \"tool\"\n");
    let workspaces = lgtm::discovery::discover(repo.path()).expect("discovery");
    let found: Vec<_> = workspaces
        .iter()
        .map(|workspace| (workspace.root.as_path(), workspace.language.as_str()))
        .collect();
    assert_eq!(found, [(Path::new(".agents/tool"), "rust")]);
}

#[cfg(unix)]
#[test]
fn an_unrelated_entry_in_the_evidence_directory_does_not_stop_init() {
    for selection in [DEFAULT, CLAUDE, PI, ANTIGRAVITY, CODEX] {
        let project = Project::new();
        let link = project.repo.path().join(".lgtm/evidence/entry");
        fs::create_dir_all(link.parent().expect("parent")).expect("evidence directory");
        std::os::unix::fs::symlink("missing-target", &link).expect("link");
        let before = project.snapshots();
        project.succeed(&[selection, &["--dry-run"]].concat());
        project.assert_untouched(&before, &format!("{selection:?} preview"));

        project.succeed(selection);

        let target = fs::read_link(&link).expect("the link stays");
        assert_eq!(target, Path::new("missing-target"), "{selection:?}");
    }
}

#[cfg(unix)]
#[test]
fn an_evidence_path_that_is_not_a_real_directory_is_refused() {
    for selection in [DEFAULT, CLAUDE, PI, ANTIGRAVITY, CODEX] {
        for culprit in [".lgtm/evidence", ".lgtm"] {
            let file = Project::new();
            file.repo.write(culprit, "owner\n");
            file.assert_refused(selection, culprit, "not a directory");

            // The link leads into HOME, whose snapshot then shows any write.
            let linked = Project::new();
            fs::create_dir(linked.home.path().join("elsewhere")).expect("link target");
            let link = linked.repo.path().join(culprit);
            fs::create_dir_all(link.parent().expect("parent")).expect("link parent");
            std::os::unix::fs::symlink(linked.home.path().join("elsewhere"), &link).expect("link");
            linked.assert_refused(selection, culprit, "symlink");
        }
    }
}

const CLAUDE_SETTINGS: &str = ".claude/settings.json";
const PI_SETTINGS: &str = ".pi/settings.json";
const PI_LSP: &str = ".pi/pi-lsp.json";
/// One route in the flat shape, which a merge moves below `servers`.
const FLAT_LSP: &str = r#"{ "mine": {"command":["mine"],"extensions":[".mine"]} }"#;

#[cfg(unix)]
#[test]
fn a_foreign_pi_extension_keeps_init_away_from_its_settings() {
    let outdated = r#"{ "packages": ["npm:rtfd-pi"], "theme": "dark" }"#;
    for selection in [DEFAULT, PI] {
        for existing in [None, Some([outdated, FLAT_LSP])] {
            let context = format!("{selection:?}, existing: {}", existing.is_some());
            let project = Project::with_language_server();
            project.repo.write(PROJECT_EXTENSION, "export {};\n");
            let files = [PI_SETTINGS, PI_LSP];
            for (file, contents) in files.iter().zip(existing.iter().flatten()) {
                project.repo.write(file, contents);
            }

            let preview = project.succeed(&[selection, &["--dry-run"]].concat());
            assert_preview_matches_install(&project, selection, &context);
            let install = project.succeed(selection);

            for (index, file) in files.iter().enumerate() {
                let kept = fs::read_to_string(project.repo.path().join(file)).ok();
                let owner = existing.map(|contents| contents[index]);
                assert_eq!(kept.as_deref(), owner, "{context}");
                for report in [&preview, &install] {
                    assert!(!report.contains(file), "{context}: {report}");
                }
            }
            assert_eq!(project.repo.read(PROJECT_EXTENSION), "export {};\n");
            assert!(project.repo.read("AGENTS.md").contains(GUIDANCE_START));
        }

        let invalid = Project::new();
        invalid.repo.write(PROJECT_EXTENSION, "export {};\n");
        invalid.repo.write(PI_LSP, r#"{"servers":[]}"#);
        invalid.assert_refused(selection, PI_LSP, "servers must be an object");
    }
}

#[test]
fn pi_init_refuses_every_open_route_to_the_standards_in_an_owner_manifest() {
    let open = |index: usize| {
        format!(
            "entries[{index}] can load standards.md alongside the managed AGENTS.md block; --agent pi cannot change this manifest. Run lgtm init for all project surfaces or lgtm init --rules-only for guidance only."
        )
    };
    let project = Project::new();
    let root = fs::canonicalize(project.repo.path()).expect("project root");
    let excluded = json!({"path": ".claude/rules", "exclude": ["standards.md"]});
    let cases = [
        (0, json!([{"path": ".claude/rules"}])),
        (0, json!([{"path": "./.claude//rules/"}])),
        (0, json!([{"path": root.join(".claude/rules")}])),
        (
            0,
            json!([{"path": ".claude/rules", "exclude": ["rust.md"]}]),
        ),
        (
            0,
            json!([{"path": ".claude/rules", "include_only": ["standards.md"]}]),
        ),
        (
            0,
            json!([{"path": ".claude/rules", "include_only": ["rust", "standards"]}]),
        ),
        (
            2,
            json!([excluded, {"path": "docs"}, {"path": "./.claude/rules"}]),
        ),
        (
            1,
            json!([{"path": ".claude/rules/standards.md"}, {"path": ".claude/rules"}]),
        ),
    ];
    for (index, entries) in cases {
        let manifest = json!({"entries": entries, "exclude": ["standards.md"]});
        project.repo.write(BRIDGE, &manifest.to_string());
        project.assert_refused(PI, BRIDGE, &open(index));
    }
    assert!(!project.home.exists(".local"), "nothing is registered");
}

/// Pi init must succeed twice beside `manifest`, report `warning` only, and
/// neither change nor enroll the manifest.
#[track_caller]
fn assert_pi_accepts(project: &Project, manifest: &[u8], warning: Option<&str>) {
    let context = String::from_utf8_lossy(&manifest[..manifest.len().min(200)]).into_owned();
    let path = project.repo.path().join(BRIDGE);
    for args in [&[PI, &["--dry-run"]].concat()[..], PI, PI] {
        let stdout = project.succeed(args);
        let reported = stdout
            .lines()
            .filter(|line| line.contains("duplicate standards"));
        let reported: Vec<_> = reported.collect();
        assert_eq!(reported.len(), usize::from(warning.is_some()), "{context}");
        if let Some(warning) = warning {
            assert!(reported[0].contains(warning), "{context}: {stdout}");
        }
        assert!(fs::read(&path).expect("manifest") == manifest, "{context}");
    }
    let record = project.assert_only_record(PROJECT_EXTENSION, "pi");
    assert!(!project.is_guidance(&record, BRIDGE), "{context}");
}

#[test]
fn pi_init_accepts_a_manifest_without_an_open_route_to_the_standards() {
    let named = "warning: .agents/rules.json entries[0] explicitly names standards.md; --agent pi left the manifest unchanged. Check for duplicate standards in Antigravity.";
    let top = |filters: Value| {
        let mut entry = filters;
        entry["path"] = json!(".claude/rules");
        json!({"entries": [entry]})
    };
    let cases = [
        (json!({}), None),
        (json!({"entries": []}), None),
        (json!({"inherits": [{"path": ".claude/rules"}]}), None),
        (
            json!({"entries": [{"path": ".claude/rules/patterns"}]}),
            None,
        ),
        (
            json!({"entries": [{"path": ".claude/rules/../rules"}]}),
            None,
        ),
        (top(json!({"exclude": ["standards"]})), None),
        (top(json!({"exclude": ["standards.md"]})), None),
        (top(json!({"include_only": ["rust.md"]})), None),
        (top(json!({"include_only": []})), None),
        (
            top(json!({"include_only": ["standards"], "exclude": ["standards.md"]})),
            Some(named),
        ),
        (
            json!({"entries": [{"path": "./.claude/rules/standards.md"}]}),
            Some(named),
        ),
    ];
    for (manifest, warning) in cases {
        let project = Project::new();
        let manifest = manifest.to_string();
        project.repo.write(BRIDGE, &manifest);
        assert_pi_accepts(&project, manifest.as_bytes(), warning);
    }
}

#[test]
fn pi_init_reports_a_manifest_it_cannot_check_and_leaves_it_alone() {
    let unchecked =
        "Could not check .agents/rules.json for duplicate standards; --agent pi left it unchanged.";
    let open = r#"{"entries":[{"path":".claude/rules"}]"#;
    let oversized = format!(r#"{open},"pad":"{}"}}"#, "x".repeat(READ_CAP));
    let cases: [&[u8]; 7] = [
        b"",
        b"{ malformed",
        br#"{"entries":[{"path":".claude/rules"}],"entries":[]}"#,
        br#"{"entries":{}}"#,
        b"[]",
        b"{\"entries\":[],\"text\":\"\xff\"}",
        oversized.as_bytes(),
    ];
    for contents in cases {
        let project = Project::new();
        project.repo.write(BRIDGE, "");
        fs::write(project.repo.path().join(BRIDGE), contents).expect("manifest");
        assert_pi_accepts(&project, contents, Some(unchecked));
    }

    let directory = Project::new();
    directory
        .repo
        .write(".agents/rules.json/owner.txt", "keep\n");
    let stdout = directory.succeed(PI);
    assert_eq!(stdout.matches(unchecked).count(), 1, "{stdout}");
    assert_eq!(
        directory.repo.read(".agents/rules.json/owner.txt"),
        "keep\n"
    );
}

#[cfg(unix)]
#[test]
fn pi_init_reports_special_and_unreadable_manifests_but_full_init_refuses_links() {
    use std::os::unix::fs::PermissionsExt;

    let unchecked = "Could not check .agents/rules.json for duplicate standards";
    let fifo = Project::new();
    fs::create_dir(fifo.repo.path().join(".agents")).expect("parent");
    let made = bounded_output(Command::new("mkfifo").arg(fifo.repo.path().join(BRIDGE))).status;
    assert!(made.success(), "mkfifo failed: {made}");
    assert_eq!(fifo.succeed(PI).matches(unchecked).count(), 1);

    let unreadable = Project::new();
    unreadable
        .repo
        .write(BRIDGE, r#"{"entries":[{"path":".claude/rules"}]}"#);
    let path = unreadable.repo.path().join(BRIDGE);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("chmod");
    // Root reads the file whatever its mode.
    if fs::read(&path).is_err() {
        assert_eq!(unreadable.succeed(PI).matches(unchecked).count(), 1);
    }

    let linked = Project::new();
    linked.home.write("rules.json", r#"{"entries":[]}"#);
    fs::create_dir(linked.repo.path().join(".agents")).expect("parent");
    std::os::unix::fs::symlink(
        linked.home.path().join("rules.json"),
        linked.repo.path().join(BRIDGE),
    )
    .expect("link");
    linked.assert_refused(PI, BRIDGE, "symlink");
}

/// Numbers that no native type holds as written, and strings like them.
const TOKENS: &str = r#""tokens":[18446744073709551617,18446744073709551616,-9223372036854775809,0.12345678901234567890100,-0,1.2300E+040,"-0","1.2300E+040"]"#;

#[cfg(unix)]
#[test]
fn default_init_keeps_owner_numbers_in_every_settings_file_it_merges() {
    let project = Project::new();
    for server in ["marksman", "biome", "ruff"] {
        project.bin.write_executable(server, "#!/bin/sh\n");
    }
    let hook = r#"{"command":"owner-hook","timeout":7.50,"type":"command"}"#;
    project.repo.write(
        CLAUDE_SETTINGS,
        &format!(
            r#"{{{TOKENS},"hooks":{{"PreToolUse":[{{"matcher":"Owner","hooks":[{hook}]}}]}}}}"#
        ),
    );
    let package = r#"{"extensions":[],"order":18446744073709551617,"source":"npm:owner"}"#;
    project.repo.write(
        PI_SETTINGS,
        &format!(r#"{{{TOKENS},"packages":[{{"source":"npm:rtfd-pi","order":5.0}},{package}]}}"#),
    );
    // More numbers than the values LGTM ships, so that neither can pass for the
    // other's index.
    let many: Vec<String> = (100..140).map(|number| format!("{number}.0")).collect();
    let many = format!(r#""many":[{}]"#, many.join(","));
    project.repo.write(
        PI_LSP,
        &format!(r#"{{"mine":{{"command":["mine"],"extensions":[".mine"],{many},{TOKENS}}}}}"#),
    );
    let before = project.snapshots();
    project.succeed(&["init", "--dry-run"]);
    project.assert_untouched(&before, "preview");

    project.succeed(DEFAULT);

    let expected: [(&str, &[&str]); 3] = [
        (CLAUDE_SETTINGS, &[TOKENS, hook, "lgtmhookstop"]),
        (PI_SETTINGS, &[TOKENS, package, "npm:pi-subagents"]),
        (
            PI_LSP,
            &[
                TOKENS,
                &many,
                r#"{"servers":{"biome":{"#,
                r#""maxAllowedComplexity":15}"#,
                r#""max-complexity":15}"#,
                r#""pushDiagnosticsGraceMs":3000}"#,
                r#""timeout":30000}"#,
            ],
        ),
    ];
    for (file, texts) in expected {
        let merged = without_whitespace(&project.repo.read(file));
        for text in texts {
            assert!(merged.contains(text), "{file}, {text}: {merged}");
        }
    }
    assert!(!project.repo.read(PI_SETTINGS).contains("rtfd-pi"));
    let before = project.snapshots();
    project.succeed(DEFAULT);
    project.assert_untouched(&before, "second init");
}

#[test]
fn the_server_timeout_is_judged_by_the_number_its_owner_wrote() {
    let server = r#""servers":{"mine":{"command":["mine"],"extensions":[".mine"],"grace":5}}"#;
    let kept = Project::new();
    // The first number has index zero, which is not a valid timeout itself. A
    // Markdown route or a missing server leaves nothing else to merge.
    let owner = format!(r#"{{"timeout":1.25,{server}}}"#);
    kept.repo.write(PI_LSP, &owner);
    kept.succeed(DEFAULT);
    assert_eq!(kept.repo.read(PI_LSP), owner);

    for timeout in ["0", "-0", "0.0", "-1", "1e-999", "1e999", r#""5""#, "null"] {
        let project = Project::new();
        let contents = format!(r#"{{{server},"timeout":{timeout}}}"#);
        project.repo.write(PI_LSP, &contents);
        project.assert_refused(DEFAULT, PI_LSP, "timeout must be a positive number");
    }
    let flat = Project::new();
    flat.repo.write(
        PI_LSP,
        r#"{"mine":{"command":["mine"],"extensions":[]},"timeout":5}"#,
    );
    flat.assert_refused(DEFAULT, PI_LSP, "timeout requires the wrapper shape");
}

#[cfg(unix)]
#[test]
fn a_merged_server_file_keeps_the_owner_timeout_as_written() {
    let project = Project::with_language_server();
    project
        .repo
        .write(PI_LSP, r#"{"timeout":1.250,"servers":{}}"#);
    project.succeed(DEFAULT);
    let merged = without_whitespace(&project.repo.read(PI_LSP));
    assert!(merged.contains(r#""timeout":1.250}"#), "{merged}");
    assert!(merged.contains("rust-analyzer"), "{merged}");
}

#[test]
fn policy_numbers_are_checked_as_written_and_a_policy_file_stays_verbatim() {
    const CONFIG: &str = ".lgtm/config.json";
    const POLICY: &str = ".lgtm/execpolicy.json";
    let legacy = |seconds: &str| {
        format!(
            r#"{{"version":"1","profile":"default","required_commands":{{}},"command_timeout_seconds":{seconds}}}"#
        )
    };
    for seconds in ["1", "3600"] {
        let project = Project::new();
        project.repo.write(CONFIG, &legacy(seconds));
        project.succeed(DEFAULT);
        assert_eq!(project.repo.read_json(CONFIG)["version"], "2", "{seconds}");
    }
    for seconds in ["0", "3601", "1.5", "18446744073709551617"] {
        let project = Project::new();
        project.repo.write(CONFIG, &legacy(seconds));
        project.assert_refused(DEFAULT, CONFIG, "command_timeout_seconds");
    }

    let project = Project::new();
    let policy = format!(r#"{{ "prohibited_commands": [],   {TOKENS} }}"#);
    project.repo.write(POLICY, &policy);
    let config = r#"{ "version":"2",  "profile":"default", "workspaces":[], "disabled_rules":[], "severity_overrides":{} }"#;
    project.repo.write(CONFIG, config);
    project.succeed(DEFAULT);
    assert_eq!(project.repo.read(POLICY), policy);
    assert_eq!(project.repo.read(CONFIG), config);

    let obsolete = config.replacen('{', r#"{"languages":["rust"],"#, 1);
    project.repo.write(CONFIG, &obsolete);
    project.succeed(DEFAULT);
    let repaired = project.repo.read_json(CONFIG);
    let expected: Value = serde_json::from_str(config).expect("config JSON");
    assert_eq!(repaired, expected);

    let unknown = config.replacen('{', r#"{"unknown":1,"#, 1);
    project.repo.write(CONFIG, &unknown);
    project.assert_refused(DEFAULT, CONFIG, "unknown");
}

#[test]
fn a_repeated_settings_key_is_refused_even_when_nothing_else_would_change() {
    let project = Project::new();
    project.succeed(DEFAULT);
    let route = r#"{"servers":{"mine":{"command":["mine"],"extensions":[]}},"timeout":1}"#;
    project.repo.write(PI_LSP, route);
    for file in [CLAUDE_SETTINGS, PI_SETTINGS, PI_LSP, ".lgtm/config.json"] {
        let settled = project.repo.read(file);
        let open = settled.trim_end().strip_suffix('}').expect("JSON object");
        for repeated in [
            r#""custom":{"flag":true,"\u0066lag":false}"#,
            r#""custom":[[{"flag":1},{"flag":1,"flag":1}]]"#,
        ] {
            project.repo.write(file, &format!("{open},{repeated}}}"));
            project.assert_refused(DEFAULT, file, "duplicate key `flag`");
        }
        project.repo.write(file, &settled);
    }
    project.succeed(DEFAULT);
}

#[test]
fn a_long_settings_number_counts_in_full_towards_the_size_cap() {
    let template = Project::new();
    template.succeed(CLAUDE);
    let shipped = template.repo.read_json(CLAUDE_SETTINGS).to_string();
    // The compact form with one more member, and a final line break.
    let largest = READ_CAP - shipped.len() - r#""long":,"#.len() - 1;
    let owner = |digits: usize| format!(r#"{{"long":{}}}"#, "7".repeat(digits));
    let project = Project::new();

    project.repo.write(CLAUDE_SETTINGS, &owner(largest + 1));
    project.assert_refused(CLAUDE, CLAUDE_SETTINGS, "file exceeds maximum size");

    project.repo.write(CLAUDE_SETTINGS, &owner(largest));
    project.succeed(CLAUDE);
    let written = project.repo.read(CLAUDE_SETTINGS);
    assert_eq!(written.len(), READ_CAP);
    let number = format!(r#""long":{},"#, "7".repeat(largest));
    assert!(written.contains(&number), "the number changed");
    project.succeed(CLAUDE);
    assert!(project.repo.read(CLAUDE_SETTINGS) == written, "second init");
}

#[test]
fn a_foreign_pi_extension_does_not_loosen_the_check_of_its_settings() {
    for selection in [DEFAULT, PI] {
        let project = Project::new();
        project.repo.write(PROJECT_EXTENSION, "export {};\n");
        for (file, contents, key) in [
            (
                PI_SETTINGS,
                r#"{"packages": {}, "\u0070ackages": []}"#,
                "packages",
            ),
            (PI_LSP, r#"{"servers": [], "\u0073ervers": {}}"#, "servers"),
        ] {
            project.repo.write(file, contents);
            project.assert_refused(selection, file, &format!("duplicate key `{key}`"));
            fs::remove_file(project.repo.path().join(file)).expect("remove");
        }
        for timeout in ["0", "1e400"] {
            let contents = format!(r#"{{"custom":7,"servers":{{}},"timeout":{timeout}}}"#);
            project.repo.write(PI_LSP, &contents);
            project.assert_refused(selection, PI_LSP, "timeout must be a positive number");
        }

        let settings = r#"{"custom": 1e400}"#;
        // The first number has index zero, which is not a valid timeout itself.
        let servers = r#"{"timeout": 1.25, "servers": {}, "custom": 1e400}"#;
        project.repo.write(PI_SETTINGS, settings);
        project.repo.write(PI_LSP, servers);
        for args in [&[selection, &["--dry-run"]].concat()[..], selection] {
            project.succeed(args);
            assert_eq!(project.repo.read(PI_SETTINGS), settings, "{args:?}");
            assert_eq!(project.repo.read(PI_LSP), servers, "{args:?}");
        }
        assert_eq!(project.repo.read(PROJECT_EXTENSION), "export {};\n");
    }
}

#[test]
fn a_policy_number_that_no_native_type_holds_is_accepted_and_kept() {
    let policy = r#"{"custom": 1e400}"#;
    for selection in [DEFAULT, ANTIGRAVITY] {
        let project = Project::new();
        project.repo.write(".lgtm/execpolicy.json", policy);
        for args in [&[selection, &["--dry-run"]].concat()[..], selection] {
            project.succeed(args);
            assert_eq!(project.repo.read(".lgtm/execpolicy.json"), policy);
        }
    }
}

#[test]
fn init_never_uses_up_its_own_filesystem_scan_budget() {
    const SCAN_LIMIT: usize = 65_536;
    let project = Project::new();
    project.repo.write(".gitignore", "*\n");
    // `.git` takes the other place.
    for index in 1..SCAN_LIMIT {
        let path = project.repo.path().join(format!("owner-{index}"));
        fs::write(path, "").expect("ignored file");
    }
    project.succeed(DEFAULT);

    let before = project.snapshots();
    let preview = project.succeed(&["init", "--dry-run"]);
    assert!(preview.contains("files: already up to date"), "{preview}");
    project.succeed(DEFAULT);
    project.assert_untouched(&before, "repeat at the limit");

    project.repo.write("owner-extra", "");
    let before = project.snapshots();
    for args in [DEFAULT, &["init", "--dry-run"]] {
        let output = project.run(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
        let reason = "discovery exceeded 65536 filesystem scan entries";
        assert!(stderr.contains(reason), "{args:?}: {stderr}");
    }
    project.assert_untouched(&before, "over the limit");
}

#[cfg(unix)]
#[test]
fn a_link_at_any_uncounted_location_is_still_refused() {
    for link in [
        ".lgtm",
        ".claude",
        ".pi",
        ".agents",
        "AGENTS.md",
        ".gitignore",
        BRIDGE,
    ] {
        let project = Project::new();
        let owner = TempRepo::new();
        owner.write("directory/rules.json", "{}");
        owner.write("file", "{}");
        let is_file = link.ends_with(".md") || link.ends_with("ignore") || link == BRIDGE;
        let target = owner
            .path()
            .join(if is_file { "file" } else { "directory" });
        let path = project.repo.path().join(link);
        fs::create_dir_all(path.parent().expect("parent")).expect("link parent");
        std::os::unix::fs::symlink(target, path).expect("link");
        let before = project.snapshots();
        let owner_before = snapshot(owner.path());
        for args in [DEFAULT, &["init", "--dry-run"]] {
            let output = project.run(args);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "{link}: {stderr}");
            assert!(stderr.contains("symlink"), "{link}: {stderr}");
            assert!(stderr.contains(link), "{link}: {stderr}");
            project.assert_untouched(&before, link);
            assert_same(&owner_before, &snapshot(owner.path()), link);
        }
    }
}

#[test]
fn a_server_file_is_wrapped_only_if_the_next_run_can_read_the_result() {
    // Two objects surround the arrays, and the wrapper adds a third. The JSON
    // reader accepts 127 containers.
    let flat = |arrays: usize| {
        let nested = format!("{}1e400{}", "[".repeat(arrays), "]".repeat(arrays));
        format!(r#"{{"mine":{{"command":["mine"],"deep":{nested},"extensions":[".mine"]}}}}"#)
    };
    let project = Project::new();
    project.repo.write(PI_LSP, &flat(125));
    project.assert_refused(DEFAULT, PI_LSP, "nests too deeply");

    project.repo.write(PI_LSP, &flat(124));
    project.succeed(DEFAULT);
    let wrapped = project.repo.read(PI_LSP);
    let expected = format!(r#"{{"servers":{},"timeout":30000}}"#, flat(124));
    assert_eq!(without_whitespace(&wrapped), expected);
    let before = project.snapshots();
    project.succeed(DEFAULT);
    project.assert_untouched(&before, "second init");
}

#[test]
fn the_installed_manifest_takes_no_place_among_the_agent_files_inspected() {
    const INSPECTED: usize = 256;
    let worker = |project: &Project| {
        project.repo.read_json(PI_SETTINGS)["subagents"]["agentOverrides"]["worker"].clone()
    };
    let fresh = Project::new();
    fresh.succeed(DEFAULT);
    let inherit = json!({"tools": "inherit"});
    assert_eq!(worker(&fresh), inherit);

    let with_owner_files = |count: usize, guided: bool| {
        let project = Project::new();
        if guided {
            project.succeed(&["init", "--rules-only"]);
            assert!(project.repo.exists(BRIDGE));
        }
        for index in 0..count {
            project
                .repo
                .write(&format!(".agents/owner-{index}.txt"), "");
        }
        project
    };
    for guided in [true, false] {
        let full = with_owner_files(INSPECTED, guided);
        full.succeed(DEFAULT);
        assert_eq!(full.repo.read(PI_SETTINGS), fresh.repo.read(PI_SETTINGS));

        let over = with_owner_files(INSPECTED + 1, guided);
        over.succeed(DEFAULT);
        assert_eq!(worker(&over), Value::Null, "guided: {guided}");

        let owned = with_owner_files(1, guided);
        owned.repo.write(".agents/worker.md", "Mine\n");
        owned.succeed(DEFAULT);
        assert_eq!(worker(&owned), Value::Null, "guided: {guided}");
    }
}

#[test]
fn personal_package_choices_hold_beside_a_number_that_no_native_type_holds() {
    const PACKAGE: &str = "npm:@the-forge-flow/pi-rules";
    const PERSONAL: &str = ".pi/agent/settings.json";
    let choices = [
        format!(r#""{PACKAGE}@0.1.0""#),
        format!(r#"{{"source":"{PACKAGE}","skills":[]}}"#),
    ];
    for choice in choices {
        for owner in [
            format!(r#"{{"custom":1e400,"packages":[{choice}]}}"#),
            // Pi keeps the last of two equal keys, so its choice still counts.
            format!(r#"{{"custom":1,"custom":2,"packages":[{choice}]}}"#),
        ] {
            let project = Project::new();
            project.home.write(PERSONAL, &owner);

            project.succeed(DEFAULT);

            let settings = project.repo.read_json(PI_SETTINGS);
            let packages = settings["packages"].as_array().expect("packages");
            assert!(!packages.contains(&json!(PACKAGE)), "{owner}");
            assert!(packages.contains(&json!("npm:pi-intercom")), "{owner}");
            assert_eq!(project.home.read(PERSONAL), owner);
        }
    }
}
