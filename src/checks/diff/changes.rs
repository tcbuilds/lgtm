use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use crate::checks::gitleaks::runner::run_captured;

/// The unified patch of the worktree against `HEAD`, or against the empty tree
/// while `HEAD` is unborn. Every other git failure is an error.
pub(super) fn head_patch(root: &Path) -> Result<Vec<u8>, String> {
    let (mut code, mut patch) = patch_against(root, "HEAD")?;
    if code != Some(0)
        && let Some(tree) = unborn_empty_tree(root)
    {
        (code, patch) = patch_against(root, &tree)?;
    }
    if code != Some(0) {
        return Err("git patch failed or repository is unavailable".to_string());
    }
    Ok(patch)
}

fn patch_against(root: &Path, base: &str) -> Result<(Option<i32>, Vec<u8>), String> {
    git(root, &["diff", "--no-ext-diff", "--unified=0", base])
        .ok_or_else(|| "git patch unavailable or timed out".to_string())
}

/// The empty tree id in the repository's object format, only when `HEAD` names
/// a branch that does not exist yet.
fn unborn_empty_tree(root: &Path) -> Option<String> {
    let (Some(0), reference) = git(root, &["symbolic-ref", "--quiet", "HEAD"])? else {
        return None;
    };
    let reference = String::from_utf8(reference).ok()?;
    let (Some(1), _) = git(root, &["show-ref", "--verify", "--quiet", reference.trim()])? else {
        return None;
    };
    // The runner gives the child empty input.
    let (Some(0), tree) = git(root, &["hash-object", "-t", "tree", "--stdin"])? else {
        return None;
    };
    Some(String::from_utf8(tree).ok()?.trim().to_string())
}

fn git(root: &Path, args: &[&str]) -> Option<(Option<i32>, Vec<u8>)> {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(args);
    run_captured(command)
}

pub(super) fn parse_paths(
    bytes: &[u8],
    files: &mut BTreeSet<String>,
    test_evidence_excluded: &mut BTreeSet<String>,
) -> Result<(), String> {
    for field in bytes
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
    {
        let path = std::str::from_utf8(field).map_err(|_| "git path was not UTF-8")?;
        validate_path(path)?;
        files.insert(path.to_string());
        test_evidence_excluded.remove(path);
    }
    Ok(())
}

pub(super) fn parse_name_status(
    bytes: &[u8],
    files: &mut BTreeSet<String>,
    test_evidence_excluded: &mut BTreeSet<String>,
) -> Result<(), String> {
    let fields: Vec<_> = bytes
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect();
    let mut index = 0;
    while index < fields.len() {
        let status = std::str::from_utf8(fields[index]).map_err(|_| "git status was not UTF-8")?;
        index += 1;
        let paths = usize::from(status.starts_with('R') || status.starts_with('C')) + 1;
        if index + paths > fields.len() {
            return Err("malformed git name-status output".to_string());
        }
        let is_deleted = status.starts_with('D');
        let is_rename_or_copy = status.starts_with('R') || status.starts_with('C');
        for (path_index, field) in fields[index..index + paths].iter().enumerate() {
            let path = std::str::from_utf8(field).map_err(|_| "git path was not UTF-8")?;
            validate_path(path)?;
            files.insert(path.to_string());
            if is_deleted && path_index == 0 {
                test_evidence_excluded.insert(path.to_string());
            } else if !is_rename_or_copy || path_index > 0 {
                test_evidence_excluded.remove(path);
            }
        }
        index += paths;
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<(), String> {
    if path.starts_with('/') || path.split('/').any(|part| part == "..") {
        Err("unsafe git path".to_string())
    } else {
        Ok(())
    }
}
