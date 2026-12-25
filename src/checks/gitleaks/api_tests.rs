//! Repository resolution, the gitleaks invocation, and scan limits.

use super::repository::{CONFIG_FILE, IGNORE_FILE};
use super::*;
use crate::checks::{EnforcementResult, Status};
use crate::test_executable::write_executable;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

fn outcomes(rule_free_first: bool) -> Vec<ScanOutcome> {
    let finding =
        serde_json::from_str(r#"[{"RuleID":"r","Description":"d","File":"/a.py","StartLine":1}]"#)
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

#[test]
fn real_gitleaks_scans_only_outside_a_rule_free_repository() {
    if installed_version().is_none() {
        eprintln!("skipping: gitleaks not installed");
        return;
    }
    let root = std::env::temp_dir().join(format!("lgtm-rule-free-{}", std::process::id()));
    std::fs::create_dir_all(root.join("repo")).expect("fixture directory");
    let root = std::fs::canonicalize(root).expect("canonical fixture directory");
    let aws_key = format!("{}{}", "AKIA", "Z3ROBME2X7HGKLMN");
    let outside = root.join("leak.py");
    std::fs::write(&outside, format!("aws_access_key = \"{aws_key}\"\n"))
        .expect("fixture writable");
    let repository = root.join("repo");
    std::fs::write(repository.join(CONFIG_FILE), "[allowlist]\n").expect("fixture writable");
    std::fs::write(repository.join("clean.py"), "value = 1\n").expect("fixture writable");
    let inside = repository.join("clean.py").to_string_lossy().into_owned();
    let outside = outside.to_string_lossy().into_owned();
    for (files, expected) in [
        (vec![inside.clone()], Status::Unverified),
        (vec![inside.clone(), outside.clone()], Status::Failed),
        (vec![outside, inside], Status::Failed),
    ] {
        for deadline in [None, Some(deadline_after(Duration::from_secs(30)))] {
            let result = scan_in_root(&repository, &files, deadline);
            assert_eq!(result.status, expected, "{files:?}: {}", result.message);
        }
    }
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn unknown_configs_are_not_reported_as_rule_free() {
    let directory = std::env::temp_dir().join(format!("lgtm-config-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("fixture directory");
    let directory = directory
        .canonicalize()
        .expect("canonical fixture directory");
    let config = directory.join(CONFIG_FILE);
    let target = directory.join("empty.toml");
    std::fs::write(&target, "").expect("fixture writable");
    assert!(!repository_config_loads_no_rules(&directory), "absent");

    std::fs::create_dir(&config).expect("directory");
    assert!(!repository_config_loads_no_rules(&directory), "directory");
    std::fs::remove_dir(&config).expect("removed");

    symlink(&target, &config).expect("link");
    assert!(repository_config_loads_no_rules(&directory), "empty target");
    std::fs::remove_file(&config).expect("removed");

    symlink(directory.join("gone.toml"), &config).expect("dangling link");
    assert!(!repository_config_loads_no_rules(&directory), "dangling");
    std::fs::remove_file(&config).expect("removed");

    std::fs::write(&config, "#".repeat(1024 * 1024 + 1)).expect("fixture writable");
    assert!(!repository_config_loads_no_rules(&directory), "oversized");
    std::fs::remove_dir_all(directory).ok();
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

#[test]
fn absent_binary_reports_unverified_with_remediation() {
    let binary = format!("/lgtm-missing-gitleaks-{}", std::process::id());
    let path = std::env::temp_dir().join(format!("lgtm-gitleaks-{}.py", std::process::id()));
    std::fs::write(&path, "api_key = 'x'\n").expect("fixture writable");
    let files = [path.to_string_lossy().into_owned()];
    let budget = ScanBudget::new(None);
    let result = scan_files(&binary, &std::env::temp_dir(), &files, budget);
    std::fs::remove_file(path).ok();
    assert_eq!(result.status, Status::Unverified);
    assert!(
        result
            .remediation
            .is_some_and(|text| text.contains("gitleaks"))
    );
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
        write_executable(&binary, FAKE_GITLEAKS);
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
        let budget = ScanBudget::new(None);
        scan_files(&binary, root, &[file.to_string()], budget)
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
}

#[test]
fn outside_is_bare() {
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
}

#[test]
fn unusable_is_unverified() {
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
}

#[test]
fn unscannable_files_never_hide_findings() {
    let fixture = Fixture::new("partial");
    let [found, clean, broken, locked] = ["found", "clean", "broken", "locked"]
        .map(|name| fixture.file(&format!("repo/sub/{name}.txt")));
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("unreadable");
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
        let budget = ScanBudget::new(None);

        let result = scan_files(&binary, &fixture.root, &files, budget);

        assert_eq!(result.status, status, "{files:?}");
        assert!(result.message.contains(reason), "{}", result.message);
    }
}

#[test]
fn rule_free_config_scans_only_outside_files() {
    let fixture = Fixture::new("rule-free");
    let inside = fixture.file("repo/sub/c.txt");
    let outside = fixture.file("outside.txt");
    std::fs::write(fixture.root.join(CONFIG_FILE), "[allowlist]\n").expect("config written");

    let unscanned = fixture.scan(&fixture.root, &inside);

    assert_eq!(unscanned.status, Status::Unverified);
    assert!(unscanned.message.contains("loads no detection rules"));
    assert!(fixture.invocation().is_empty(), "scan ran");

    let result = fixture.scan(&fixture.root, &outside);

    assert_eq!(result.status, Status::Failed);
    assert_eq!(result.locations[0].file, outside);
}

#[test]
fn deadlines_bound_the_scan() {
    let fixture = Fixture::new("deadline");
    let files = ["a", "b"].map(|name| fixture.file(&format!("repo/sub/slow-{name}")));
    let binary = fixture.binary.to_string_lossy();
    let limit = Duration::from_secs(2);
    let scan = |deadline| {
        let budget = ScanBudget {
            per_file: limit,
            after_hang: limit,
            ..ScanBudget::new(deadline)
        };
        scan_files(&binary, &fixture.root, &files, budget)
    };
    let detections = || {
        let runs = fixture.invocation();
        runs.iter().filter(|line| *line == "detect").count()
    };

    let expired = scan(Some(Instant::now()));

    assert_eq!(expired.status, Status::Unverified);
    assert!(expired.message.contains("enclosing deadline"));
    assert_eq!(detections(), 0, "scan ran");

    // A later file is still attempted after a hang, and the scan stays bounded
    // with or without an enclosing deadline.
    for enclosing in [None, Some(limit * 3)] {
        let deadline = enclosing.map(deadline_after);
        let started = Instant::now();

        assert_eq!(scan(deadline).status, Status::Unverified);

        assert!(started.elapsed() < limit * 4);
        assert_eq!(detections(), 2);
    }
}
