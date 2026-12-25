//! Gitleaks wrapper for scanning touched files without exposing secrets.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[path = "report.rs"]
pub(crate) mod report;
#[path = "repository.rs"]
mod repository;
#[path = "result.rs"]
mod result;
#[path = "runner.rs"]
pub(crate) mod runner;

use report::{ReportDir, ScanOutcome};
use repository::{Repository, readable_files};
use result::{failed, passed, passed_with_version, unverified};
use runner::{run_captured, run_scan_with_deadline};

const GITLEAKS_BIN: &str = "gitleaks";
const FILE_SCAN_LIMIT: Duration = Duration::from_secs(30);

/// Scan `files` using the `.gitleaks.toml` and `.gitleaksignore` of `root`.
///
/// A `root` without its own config inside a Git repository uses the files of the
/// Git root instead. Files inside that directory are matched against allowlist
/// paths and ignore entries relative to it; files outside it are scanned without
/// either. A file that cannot be scanned never hides findings in the others, and
/// makes an otherwise clean result unverified. `None` limits each file to 30
/// seconds and stops at the first that times out; `Some` bounds the whole scan.
pub fn scan_in_root(
    root: &Path,
    files: &[String],
    deadline: Option<Instant>,
) -> crate::checks::EnforcementResult {
    scan_files(GITLEAKS_BIN, root, files, deadline, FILE_SCAN_LIMIT)
}

pub fn installed_version() -> Option<String> {
    tool_version(GITLEAKS_BIN)
}

