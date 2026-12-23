use std::process::Command;

mod common;
use common::TempRepo;

/// Run the compiled `lgtm` binary with the given arguments and return its
/// exit code and captured stderr.
fn run(args: &[&str]) -> (i32, String) {
    let (code, _stdout, stderr) = run_full(args);
    (code, stderr)
}

/// Run the binary and return its exit code, stdout, and stderr.
fn run_full(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(args)
        .output()
        .expect("lgtm binary should execute");
    let code = output
        .status
        .code()
        .expect("process should exit with a code, not a signal");
    let stdout = String::from_utf8(output.stdout).expect("stdout should be valid UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("stderr should be valid UTF-8");
    (code, stdout, stderr)
}

/// Every stub must fail safe: exit 0 so a stub never blocks an agent session,
/// and announce itself on stderr so the missing implementation is visible.
#[test]
fn stubs_exit_zero_and_report_on_stderr() {
    let cases = [(vec!["compile"], "not yet implemented: compile\n")];
    for (args, expected_stderr) in cases {
        let (code, stderr) = run(&args);
        assert_eq!(code, 0, "stub {args:?} must exit 0 to fail safe");
        assert_eq!(
            stderr, expected_stderr,
            "stub {args:?} must report the exact unimplemented line"
        );
    }
}

#[cfg(unix)]
#[test]
fn doctor_reports_rustup_proxy_as_unverified() {
    use std::os::unix::fs::symlink;

    let repo = TempRepo::new();
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"proxy-check\"\nversion = \"0.1.0\"\n",
    );
    let bin = std::env::temp_dir().join(format!("lgtm-doctor-proxy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir(&bin).expect("bin directory");
    std::fs::write(bin.join("rustup"), "rustup").expect("rustup fixture");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("rustup"), std::fs::Permissions::from_mode(0o755))
            .expect("rustup permissions");
    }
    symlink("rustup", bin.join("rust-analyzer")).expect("rustup proxy");
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .current_dir(repo.path())
        .env("PATH", &bin)
        .output()
        .expect("doctor executes");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    assert!(
        stdout.contains(
            "rust-analyzer: UNVERIFIED (rustup proxy; component availability not proven)"
        ),
        "stdout: {stdout}"
    );
    assert!(!stdout.contains("rust-analyzer: ready"));
    let _ = std::fs::remove_dir_all(bin);
}

#[test]
fn doctor_reports_gitleaks_state_and_guidance() {
    let home = TempRepo::new();
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .current_dir(home.path())
        .env("HOME", home.path())
        .output()
        .expect("doctor executes");
    let code = output.status.code().expect("doctor exit code");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 stderr");
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert!(stdout.contains("pi: not-installed scope=none"));
    assert!(stdout.contains("gitleaks:"));
    if stdout.contains("MISSING") {
        assert!(stdout.contains("Install:"));
    }
}

#[test]
fn doctor_reports_repository_relevant_language_servers_only() {
    let repo = TempRepo::new();
    repo.write(
        "backend/Cargo.toml",
        "[package]\nname = \"backend\"\nversion = \"0.1.0\"\n",
    );
    repo.write(
        "frontend/package.json",
        "{\"scripts\": {\"test\": \"true\"}}\n",
    );
    repo.write("service/pom.xml", "<project/>\n");
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .current_dir(repo.path())
        .env("PATH", "/lgtm-test-no-tools")
        .output()
        .expect("doctor executes");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    assert!(stdout.contains("language servers (advisory; repository-derived):"));
    assert!(stdout.contains("rust-analyzer: MISSING"));
    assert!(stdout.contains("typescript-language-server: MISSING"));
    assert!(stdout.contains("jdtls: MISSING"));
    assert!(
        stdout.contains("Install: https://github.com/eclipse-jdtls/eclipse.jdt.ls#installation")
    );
    assert!(stdout.contains("JVM recommendation is coarse;"));
    assert!(!stdout.contains("gopls: MISSING"));
    assert!(!stdout.contains("pyright: MISSING"));
}

