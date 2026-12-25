//! Gitleaks wrapper for scanning touched files without exposing secrets.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "config.rs"]
mod config;
#[path = "report.rs"]
pub(crate) mod report;
#[path = "repository.rs"]
mod repository;
#[path = "result.rs"]
mod result;
#[path = "runner.rs"]
pub(crate) mod runner;

use report::{MISSING_BINARY_REASON, ReportDir, ScanOutcome};
use repository::{Repository, readable_files};
use result::{
    NO_RULES_REASON, SPENT_REASON, failed, mark_incomplete, mark_skipped, no_rules, passed,
    passed_with_version, unverified,
};
use runner::run_scan_with_deadline;

const GITLEAKS_BIN: &str = "gitleaks";
const FILE_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT_AFTER_A_HANG: Duration = Duration::from_secs(5);
/// Time that failed attempts, the version probe included, may use in total. Kept
/// short because a hook host that kills lgtm loses the findings; the limit that
/// Claude Code applies to these hooks has not been verified.
const FAILED_SCAN_ALLOWANCE: Duration = Duration::from_secs(45);
pub const NO_RULES_REMEDIATION: &str = "add `[extend]` with `useDefault = true` to .gitleaks.toml";

/// True when the config that scans started in `directory` use would leave
/// gitleaks no rules. A root or config that cannot be resolved returns `false`.
pub fn repository_config_loads_no_rules(directory: &Path) -> bool {
    directory
        .to_str()
        .and_then(|cwd| crate::hooks::root::resolve(Some(cwd)).ok())
        .and_then(|root| Repository::resolve(&root).ok())
        .is_some_and(|repository| repository.is_rule_free())
}

/// Scan `files` using the `.gitleaks.toml` and `.gitleaksignore` of `root`.
///
/// A `root` without its own config inside a Git repository uses the files of the
/// Git root instead. Files inside that directory are matched against allowlist
/// paths and ignore entries relative to it; files outside it are scanned without
/// either. A config that loads no rules leaves the files inside unscanned. An
/// unusable root or config makes the whole result unverified. The
/// `GITLEAKS_CONFIG` and `GITLEAKS_CONFIG_TOML` variables are ignored.
///
/// A file that cannot be scanned never hides findings in the others, and makes
/// an otherwise clean result unverified. Each file is limited to 30 seconds, or
/// 5 after one has timed out, and failed attempts share 45 seconds, after which
/// the remaining files are skipped. `deadline` also bounds the whole scan.
pub fn scan_in_root(
    root: &Path,
    files: &[String],
    deadline: Option<Instant>,
) -> crate::checks::EnforcementResult {
    scan_files(GITLEAKS_BIN, root, files, ScanBudget::new(deadline))
}

pub fn installed_version() -> Option<String> {
    tool_version_until(GITLEAKS_BIN, deadline_after(VERSION_TIMEOUT))
}

fn scan_files(
    binary: &str,
    root: &Path,
    files: &[String],
    mut budget: ScanBudget,
) -> crate::checks::EnforcementResult {
    let (existing, refusal) = readable_files(files);
    if existing.is_empty() {
        return refusal.map_or_else(passed, |reason| unverified(reason, None));
    }
    let version = budget.probe_version(binary);
    let repository = match Repository::resolve(root) {
        Ok(repository) => repository,
        Err(reason) => return unverified(reason, version),
    };
    let scans = existing
        .into_iter()
        .map(|file| budget.run(|deadline| run_gitleaks(binary, &repository, file, deadline)));
    // A refused file leads, so that it is reported like any other unscanned one.
    let refused = refusal.map(ScanOutcome::Unverified);
    conclude(refused.into_iter().chain(scans), version)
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

fn run_gitleaks(
    binary: &str,
    repository: &Repository,
    file: &str,
    deadline: Instant,
) -> ScanOutcome {
    if repository.leaves_without_rules(file) {
        return ScanOutcome::NoRules;
    }
    let report_dir = match ReportDir::create() {
        Ok(directory) => directory,
        Err(reason) => return ScanOutcome::Unverified(reason),
    };
    // Absolute because the child may run in a different directory.
    let report_path = match std::path::absolute(report_dir.report_path()) {
        Ok(path) => path,
        Err(error) => {
            return ScanOutcome::Unverified(format!("could not resolve the report path ({error})"));
        }
    };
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
        // Without `--config`, gitleaks prefers these to its default rules, so
        // an inherited rule-free config would pass a file that holds secrets.
        .env_remove("GITLEAKS_CONFIG")
        .env_remove("GITLEAKS_CONFIG_TOML")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let no_ignore_file = report_path.with_file_name("no-gitleaksignore");
    repository.target(&mut command, file, &no_ignore_file);
    let mut outcome = run_scan_with_deadline(command, &report_path, deadline);
    if let ScanOutcome::Findings(findings) = &mut outcome {
        // Callers know the file by the path they passed, not the relative source.
        for finding in findings {
            finding.file = file.to_string();
        }
    }
    outcome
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

#[cfg(all(test, unix))]
#[path = "api_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "scan_tests.rs"]
mod scan_tests;
