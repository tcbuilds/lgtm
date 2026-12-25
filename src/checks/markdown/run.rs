//! Running the CLI over bounded batches and trusting only what it reported.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use super::INSTALL;
use super::report::{Finding, Tally, add_findings};
use crate::checks::gitleaks::report::ReportDir;
use crate::checks::gitleaks::runner::{Captured, run_details_with_deadline_and_limit};

const MAX_BATCH_FILES: usize = 100;
const MAX_BATCH_PATH_BYTES: usize = 100 * 1024;
const MAX_REPORT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CAPTURE: u64 = 64 * 1024;
/// Printed by the CLI, instead of writing a report, when every input is ignored.
const ALL_IGNORED: &str = "No matching files found";

/// What the batches established between them.
#[derive(Default)]
pub(super) struct Outcome {
    pub(super) tallies: BTreeMap<String, Tally>,
    pub(super) failure: Option<String>,
    pub(super) version: Option<String>,
    /// False when the lint ignore file excluded every batch.
    pub(super) linted: bool,
}

enum BatchError {
    /// Later batches cannot succeed either.
    Stop(String),
    /// Only this batch is lost.
    Skip(String),
}

/// Lint every batch under one deadline.
pub(super) fn lint(program: &str, root: &Path, files: &[String], deadline: Instant) -> Outcome {
    let mut outcome = Outcome::default();
    if files.is_empty() {
        return outcome;
    }
    if !is_installed(program) {
        outcome.failure = Some(format!("the markdownlint command was not found. {INSTALL}"));
        return outcome;
    }
    outcome.version = version(program, deadline);
    let directory = match ReportDir::create() {
        Ok(directory) => directory,
        Err(reason) => {
            outcome.failure = Some(reason);
            return outcome;
        }
    };
    let mut failures = Vec::new();
    for (index, batch) in batches(files).into_iter().enumerate() {
        let report = directory
            .report_path()
            .with_file_name(format!("markdown-{index}.json"));
        match lint_batch(program, root, batch, &report, deadline) {
            Ok(Some(findings)) => {
                outcome.linted = true;
                add_findings(&mut outcome.tallies, findings);
            }
            Ok(None) => {}
            Err(BatchError::Skip(reason)) => failures.push(reason),
            Err(BatchError::Stop(reason)) => {
                failures.insert(0, reason);
                break;
            }
        }
    }
    outcome.failure = summarize(failures);
    outcome
}

fn summarize(failures: Vec<String>) -> Option<String> {
    let others = failures.len().saturating_sub(1);
    let first = failures.into_iter().next()?;
    Some(match others {
        0 => first,
        _ => format!("{first} (and {others} more failed batches)"),
    })
}

fn is_installed(program: &str) -> bool {
    if program.contains('/') {
        return Path::new(program).is_file();
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| directory.join(program).is_file())
    })
}

fn run(command: Command, deadline: Instant) -> Option<Captured> {
    run_details_with_deadline_and_limit(command, deadline, MAX_CAPTURE)
}

fn version(program: &str, deadline: Instant) -> Option<String> {
    let mut command = Command::new(program);
    command.arg("--version");
    let captured = run(command, deadline).filter(|captured| captured.code == Some(0))?;
    let text = String::from_utf8_lossy(&captured.stdout);
    let text = text.trim();
    let plausible = !text.is_empty()
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".+-".contains(c));
    plausible.then(|| format!("markdownlint-cli {text}"))
}

/// Split files so that no argument list exceeds the count or byte bound.
fn batches(files: &[String]) -> Vec<&[String]> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut bytes = 0;
    for (index, file) in files.iter().enumerate() {
        let full = index - start >= MAX_BATCH_FILES || bytes + file.len() > MAX_BATCH_PATH_BYTES;
        if full && index > start {
            batches.push(&files[start..index]);
            start = index;
            bytes = 0;
        }
        bytes += file.len();
    }
    if start < files.len() {
        batches.push(&files[start..]);
    }
    batches
}

