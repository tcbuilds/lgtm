//! Wrapper for the markdownlint CLI, run only by an explicit full-tier check.
//!
//! Findings are warnings and nothing is ever rewritten. A scan that did not
//! cover every selected file is reported as unverified, never as passed.

mod report;
mod run;

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use self::report::{finding_results, result, unverified};
use self::run::{Outcome, lint};
use super::gitleaks::runner::run_details_with_deadline_and_limit;
use super::tiers::{self, Check, Tier};
use super::{EnforcementResult, Status};
use crate::policy::overrides::OverrideRecord;

/// Has no registry rule; `disabled_rules` accepts it as an advisory check id.
pub(crate) const RULE_ID: &str = "markdown-lint";
const BINARY: &str = "markdownlint";
const INSTALL: &str = "Install it with `npm install -g markdownlint-cli`.";
const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_GIT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CONFIG_BYTES: u64 = 256 * 1024;

/// What one explicit check asks markdownlint to cover.
pub struct Request<'a> {
    pub root: &'a Path,
    /// Regular Markdown files found by the bounded repository walk.
    pub files: &'a [PathBuf],
    pub walk_complete: bool,
    pub workspace: Option<&'a str>,
}

struct Selection {
    files: Vec<String>,
    has_non_utf8: bool,
}

/// Only an explicit check of a tier that lists Markdown runs it, unless the
/// repository disabled it; hooks never do.
pub fn selected_by(explicit_check: bool, tier: &str, overrides: &[OverrideRecord]) -> bool {
    explicit_check
        && tier == "full"
        && tiers::checks(Tier::Full).contains(&Check::Markdown)
        && !overrides
            .iter()
            .any(|record| record.rule_id == RULE_ID && record.action == "disabled")
}

pub fn check(request: &Request<'_>, total_deadline: Option<Instant>) -> Vec<EnforcementResult> {
    let own = Instant::now() + TIMEOUT;
    let deadline = total_deadline.map_or(own, |total| total.min(own));
    check_with(BINARY, request, deadline)
}

fn check_with(program: &str, request: &Request<'_>, deadline: Instant) -> Vec<EnforcementResult> {
    if !request.walk_complete {
        return vec![unverified("the repository walk was incomplete", None)];
    }
    let selection = match select_files(request, deadline) {
        Ok(selection) => selection,
        Err(reason) => return vec![unverified(&reason, None)],
    };
    if selection.files.is_empty() && !selection.has_non_utf8 {
        let message = "No Markdown files to lint.".to_string();
        return vec![result(Status::NotApplicable, message, None)];
    }
    let outcome = lint(program, request.root, &selection.files, deadline);
    assemble(outcome, &selection)
}

/// Findings and gaps first; only a gapless run may say it found nothing.
fn assemble(outcome: Outcome, selection: &Selection) -> Vec<EnforcementResult> {
    let version = outcome.version;
    let mut results = finding_results(&outcome.tallies, version.as_deref());
    if let Some(reason) = outcome.failure {
        results.push(unverified(&reason, version.clone()));
    }
    if selection.has_non_utf8 {
        let reason = "a Markdown path is not valid UTF-8";
        results.push(unverified(reason, version.clone()));
    }
    if !results.is_empty() {
        return results;
    }
    let (status, message) = if outcome.linted {
        let count = selection.files.len();
        let message =
            format!("markdownlint found no problems in up to {count} selected Markdown file(s).");
        (Status::Passed, message)
    } else {
        let message = "The lint ignore file excluded all selected Markdown files.".to_string();
        (Status::NotApplicable, message)
    };
    vec![result(status, message, version)]
}

/// Narrow the walked files to the selected workspace and to what Git does not ignore.
fn select_files(request: &Request<'_>, deadline: Instant) -> Result<Selection, String> {
    let scope = match request.workspace {
        Some(id) => workspace_root(request.root, id)?,
        None => PathBuf::new(),
    };
    let walked: Vec<&Path> = request
        .files
        .iter()
        .filter_map(|file| file.strip_prefix(request.root).ok())
        .filter(|relative| relative.starts_with(&scope))
        .collect();
    let mut selection = Selection {
        files: Vec::new(),
        has_non_utf8: false,
    };
    if walked.is_empty() {
        return Ok(selection);
    }
    let listed = git_listed(request.root, deadline)?;
    let listed: HashSet<&[u8]> = listed.split(|byte| *byte == 0).collect();
    for relative in walked {
        if !listed.contains(relative.as_os_str().as_encoded_bytes()) {
            continue;
        }
        match relative.to_str() {
            Some(path) => selection.files.push(path.to_string()),
            None => selection.has_non_utf8 = true,
        }
    }
    selection.files.sort();
    Ok(selection)
}

/// The repository-relative root of a configured workspace, without `.` parts.
fn workspace_root(root: &Path, id: &str) -> Result<PathBuf, String> {
    let path = root.join(".lgtm/config.json");
    let raw = crate::fsutil::read_required_bounded(&path, MAX_CONFIG_BYTES)
        .ok_or("the selected workspace could not be read from .lgtm/config.json")?;
    let value = serde_json::from_str(&raw)
        .map_err(|error| format!("the workspace configuration is not JSON ({error})"))?;
    let config = crate::config_v2::parse(&value)
        .map_err(|error| format!("the workspace configuration is invalid ({error})"))?;
    let workspace = config
        .workspaces
        .iter()
        .find(|workspace| workspace.id == id)
        .ok_or("the selected workspace is not configured")?;
    Ok(workspace
        .root
        .components()
        .filter(|part| !matches!(part, Component::CurDir))
        .collect())
}

fn git_listed(root: &Path, deadline: Instant) -> Result<Vec<u8>, String> {
    let mut command = Command::new("git");
    command
        .args(["--no-pager", "-c", "core.fsmonitor=false", "ls-files", "-z"])
        .args(["--cached", "--others", "--exclude-standard"])
        .args(["--", ":(icase)*.md", ":(icase)*.markdown"])
        .current_dir(root);
    let captured = run_details_with_deadline_and_limit(command, deadline, MAX_GIT_BYTES)
        .ok_or("git ls-files could not be run or timed out")?;
    if captured.code != Some(0) {
        return Err("git ls-files failed, so ignored files are unknown".to_string());
    }
    if captured.stdout.len() as u64 >= MAX_GIT_BYTES {
        return Err("git ls-files output exceeds its limit".to_string());
    }
    Ok(captured.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_full_check_selects_markdown() {
        assert!(selected_by(true, "full", &[]));
        assert!(!selected_by(true, "fast", &[]));
        assert!(!selected_by(true, "targeted", &[]));
        assert!(!selected_by(false, "full", &[]));
        let disabled = OverrideRecord {
            rule_id: RULE_ID.to_string(),
            action: "disabled".to_string(),
            severity: None,
        };
        assert!(!selected_by(true, "full", &[disabled]));
    }
}
