//! `lgtm doctor` separates what a project configures from what can run.

#![cfg(unix)]

use std::os::unix::fs::symlink;
use std::process::Command;

use serde_json::json;

mod common;
use common::TempRepo;

fn install(directory: &TempRepo, name: &str) {
    directory.write_executable(name, "#!/bin/sh\n");
}

fn doctor(repo: &TempRepo, bin: &TempRepo) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .current_dir(repo.path())
        .env_clear()
        .env("HOME", repo.path())
        .env("PATH", bin.path())
        .output()
        .expect("doctor runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    String::from_utf8(output.stdout).expect("UTF-8 output")
}

#[track_caller]
fn assert_lines(output: &str, expected: &[&str]) {
    for line in expected {
        assert!(
            output.lines().any(|found| found.starts_with(line)),
            "missing `{line}` in:\n{output}"
        );
    }
}

#[test]
fn an_empty_path_names_every_missing_command_and_its_install_action() {
    let output = doctor(&TempRepo::new(), &TempRepo::new());
    assert_lines(
        &output,
        &[
            "pi: not-installed",
            "gitleaks: MISSING",
            "  rg: MISSING",
            "  fd: MISSING",
            "  codegraph: MISSING",
            "  marksman: MISSING",
            "  markdownlint: MISSING",
            "    Install: npm install -g markdownlint-cli",
            "configured language servers (.pi/pi-lsp.json): no project file;",
            "runtime tool access: UNVERIFIED for parent and child",
        ],
    );
    assert!(!output.contains("pwsh"), "{output}");
}

