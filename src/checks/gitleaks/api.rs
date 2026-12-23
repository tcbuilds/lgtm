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
    let mut aggregated = Vec::new();
    for file in existing {
        match run_gitleaks(binary, file, deadline_after(Duration::from_secs(30))) {
            ScanOutcome::Unverified(reason) => return unverified(reason, version),
            ScanOutcome::NoRules => return no_rules(version),
            ScanOutcome::Findings(findings) => aggregated.extend(findings),
        }
    }
    if aggregated.is_empty() {
        passed_with_version(version)
    } else {
        failed(&aggregated, version)
    }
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
    let mut aggregated = Vec::new();
    for file in existing {
        if Instant::now() >= deadline {
            return unverified(
                "gitleaks scan exceeded its enclosing deadline".to_string(),
                version,
            );
        }
        match run_gitleaks(binary, file, deadline) {
            ScanOutcome::Unverified(reason) => return unverified(reason, version),
            ScanOutcome::NoRules => return no_rules(version),
            ScanOutcome::Findings(findings) => aggregated.extend(findings),
        }
    }
    if aggregated.is_empty() {
        passed_with_version(version)
    } else {
        failed(&aggregated, version)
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
    let repository_file = std::env::current_dir()
        .ok()
        .is_some_and(|root| Path::new(file).starts_with(root));
    if repository_file && Path::new(".gitleaksignore").is_file() {
        command.arg("--gitleaks-ignore-path").arg(".gitleaksignore");
    }
    if repository_file && Path::new(REPOSITORY_CONFIG).is_file() {
        if repository_config_loads_no_rules(Path::new("")) {
            return refuse_rule_free_scan(binary, deadline);
        }
        command.arg("--config").arg(REPOSITORY_CONFIG);
    }
    run_scan_with_deadline(command, &report_path, deadline)
}

/// Skip a scan that could only come back clean, still reporting a missing
/// binary first because installing it is then the next step.
fn refuse_rule_free_scan(binary: &str, deadline: Instant) -> ScanOutcome {
    let mut command = Command::new(binary);
    command.arg("version").stdin(Stdio::null());
    match runner::run_details_with_deadline(command, deadline) {
        Some(_) => ScanOutcome::NoRules,
        None => ScanOutcome::Unverified("gitleaks binary not found or did not respond".to_string()),
    }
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
