//! Locate the repository files a gitleaks scan must honor.

use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) const CONFIG_FILE: &str = ".gitleaks.toml";
pub(super) const IGNORE_FILE: &str = ".gitleaksignore";
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

pub(super) struct Repository {
    root: PathBuf,
    config: Option<PathBuf>,
}

impl Repository {
    pub(super) fn resolve(root: &Path) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|error| format!("could not resolve the repository root ({error})"))?;
        if !root.is_dir() {
            return Err("the repository root is not a directory".to_string());
        }
        let root = config_base(&root)?;
        let config = usable_config(&root)?;
        Ok(Self { root, config })
    }

    // Only the parent is resolved, so a linked file is still handed to gitleaks
    // as a link rather than silently replaced by its target.
    fn relative_path(&self, file: &str) -> Option<PathBuf> {
        let path = Path::new(file);
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let resolved = parent.canonicalize().ok()?.join(path.file_name()?);
        resolved
            .strip_prefix(&self.root)
            .ok()
            .map(Path::to_path_buf)
    }

    // gitleaks reads `./.gitleaksignore` unless told otherwise, so a path that
    // does not exist is passed whenever no repository ignore file applies.
    pub(super) fn target(&self, command: &mut Command, file: &str, no_ignore_file: &Path) {
        let Some(relative) = self.relative_path(file) else {
            command
                .arg("--source")
                .arg(file)
                .arg("--gitleaks-ignore-path")
                .arg(no_ignore_file);
            return;
        };
        command
            .current_dir(&self.root)
            .arg("--source")
            .arg(relative);
        if let Some(config) = &self.config {
            command.arg("--config").arg(config);
        }
        let ignore = self.root.join(IGNORE_FILE);
        command.arg("--gitleaks-ignore-path");
        if ignore.is_file() {
            command.arg(ignore);
        } else {
            command.arg(no_ignore_file);
        }
    }
}

// gitleaks skips what it cannot open and still reports success, so each file is
// proved readable first. The type is checked before opening: a FIFO would block.
// Returns the readable files and why the first existing one was refused.
pub(super) fn readable_files(files: &[String]) -> (Vec<&String>, Option<String>) {
    let mut readable = Vec::new();
    let mut refusal = None;
    for file in files {
        let problem = match std::fs::symlink_metadata(file) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => format!("could not be inspected: {error}"),
            Ok(metadata) if !metadata.is_file() => "is not a regular file".to_string(),
            Ok(_) => match File::open(file) {
                Ok(_) => {
                    readable.push(file);
                    continue;
                }
                Err(error) => format!("is not readable: {error}"),
            },
        };
        let name: String = file.chars().filter(|c| !c.is_control()).collect();
        refusal.get_or_insert_with(|| format!("requested file {name} {problem}"));
    }
    (readable, refusal)
}

// The file type is checked before opening so that a FIFO cannot block the scan.
fn usable_config(root: &Path) -> Result<Option<PathBuf>, String> {
    let path = root.join(CONFIG_FILE);
    let unusable = |problem: String| format!("repository {CONFIG_FILE} {problem}");
    match std::fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unusable(format!("could not be inspected: {error}"))),
    }
    let metadata = std::fs::metadata(&path)
        .map_err(|error| unusable(format!("could not be resolved: {error}")))?;
    if !metadata.is_file() {
        return Err(unusable("is not a regular file".to_string()));
    }
    let mut contents = Vec::new();
    File::open(&path)
        .and_then(|file| file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut contents))
        .map_err(|error| unusable(format!("is not readable: {error}")))?;
    if contents.len() as u64 > MAX_CONFIG_BYTES {
        return Err(unusable("is larger than 1 MiB".to_string()));
    }
    let text =
        String::from_utf8(contents).map_err(|_| unusable("is not valid UTF-8".to_string()))?;
    if !declares_rules(&text) {
        return Err(unusable(
            "defines no rules and extends no configuration".to_string(),
        ));
    }
    Ok(Some(path))
}

// A hook's root may be a workspace inside a Git repository. Its own config wins;
// otherwise the config of the enclosing Git root applies. The climb never passes
// that Git root, and directories in between are not consulted.
fn config_base(root: &Path) -> Result<PathBuf, String> {
    if has_config(root)? || is_git_root(root)? {
        return Ok(root.to_path_buf());
    }
    for directory in root.ancestors().skip(1) {
        if is_git_root(directory)? {
            let base = if has_config(directory)? {
                directory
            } else {
                root
            };
            return Ok(base.to_path_buf());
        }
    }
    Ok(root.to_path_buf())
}

// Any entry counts, so that an unusable config is reported rather than skipped.
fn has_config(directory: &Path) -> Result<bool, String> {
    let entry = std::fs::symlink_metadata(directory.join(CONFIG_FILE));
    present(entry)
        .map(|metadata| metadata.is_some())
        .map_err(|error| format!("repository {CONFIG_FILE} could not be inspected: {error}"))
}

fn is_git_root(directory: &Path) -> Result<bool, String> {
    let inspect = |path: PathBuf| {
        present(std::fs::metadata(path))
            .map_err(|error| format!("could not inspect for a Git root ({error})"))
    };
    let Some(marker) = inspect(directory.join(".git"))? else {
        return Ok(false);
    };
    if marker.is_file() {
        return Ok(true);
    }
    if !marker.is_dir() {
        return Ok(false);
    }
    Ok(inspect(directory.join(".git/HEAD"))?.is_some_and(|head| head.is_file()))
}

fn present(entry: std::io::Result<Metadata>) -> std::io::Result<Option<Metadata>> {
    match entry {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

// Deliberately a heuristic rather than a TOML parser: it only catches configs
// that would make gitleaks scan with no rules and report every file clean.
// gitleaks itself validates everything else.
fn declares_rules(config: &str) -> bool {
    config
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim_start)
        .filter(|line| !line.starts_with('#'))
        .any(|line| {
            let compact: String = line
                .chars()
                .filter(|character| !character.is_whitespace() && !matches!(character, '"' | '\''))
                .map(|character| character.to_ascii_lowercase())
                .collect();
            ["[[rules", "rules=", "[extend", "extend.", "extend="]
                .iter()
                .any(|declaration| compact.starts_with(declaration))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rule_or_extend_declarations_count() {
        for accepted in [
            "[[rules]]",
            "\u{feff}[extend]\nuseDefault = true",
            "  [[ \"Rules\" ]]",
            "rules = [{ id = 'a' }]",
            "extend.useDefault = true",
            "extend = { useDefault = true }",
        ] {
            assert!(declares_rules(accepted), "{accepted}");
        }
        for rejected in [
            "",
            "title = 'rules'",
            "[[rule]]\nid = 'a'",
            "# [[rules]]\n  # [extend]",
            "[allowlist]\npaths = []",
        ] {
            assert!(!declares_rules(rejected), "{rejected}");
        }
    }
}