/// `Ok(None)` means the lint ignore file excluded the whole batch.
fn lint_batch(
    program: &str,
    root: &Path,
    batch: &[String],
    report: &Path,
    deadline: Instant,
) -> Result<Option<Vec<Finding>>, BatchError> {
    let mut command = Command::new(program);
    command
        .args(["--json", "--output"])
        .arg(report)
        .arg("--")
        .args(batch)
        .current_dir(root);
    let captured = run(command, deadline).ok_or_else(|| {
        BatchError::Stop(if Instant::now() >= deadline {
            "markdownlint did not finish before the deadline".to_string()
        } else {
            "markdownlint could not be run to completion".to_string()
        })
    })?;
    let findings = classify(&captured, report).map_err(BatchError::Skip)?;
    let requested: HashSet<&str> = batch.iter().map(String::as_str).collect();
    let unrequested = findings
        .iter()
        .flatten()
        .any(|finding| !requested.contains(finding.file_name.as_str()));
    if unrequested {
        let reason = "markdownlint reported a file that was not requested";
        return Err(BatchError::Skip(reason.to_string()));
    }
    Ok(findings)
}

/// The CLI writes a report whenever it lints, empty when there is nothing to say.
fn classify(captured: &Captured, report: &Path) -> Result<Option<Vec<Finding>>, String> {
    match captured.code {
        // Findings whose configured severity is "warning" also exit 0.
        Some(0) => match read_report(report)? {
            Some(contents) => parse_report(&contents).map(Some),
            None if String::from_utf8_lossy(&captured.stderr).contains(ALL_IGNORED) => Ok(None),
            None => Err("markdownlint exited with status 0 without writing a report".to_string()),
        },
        Some(1) => {
            let contents = read_report(report)?.unwrap_or_default();
            let findings = parse_report(&contents)?;
            if findings.is_empty() {
                return Err(
                    "markdownlint exited with status 1 without a report of findings".to_string(),
                );
            }
            Ok(Some(findings))
        }
        Some(code) => Err(format!("markdownlint exited with status {code}")),
        None => Err("markdownlint was terminated by a signal".to_string()),
    }
}

fn read_report(path: &Path) -> Result<Option<String>, String> {
    let file = crate::fsutil::open_regular_file(path)
        .map_err(|error| format!("could not open the markdownlint report ({error})"))?;
    let Some(file) = file else {
        return Ok(None);
    };
    let mut contents = String::new();
    file.take(MAX_REPORT_BYTES + 1)
        .read_to_string(&mut contents)
        .map_err(|error| format!("could not read the markdownlint report ({error})"))?;
    if contents.len() as u64 > MAX_REPORT_BYTES {
        return Err("the markdownlint report exceeds 8 MiB".to_string());
    }
    Ok(Some(contents))
}

fn parse_report(contents: &str) -> Result<Vec<Finding>, String> {
    if contents.trim().is_empty() {
        return Ok(Vec::new());
    }
    // The parser error is dropped because it can quote document text.
    serde_json::from_str(contents).map_err(|_| "the markdownlint report is malformed".to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::test_support::run_in_isolated_process;

    #[test]
    fn batches_respect_both_bounds_and_keep_every_file() {
        let many: Vec<String> = (0..201).map(|index| format!("{index}.md")).collect();
        let sizes: Vec<_> = batches(&many).iter().map(|batch| batch.len()).collect();
        assert_eq!(sizes, [100, 100, 1]);
        let long = vec!["x".repeat(MAX_BATCH_PATH_BYTES / 2 + 1); 3];
        assert_eq!(batches(&long).len(), 3);
    }

    #[test]
    fn a_hung_tool_is_unverified_at_the_deadline() {
        run_in_isolated_process(
            "checks::markdown::run::tests::a_hung_tool_is_unverified_at_the_deadline",
            || {
                use std::os::unix::fs::PermissionsExt;
                let directory = ReportDir::create().expect("private directory");
                let tool = directory.report_path().with_file_name("markdownlint");
                std::fs::write(&tool, "#!/bin/sh\nexec /bin/sleep 120\n").expect("stand-in");
                std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700))
                    .expect("stand-in executable");
                let root = tool.parent().expect("stand-in directory");
                let started = Instant::now();
                let outcome = lint(
                    tool.to_str().expect("UTF-8 path"),
                    root,
                    &["a.md".to_string()],
                    started + Duration::from_millis(200),
                );
                assert!(outcome.tallies.is_empty() && !outcome.linted);
                assert_eq!(
                    outcome.failure.as_deref(),
                    Some("markdownlint did not finish before the deadline")
                );
                assert!(started.elapsed() < Duration::from_secs(5));
            },
        );
    }
}