#[cfg(unix)]
#[test]
fn doctor_handles_discovery_failure_without_guessing_servers() {
    use std::os::unix::fs::symlink;
    let repo = TempRepo::new();
    symlink(repo.path(), repo.path().join("nested-link")).expect("symlink fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .current_dir(repo.path())
        .env("PATH", "/lgtm-test-no-tools")
        .output()
        .expect("doctor executes");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    assert!(stdout.contains("language servers: unavailable"));
    assert!(!stdout.contains("rust-analyzer:"));
    assert!(!stdout.contains("gopls:"));
}

#[test]
fn doctor_reports_missing_gitleaks_with_install_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("doctor")
        .env("PATH", "/lgtm-test-no-tools")
        .output()
        .expect("doctor executes");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    assert!(stdout.contains("gitleaks: MISSING"));
    assert!(stdout.contains("go install github.com/zricethezav/gitleaks/v8@latest"));
}

/// `compile --validate` is no longer a stub: it validates the embedded
/// registry, prints a summary table on stdout, and exits 0.
#[test]
fn compile_validate_prints_summary_and_exits_zero() {
    let (code, stdout, _stderr) = run_full(&["compile", "--validate"]);
    assert_eq!(code, 0, "valid registry must exit 0");
    assert!(
        stdout.contains("ENFORCEMENT"),
        "summary table header must appear on stdout"
    );
    assert!(
        stdout.contains("no-committed-secrets"),
        "summary must list seed rule ids"
    );
    let embedded = lgtm::policy::load_embedded_registry().expect("embedded registry");
    assert!(
        stdout.contains(&format!("{} rules validated.", embedded.len())),
        "summary must report the validated rule count"
    );
}

#[test]
fn doctor_warns_when_gitleaks_config_loads_no_rules() {
    let repo = TempRepo::new();
    let doctor = || {
        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .arg("doctor")
            .current_dir(repo.path())
            .output()
            .expect("doctor executes");
        assert!(output.status.success());
        String::from_utf8(output.stdout).expect("UTF-8 stdout")
    };

    repo.write(".gitleaks.toml", "[allowlist]\n");
    let warned = doctor();
    assert!(
        warned.contains("WARNING: .gitleaks.toml loads no detection rules"),
        "stdout: {warned}"
    );
    assert!(warned.contains("useDefault = true"), "stdout: {warned}");

    repo.write(".gitleaks.toml", "[extend]\nuseDefault = true\n");
    let clean = doctor();
    assert!(
        !clean.contains("loads no detection rules"),
        "stdout: {clean}"
    );
}

/// Crashes on the first file and reports a finding in the second.
#[cfg(unix)]
const PARTLY_BROKEN_GITLEAKS: &str = r#"#!/bin/sh
[ "$1" = version ] && { echo 8.0.0; exit 0; }
while [ $# -gt 0 ]; do
  case "$1" in
    --report-path) report=$2; shift ;;
    --source) source=$2; shift ;;
  esac
  shift
done
case "$source" in
  */a_first.py) exit 1 ;;
  */b_second.py)
    printf '[{"RuleID":"fixture-rule","Description":"d","File":"%s","StartLine":1}]' "$source" > "$report"
    exit 2 ;;
esac
"#;

#[cfg(unix)]
#[test]
fn check_reports_a_finding_beside_a_file_gitleaks_cannot_scan() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    repo.write("a_first.py", "value = 1\n");
    repo.write("b_second.py", "value = 2\n");
    repo.write("bin/gitleaks.source", PARTLY_BROKEN_GITLEAKS);
    let binary = repo.path().join("bin/gitleaks");
    // A `cp` child writes the executable: a write descriptor held here would be
    // inherited by concurrent forks and make the exec fail as "Text file busy".
    let copy = Command::new("cp")
        .arg(repo.path().join("bin/gitleaks.source"))
        .arg(&binary)
        .status()
        .expect("cp runs");
    assert!(copy.success());
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))
        .expect("fake gitleaks executable");
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(repo.path().join("bin")).chain(std::env::split_paths(&inherited)),
    )
    .expect("PATH joins");

    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .arg("check")
        .current_dir(repo.path())
        .env("PATH", path)
        .output()
        .expect("check runs");

    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(2), "{text}");
    assert!(text.contains("fixture-rule"), "{text}");
    assert!(text.contains("could not be scanned"), "{text}");
}
