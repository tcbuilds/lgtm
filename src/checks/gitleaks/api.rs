//! Gitleaks wrapper for scanning touched files without exposing secrets.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "config.rs"]
mod config;
#[path = "report.rs"]
pub(crate) mod report;
#[path = "result.rs"]
mod result;
#[path = "runner.rs"]
pub(crate) mod runner;

use report::{ReportDir, ScanOutcome};
use result::{failed, no_rules, passed, passed_with_version, unverified};
use runner::{run_captured, run_scan_with_deadline};

const GITLEAKS_BIN: &str = "gitleaks";
const REPOSITORY_CONFIG: &str = ".gitleaks.toml";
pub const NO_RULES_REMEDIATION: &str = "add `[extend]` with `useDefault = true` to .gitleaks.toml";

/// True when the repository config under `root` would leave gitleaks no rules.
pub fn repository_config_loads_no_rules(root: &Path) -> bool {
    config::file_loads_no_rules(&root.join(REPOSITORY_CONFIG))
}

pub fn scan(files: &[String]) -> crate::checks::EnforcementResult {
    scan_with_binary(GITLEAKS_BIN, files)
}

pub fn installed_version() -> Option<String> {
    tool_version(GITLEAKS_BIN)
}

fn scan_with_binary(binary: &str, files: &[String]) -> crate::checks::EnforcementResult {
    let existing: Vec<_> = files
        .iter()
        .filter(|file| Path::new(file).exists())
        .collect();
    if existing.is_empty() {
        return passed();
    }
    let version = tool_version(binary);
    let outcomes = existing
        .into_iter()
        .map(|file| run_gitleaks(binary, file, deadline_after(Duration::from_secs(30))));
    conclude(outcomes, version)
}

pub fn scan_with_deadline(files: &[String], deadline: Instant) -> crate::checks::EnforcementResult {
    scan_with_binary_until(GITLEAKS_BIN, files, deadline)
}

fn scan_with_binary_until(
    binary: &str,
    files: &[String],
    deadline: Instant,
) -> crate::checks::EnforcementResult {
    let existing: Vec<_> = files
        .iter()
        .filter(|file| Path::new(file).exists())
        .collect();
    if existing.is_empty() {
        return passed();
    }
    let version = tool_version_until(binary, deadline);
    let outcomes = existing.into_iter().map(|file| {
        if Instant::now() >= deadline {
            let reason = "gitleaks scan exceeded its enclosing deadline";
            return ScanOutcome::Unverified(reason.to_string());
        }
        run_gitleaks(binary, file, deadline)
    });
    conclude(outcomes, version)
}

/// Combine lazily scanned files. Findings outrank a file skipped for a rule-free
/// config, whatever order the two were scanned in.
fn conclude(
    outcomes: impl Iterator<Item = ScanOutcome>,
    version: Option<String>,
) -> crate::checks::EnforcementResult {
    let mut aggregated = Vec::new();
    let mut rule_free = false;
    for outcome in outcomes {
        match outcome {
            ScanOutcome::Unverified(reason) => return unverified(reason, version),
            ScanOutcome::NoRules => rule_free = true,
            ScanOutcome::Findings(findings) => aggregated.extend(findings),
        }
    }
    if !aggregated.is_empty() {
        failed(&aggregated, version)
    } else if !rule_free {
        passed_with_version(version)
    } else if version.is_none() {
        unverified("gitleaks binary not found".to_string(), version)
    } else {
        no_rules(version)
    }
}

fn tool_version(binary: &str) -> Option<String> {
    let mut command = Command::new(binary);
    command.arg("version").stdin(Stdio::null());
    let (code, stdout) = run_captured(command)?;
    if code != Some(0) {
        return None;
    }
    let raw = String::from_utf8_lossy(&stdout);
    let version = raw.trim();
    (!version.is_empty()).then(|| format!("gitleaks {version}"))
}

fn run_gitleaks(binary: &str, file: &str, deadline: Instant) -> ScanOutcome {
    let repository_file = std::env::current_dir()
        .ok()
        .is_some_and(|root| Path::new(file).starts_with(root));
    let repository_config = repository_file && Path::new(REPOSITORY_CONFIG).is_file();
    if repository_config && repository_config_loads_no_rules(Path::new("")) {
        return ScanOutcome::NoRules;
    }
    let report_dir = match ReportDir::create() {
        Ok(directory) => directory,
        Err(reason) => return ScanOutcome::Unverified(reason),
    };
    let report_path = report_dir.report_path();
    let mut command = Command::new(binary);
    command
        .arg("detect")
        .arg("--no-git")
        .arg("--report-format")
        .arg("json")
        .arg("--report-path")
        .arg(&report_path)
        .arg("--exit-code")
        .arg("2")
        .arg("--redact")
        .arg("--no-banner")
        .arg("--source")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if repository_file && Path::new(".gitleaksignore").is_file() {
        command.arg("--gitleaks-ignore-path").arg(".gitleaksignore");
    }
    if repository_config {
        command.arg("--config").arg(REPOSITORY_CONFIG);
    }
    run_scan_with_deadline(command, &report_path, deadline)
}

