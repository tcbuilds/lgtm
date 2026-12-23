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

use report::{MISSING_BINARY_REASON, ReportDir, ScanOutcome};
use result::{
    NO_RULES_REASON, SPENT_REASON, failed, mark_incomplete, mark_skipped, no_rules, passed,
    passed_with_version, unverified,
};
use runner::{run_captured, run_scan_with_deadline};

const GITLEAKS_BIN: &str = "gitleaks";
const REPOSITORY_CONFIG: &str = ".gitleaks.toml";
const FILE_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT_AFTER_A_HANG: Duration = Duration::from_secs(5);
/// Time that failed attempts, the version probe included, may use in total. Kept
/// short because a hook host that kills lgtm loses the findings; the limit that
/// Claude Code applies to these hooks has not been verified.
const FAILED_SCAN_ALLOWANCE: Duration = Duration::from_secs(45);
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
    let mut budget = ScanBudget::new(None);
    let version = budget.probe_version(binary);
    let outcomes = existing
        .into_iter()
        .map(|file| budget.run(|deadline| run_gitleaks(binary, file, deadline)));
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
    let mut budget = ScanBudget::new(Some(deadline));
    let version = budget.probe_version(binary);
    let outcomes = existing
        .into_iter()
        .map(|file| budget.run(|deadline| run_gitleaks(binary, file, deadline)));
    conclude(outcomes, version)
}

/// Time limits shared by the version probe and the files of one scan.
///
/// Attempts that fail (a crash or a hang) cost at most `failure_allowance` in
/// total, plus the time to kill and clean up each process. Once it is spent the
/// remaining files are skipped. Successful scans are not charged, but each is
/// limited to what is left. After a file scan times out, later files get at most
/// `after_hang`, so a healthy file that needs longer is reported as unscanned.
/// A slow version probe is charged but shortens no file: a loaded machine alone
/// can cause it.
struct ScanBudget {
    enclosing: Option<Instant>,
    per_file: Duration,
    after_hang: Duration,
    version_probe: Duration,
    failure_allowance: Duration,
    hung: bool,
}

impl ScanBudget {
    fn new(enclosing: Option<Instant>) -> Self {
        Self {
            enclosing,
            per_file: FILE_TIMEOUT,
            after_hang: TIMEOUT_AFTER_A_HANG,
            version_probe: VERSION_TIMEOUT,
            failure_allowance: FAILED_SCAN_ALLOWANCE,
            hung: false,
        }
    }

    fn probe_version(&mut self, binary: &str) -> Option<String> {
        let started = Instant::now();
        let deadline = self.deadline_within(self.version_probe);
        let version = tool_version_until(binary, deadline);
        if version.is_none() {
            self.charge(started);
        }
        version
    }

    /// Scan one file under its own deadline.
    fn run(&mut self, scan: impl FnOnce(Instant) -> ScanOutcome) -> ScanOutcome {
        let started = Instant::now();
        if self.enclosing.is_some_and(|deadline| started >= deadline) {
            let reason = "gitleaks scan exceeded its enclosing deadline";
            return ScanOutcome::Unverified(reason.to_string());
        }
        if self.failure_allowance.is_zero() {
            return ScanOutcome::Skipped;
        }
        let limit = if self.hung {
            self.per_file.min(self.after_hang)
        } else {
            self.per_file
        };
        let deadline = self.deadline_within(limit);
        let outcome = scan(deadline);
        if matches!(outcome, ScanOutcome::Unverified(_)) {
            // A failure that reached its deadline was a hang.
            self.hung |= Instant::now() >= deadline;
            self.charge(started);
        }
        outcome
    }

    fn deadline_within(&self, limit: Duration) -> Instant {
        let own = deadline_after(limit.min(self.failure_allowance));
        self.enclosing.map_or(own, |deadline| own.min(deadline))
    }

    fn charge(&mut self, started: Instant) {
        self.failure_allowance = self.failure_allowance.saturating_sub(started.elapsed());
    }
}

/// Combine lazily scanned files. Findings outrank a file that could not be
/// scanned, which outranks one skipped for a rule-free config, in any order.
/// A missing binary ends the scan: no later file could be scanned either.
fn conclude(
    outcomes: impl Iterator<Item = ScanOutcome>,
    version: Option<String>,
) -> crate::checks::EnforcementResult {
    let mut aggregated = Vec::new();
    let mut unscanned = None;
    let mut rule_free = false;
    let mut skipped = false;
    for outcome in outcomes {
        match outcome {
            ScanOutcome::Findings(findings) => aggregated.extend(findings),
            ScanOutcome::NoRules => rule_free = true,
            ScanOutcome::Unverified(reason) => {
                unscanned.get_or_insert(reason);
            }
            ScanOutcome::MissingBinary => {
                unscanned.get_or_insert_with(|| MISSING_BINARY_REASON.to_string());
                break;
            }
            ScanOutcome::Skipped => {
                skipped = true;
                unscanned.get_or_insert_with(|| SPENT_REASON.to_string());
            }
        }
    }
    let mut result = if !aggregated.is_empty() {
        let mut result = failed(&aggregated, version);
        if let Some(reason) = unscanned.or(rule_free.then(|| NO_RULES_REASON.to_string())) {
            mark_incomplete(&mut result, &reason);
        }
        result
    } else if let Some(reason) = unscanned {
        unverified(reason, version)
    } else if !rule_free {
        passed_with_version(version)
    } else if version.is_none() {
        unverified(MISSING_BINARY_REASON.to_string(), version)
    } else {
        no_rules(version)
    };
    if skipped {
        mark_skipped(&mut result);
    }
    result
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

#[cfg(test)]
#[path = "scan_tests.rs"]
mod scan_tests;