fn scan_files(
    binary: &str,
    root: &Path,
    files: &[String],
    deadline: Option<Instant>,
    file_limit: Duration,
) -> crate::checks::EnforcementResult {
    // `unscanned` keeps the first reason any existing file was not scanned.
    let (existing, mut unscanned) = readable_files(files);
    if existing.is_empty() {
        return unscanned.map_or_else(passed, |reason| unverified(reason, None));
    }
    let version = match deadline {
        Some(deadline) => tool_version_until(binary, deadline),
        None => tool_version(binary),
    };
    let repository = match Repository::resolve(root) {
        Ok(repository) => repository,
        Err(reason) => return unverified(reason, version),
    };
    let mut aggregated = Vec::new();
    for file in existing {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            unscanned
                .get_or_insert_with(|| "gitleaks scan exceeded its enclosing deadline".to_string());
            break;
        }
        let limit = deadline.unwrap_or_else(|| deadline_after(file_limit));
        match run_gitleaks(binary, &repository, file, limit) {
            ScanOutcome::Findings(findings) => aggregated.extend(findings),
            ScanOutcome::Unverified(reason) => {
                unscanned.get_or_insert(reason);
                // A run that used its whole limit would likely do so again.
                if Instant::now() >= limit {
                    break;
                }
            }
        }
    }
    if aggregated.is_empty() {
        return match unscanned {
            Some(reason) => unverified(reason, version),
            None => passed_with_version(version),
        };
    }
    let mut result = failed(&aggregated, version);
    if let Some(reason) = unscanned {
        let note = format!(" Some files were not scanned ({reason}).");
        result.message.push_str(&note);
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

fn run_gitleaks(
    binary: &str,
    repository: &Repository,
    file: &str,
    deadline: Instant,
) -> ScanOutcome {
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
mod tests {
    use super::repository::{CONFIG_FILE, IGNORE_FILE};
    use super::*;
    use crate::checks::{EnforcementResult, Status};
    use crate::test_support::run_in_isolated_process;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    // The fake binary is written and executed, so each test needs its own
    // process to avoid another thread holding the file open for writing.
    fn isolated(name: &str, body: impl FnOnce()) {
        run_in_isolated_process(&format!("checks::gitleaks::tests::{name}"), body);
    }

    #[test]
    fn no_existing_files_passes() {
        let result = scan_in_root(
            &std::env::temp_dir(),
            &["/nonexistent/lgtm/does/not/exist.py".to_string()],
            None,
        );
        assert_eq!(result.status, Status::Passed);
    }

    // Stands in for gitleaks: logs each `detect` working directory and argument
    // list, then behaves as the `--source` name asks, by default with a finding.
    const FAKE_GITLEAKS: &str = r#"#!/bin/sh
[ "$1" = version ] && { echo 0.0.0; exit 0; }
{ pwd -P; printf '%s\n' "$@"; } >> "$0.log"
while [ $# -gt 0 ]; do
  case "$1" in --report-path) report=$2 ;; --source) source=$2 ;; esac
  shift
done
case "$source" in *clean*) exit 0 ;; *broken*) exit 1 ;; *slow*) exec sleep 20 ;; esac
printf '[{"RuleID":"marker","Description":"m","File":"%s","StartLine":1}]' "$source" > "$report"
exit 2
"#;

    struct Fixture {
        base: PathBuf,
        root: PathBuf,
        binary: PathBuf,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let base =
                std::env::temp_dir().join(format!("lgtm-gitleaks-{label}-{}", std::process::id()));
            std::fs::create_dir_all(base.join("repo/sub")).expect("repository created");
            let base = base.canonicalize().expect("base resolves");
            let binary = base.join("fake-gitleaks");
            std::fs::write(&binary, FAKE_GITLEAKS).expect("fake written");
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))
                .expect("fake executable");
            let root = base.join("repo");
            Self { base, root, binary }
        }

        // The content doubles as a config that declares rules.
        fn file(&self, relative: &str) -> String {
            let path = self.base.join(relative);
            std::fs::write(&path, "[[rules]]\n").expect("file written");
            path.to_string_lossy().into_owned()
        }

        fn scan(&self, root: &Path, file: &str) -> EnforcementResult {
            let binary = self.binary.to_string_lossy();
            scan_files(&binary, root, &[file.to_string()], None, FILE_SCAN_LIMIT)
        }

        fn invocation(&self) -> Vec<String> {
            let log = self.base.join("fake-gitleaks.log");
            let lines = std::fs::read_to_string(&log).unwrap_or_default();
            std::fs::remove_file(log).ok();
            lines.lines().map(str::to_string).collect()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn value_of<'a>(invocation: &'a [String], flag: &str) -> Option<&'a str> {
        let index = invocation.iter().position(|argument| argument == flag)?;
        invocation.get(index + 1).map(String::as_str)
    }

    fn text(path: &Path) -> Option<&str> {
        path.to_str()
    }

    #[test]
    fn inside_is_relative() {
        isolated("inside_is_relative", || {
            let fixture = Fixture::new("inside");
            fixture.file("repo/sub/c.txt");
            let shared = fixture.file("shared.toml");
            symlink(shared, fixture.root.join(CONFIG_FILE)).expect("config linked");
            let link = fixture.base.join("link");
            symlink(&fixture.root, &link).expect("root linked");
            let file = link.join("sub/c.txt").to_string_lossy().into_owned();

            let result = fixture.scan(&link, &file);

            assert_eq!(result.status, Status::Failed);
            assert_eq!(result.locations[0].file, file);
            let run = fixture.invocation();
            assert_eq!(Some(run[0].as_str()), text(&fixture.root));
            assert_eq!(value_of(&run, "--source"), Some("sub/c.txt"));
            let config = fixture.root.join(CONFIG_FILE);
            assert_eq!(value_of(&run, "--config"), text(&config));
        });
    }

    #[test]
    fn outside_is_bare() {
        isolated("outside_is_bare", || {
            let fixture = Fixture::new("outside");
            fixture.file("repo/.gitleaks.toml");
            // A directory is not a usable ignore file.
            std::fs::create_dir(fixture.root.join(IGNORE_FILE)).expect("directory");
            for (name, source) in [("outside.txt", None), ("repo/sub/c.txt", Some("sub/c.txt"))] {
                let file = fixture.file(name);

                let result = fixture.scan(&fixture.root, &file);

                assert_eq!(result.locations[0].file, file);
                let run = fixture.invocation();
                assert_eq!(value_of(&run, "--source"), Some(source.unwrap_or(&file)));
                assert_eq!(value_of(&run, "--config").is_some(), source.is_some());
                let ignore = value_of(&run, "--gitleaks-ignore-path").expect("ignore path");
                assert!(!Path::new(ignore).exists() && Path::new(ignore).is_absolute());
            }
        });
    }

    #[test]
    fn unusable_is_unverified() {
        isolated("unusable_is_unverified", || {
            let fixture = Fixture::new("unusable");
            let file = fixture.file("repo/sub/c.txt");
            let config = fixture.root.join(CONFIG_FILE);
            let assert_rejected = |root: &Path, reason: &str| {
                let result = fixture.scan(root, &file);
                assert_eq!(result.status, Status::Unverified, "{reason}");
                assert!(result.message.contains(reason), "{}", result.message);
                assert!(fixture.invocation().is_empty(), "scan ran: {reason}");
            };

            symlink(fixture.base.join("missing"), &config).expect("dangling link");
            assert_rejected(&fixture.root, ".gitleaks.toml could not be resolved");
            std::fs::remove_file(&config).expect("removed");

            assert_rejected(&fixture.base.join("missing"), "repository root");
        });
    }

    #[test]
    fn unscannable_files_never_hide_findings() {
        isolated("unscannable_files_never_hide_findings", || {
            let fixture = Fixture::new("partial");
            let [found, clean, broken, locked] = ["found", "clean", "broken", "locked"]
                .map(|name| fixture.file(&format!("repo/sub/{name}.txt")));
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))
                .expect("unreadable");
            let binary = fixture.binary.to_string_lossy();
            let mut cases = vec![
                ([&broken, &found], Status::Failed, "status 1"),
                ([&broken, &clean], Status::Unverified, "status 1"),
            ];
            // A privileged user can open the file regardless of its mode.
            if std::fs::File::open(&locked).is_err() {
                let reason = "locked.txt is not readable";
                cases.push(([&locked, &found], Status::Failed, reason));
                cases.push(([&found, &locked], Status::Failed, reason));
                cases.push(([&locked, &clean], Status::Unverified, reason));
            }
            for (files, status, reason) in cases {
                let files = files.map(String::clone);

                let result = scan_files(&binary, &fixture.root, &files, None, FILE_SCAN_LIMIT);

                assert_eq!(result.status, status, "{files:?}");
                assert!(result.message.contains(reason), "{}", result.message);
            }
        });
    }

    #[test]
    fn deadlines_bound_the_scan() {
        isolated("deadlines_bound_the_scan", || {
            let fixture = Fixture::new("deadline");
            let files = ["a", "b"].map(|name| fixture.file(&format!("repo/sub/slow-{name}")));
            let binary = fixture.binary.to_string_lossy();
            let limit = Duration::from_secs(2);
            let scan = |deadline| scan_files(&binary, &fixture.root, &files, deadline, limit);

            let expired = scan(Some(Instant::now()));

            assert_eq!(expired.status, Status::Unverified);
            assert!(expired.message.contains("enclosing deadline"));
            assert!(fixture.invocation().is_empty(), "scan ran");

            // Both the per-file and the enclosing limit stop after one hang.
            for enclosing in [false, true] {
                let deadline = enclosing.then(|| deadline_after(limit));
                let started = Instant::now();

                assert_eq!(scan(deadline).status, Status::Unverified);

                assert!(started.elapsed() < limit * 3);
                let runs = fixture.invocation();
                assert_eq!(runs.iter().filter(|line| *line == "detect").count(), 1);
            }
        });
    }
}