fn tool_version_until(binary: &str, deadline: Instant) -> Option<String> {
    let mut command = Command::new(binary);
    command.arg("version").stdin(Stdio::null());
    let captured = runner::run_details_with_deadline(command, deadline)?;
    if captured.process_group_survived || captured.code != Some(0) {
        return None;
    }
    let raw = String::from_utf8_lossy(&captured.stdout);
    let version = raw.trim();
    (!version.is_empty()).then(|| format!("gitleaks {version}"))
}

fn deadline_after(duration: Duration) -> Instant {
    Instant::now()
        .checked_add(duration)
        .unwrap_or_else(Instant::now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::Status;

    fn outcomes(rule_free_first: bool) -> Vec<ScanOutcome> {
        let finding = serde_json::from_str(
            r#"[{"RuleID":"r","Description":"d","File":"/a.py","StartLine":1}]"#,
        )
        .expect("representative report parses");
        let mut outcomes = vec![ScanOutcome::Findings(finding), ScanOutcome::NoRules];
        if rule_free_first {
            outcomes.reverse();
        }
        outcomes
    }

    #[test]
    fn findings_outrank_a_rule_free_config_in_either_order() {
        for rule_free_first in [false, true] {
            let version = Some("gitleaks test".to_string());
            let result = conclude(outcomes(rule_free_first).into_iter(), version);
            assert_eq!(result.status, Status::Failed, "{rule_free_first}");
        }
    }

    /// Runs in a child test process whose working directory holds a rule-free
    /// config, because the scan resolves repository config from there.
    fn assert_both_loops(outside: &str) {
        let inside = std::env::current_dir().expect("cwd").join("clean.py");
        let inside = inside.to_string_lossy().into_owned();
        let outside = outside.to_string();
        for (files, expected) in [
            (vec![inside.clone()], Status::Unverified),
            (vec![inside.clone(), outside.clone()], Status::Failed),
            (vec![outside, inside], Status::Failed),
        ] {
            let deadline = deadline_after(Duration::from_secs(30));
            assert_eq!(scan(&files).status, expected, "{files:?}");
            let bounded = scan_with_deadline(&files, deadline);
            assert_eq!(bounded.status, expected, "{files:?}");
        }
    }

    #[test]
    fn both_scan_loops_handle_a_rule_free_config() {
        const OUTSIDE: &str = "LGTM_TEST_OUTSIDE_FILE";
        if let Ok(outside) = std::env::var(OUTSIDE) {
            return assert_both_loops(&outside);
        }
        if installed_version().is_none() {
            eprintln!("skipping: gitleaks not installed");
            return;
        }
        let root = std::env::temp_dir().join(format!("lgtm-loops-{}", std::process::id()));
        std::fs::create_dir_all(root.join("repo")).expect("fixture directory");
        let root = std::fs::canonicalize(root).expect("canonical fixture directory");
        let aws_key = format!("{}{}", "AKIA", "Z3ROBME2X7HGKLMN");
        let outside = root.join("leak.py");
        std::fs::write(&outside, format!("aws_access_key = \"{aws_key}\"\n"))
            .expect("fixture writable");
        std::fs::write(root.join("repo/.gitleaks.toml"), "[allowlist]\n")
            .expect("fixture writable");
        std::fs::write(root.join("repo/clean.py"), "value = 1\n").expect("fixture writable");
        let output = Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", "--nocapture"])
            .arg("checks::gitleaks::tests::both_scan_loops_handle_a_rule_free_config")
            .env(OUTSIDE, &outside)
            .current_dir(root.join("repo"))
            .output()
            .expect("child test runs");
        std::fs::remove_dir_all(root).ok();
        assert!(output.status.success(), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    #[test]
    fn no_existing_files_passes() {
        let result = scan(&["/nonexistent/lgtm/does/not/exist.py".to_string()]);
        assert_eq!(result.status, Status::Passed);
    }

    #[test]
    fn absent_binary_reports_unverified_with_remediation() {
        let binary = format!("/lgtm-missing-gitleaks-{}", std::process::id());
        let path = std::env::temp_dir().join(format!("lgtm-gitleaks-{}.py", std::process::id()));
        std::fs::write(&path, "api_key = 'x'\n").expect("fixture writable");
        let result = scan_with_binary(&binary, &[path.to_string_lossy().to_string()]);
        std::fs::remove_file(path).ok();
        assert_eq!(result.status, Status::Unverified);
        assert!(
            result
                .remediation
                .is_some_and(|text| text.contains("gitleaks"))
        );
    }
}