#[test]
fn installed_commands_are_ready_including_debian_fd_and_pi_downloads() {
    let (repo, bin) = (TempRepo::new(), TempRepo::new());
    for name in ["fdfind", "codegraph", "marksman", "markdownlint", "pwsh"] {
        install(&bin, name);
    }
    repo.write_executable(".pi/agent/bin/rg", "#!/bin/sh\n");
    repo.write(".pi/settings.json", r#"{"defaultTools":["+powershell"]}"#);
    let output = doctor(&repo, &bin);
    assert_lines(
        &output,
        &[
            "  rg: ready",
            "  fd: ready as fdfind",
            "  codegraph: ready",
            "  marksman: ready",
            "  markdownlint: ready",
            "  pwsh: ready",
        ],
    );

    repo.write(
        ".pi/settings.json",
        r#"{"defaultTools":["powershell","-powershell"]}"#,
    );
    assert!(!doctor(&repo, &bin).contains("pwsh"));
}

#[test]
fn configured_servers_report_readiness_with_both_repairs() {
    let (repo, bin, own) = (TempRepo::new(), TempRepo::new(), TempRepo::new());
    install(&bin, "bash-language-server");
    install(&own, "private-lsp");
    install(&repo, "tools/local-lsp");
    bin.write("yaml-language-server", "not executable");
    let server = |command: &str| json!({"command": [command], "extensions": [".x"]});
    let mut with_env = server("private-lsp");
    with_env["env"] = json!({"PATH": own.path()});
    let config = json!({"servers": {
        "bash": server("bash-language-server"),
        "local": server("./tools/local-lsp"),
        "private": with_env,
        "yaml": server("yaml-language-server"),
    }});
    repo.write(".pi/pi-lsp.json", &config.to_string());
    let output = doctor(&repo, &bin);
    assert_lines(
        &output,
        &[
            "  \"bash\": ready (command \"bash-language-server\")",
            "  \"local\": ready (command \"local-lsp\")",
            "  \"private\": ready (command \"private-lsp\")",
            "  \"yaml\": MISSING (command \"yaml-language-server\")",
            "    Repair: install \"yaml-language-server\", or remove the \"yaml\" route",
            "  An lsp_diagnostics call fails when it covers files matching a missing server.",
        ],
    );
}

#[test]
fn hostile_names_are_bounded_visible_text_and_secrets_stay_unprinted() {
    let (repo, bin) = (TempRepo::new(), TempRepo::new());
    let name = format!("evil\u{1b}[2J\n\u{202e}\u{200b}\"{}", "a".repeat(200));
    let config = json!({"servers": {name: {
        "command": ["/private/place/srv\u{7}\u{2066}", "--token=argument-value"],
        "extensions": [".x"],
        "env": {"KEY": "environment-value"},
        "initialization": {"option": "initialization-value"},
    }}});
    repo.write(".pi/pi-lsp.json", &config.to_string());
    let output = doctor(&repo, &bin);
    assert!(
        output
            .chars()
            .all(|character| character == '\n' || (' '..='~').contains(&character)),
        "{output:?}"
    );
    for hidden in [
        "argument-value",
        "environment-value",
        "initialization-value",
        "/private/place",
    ] {
        assert!(!output.contains(hidden), "{hidden}: {output}");
    }
    let shown = format!(
        "  \"evil[2J{}...\": MISSING (command \"srv\")",
        "a".repeat(57)
    );
    assert_lines(&output, &[&shown]);
}

#[test]
fn malformed_or_linked_server_files_are_one_line() {
    const UNREADABLE: &str = "configured language servers (.pi/pi-lsp.json): unreadable";
    let bin = TempRepo::new();
    let malformed = TempRepo::new();
    malformed.write(".pi/pi-lsp.json", "{not json");
    assert_lines(&doctor(&malformed, &bin), &[UNREADABLE]);

    let linked = TempRepo::new();
    linked.write("elsewhere.json", r#"{"servers":{}}"#);
    linked.write(".pi/settings.json", "[]");
    symlink("../elsewhere.json", linked.path().join(".pi/pi-lsp.json")).expect("link");
    assert_lines(&doctor(&linked, &bin), &[UNREADABLE, "  pwsh: UNVERIFIED"]);
}

#[test]
fn a_disabled_route_and_a_rustup_proxy_get_their_own_answers() {
    let (repo, bin) = (TempRepo::new(), TempRepo::new());
    install(&bin, "rustup");
    symlink("rustup", bin.path().join("rust-analyzer")).expect("proxy");
    let config = json!({"servers": {
        "off": {"command": ["absent-lsp"], "extensions": []},
        "rust": {"command": ["rust-analyzer"], "extensions": [".rs"]},
    }});
    repo.write(".pi/pi-lsp.json", &config.to_string());
    let output = doctor(&repo, &bin);
    assert_lines(
        &output,
        &[
            "  \"off\": disabled (no extensions)",
            "  \"rust\": UNVERIFIED (command \"rust-analyzer\" is a rustup proxy)",
            "    Repair: rustup component add rust-analyzer",
        ],
    );
    assert!(!output.contains("absent-lsp"), "{output}");
    assert!(!output.contains("missing server"), "{output}");
}

#[test]
fn a_subdirectory_gives_the_same_answer_as_the_project_root() {
    let (repo, bin) = (TempRepo::new(), TempRepo::new());
    repo.write(".lgtm/config.json", "{}");
    repo.write(
        ".pi/pi-lsp.json",
        r#"{"servers":{"own":{"command":["own-lsp"],"extensions":[".x"]}}}"#,
    );
    repo.write(".pi/settings.json", r#"{"defaultTools":["+powershell"]}"#);
    repo.write("src/deep/file", "");
    let nested = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .current_dir(repo.path().join("src/deep"))
        .env_clear()
        .env("HOME", repo.path())
        .env("PATH", bin.path())
        .output()
        .expect("doctor runs");
    let nested = String::from_utf8(nested.stdout).expect("UTF-8 output");
    assert_lines(
        &nested,
        &[
            "  pwsh: MISSING",
            "  \"own\": MISSING (command \"own-lsp\")",
        ],
    );
}

#[test]
fn an_absent_server_file_names_what_pi_lsp_uses_instead() {
    let output = doctor(&TempRepo::new(), &TempRepo::new());
    assert_lines(
        &output,
        &[
            "configured language servers (.pi/pi-lsp.json): no project file; pi-lsp then uses a \
           legacy .pi/lsp.json, its global file or its own defaults, which doctor does not inspect",
        ],
    );
}

#[test]
fn only_the_config_that_scans_use_is_warned_about_from_a_subdirectory() {
    const WARNING: &str = "  WARNING: .gitleaks.toml loads no detection rules";
    for (config, warned) in [(".gitleaks.toml", true), ("sub/.gitleaks.toml", false)] {
        let (repo, bin) = (TempRepo::new(), TempRepo::new());
        repo.write(".git/HEAD", "ref: refs/heads/main\n");
        repo.write("sub/keep", "");
        repo.write(config, "[allowlist]\n");
        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .arg("doctor")
            .current_dir(repo.path().join("sub"))
            .env_clear()
            .env("HOME", repo.path())
            .env("PATH", bin.path())
            .output()
            .expect("doctor runs");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
        let found = stdout.lines().any(|line| line.starts_with(WARNING));
        assert_eq!(found, warned, "{config}:\n{stdout}");
    }
}
