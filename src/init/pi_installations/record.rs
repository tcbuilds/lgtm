//! Installation records: their shape, validation, reading and persisting.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::init::fs::{
    commit_write, create_private_dir_all, preflight_file_targets, preflight_targets,
    stage_private_write,
};
use crate::init::{InitError, read_if_exists};

pub(super) const MAX_INSTALLATIONS: usize = 4096;
pub(super) const REFRESH_BUDGET: Duration = Duration::from_secs(30);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::init) struct Installation {
    pub(in crate::init) version: u8,
    pub(in crate::init) target: PathBuf,
    pub(in crate::init) binary: PathBuf,
    pub(in crate::init) global: bool,
    #[serde(default)]
    pub(in crate::init) managed: Option<ManagedInstallation>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::init) struct ManagedInstallation {
    pub(in crate::init) root: PathBuf,
    pub(in crate::init) agent: String,
    pub(in crate::init) rules_only: bool,
    pub(in crate::init) guidance: Vec<PathBuf>,
    #[serde(default)]
    pub(in crate::init) codex_digest: Option<String>,
}

pub(super) fn registry(home: &Path) -> PathBuf {
    home.join(".local/state/lgtm/pi-installations")
}

/// What both the writer and the reader require of a record.
fn validate(installation: &Installation) -> Result<(), &'static str> {
    if installation.version != 1 {
        return Err("unsupported version");
    }
    if !installation.target.is_absolute() || !installation.binary.is_absolute() {
        return Err("target and executable must be absolute paths");
    }
    Ok(())
}

/// Every check `persist` makes, without writing.
pub(in crate::init) fn check_record(
    home: &Path,
    installation: &Installation,
) -> Result<(), InitError> {
    if !home.is_absolute() {
        return Err(InitError::UnwritableTarget {
            path: home.to_path_buf(),
            reason: "installation HOME must be absolute".to_string(),
        });
    }
    let directory = registry(home);
    let path = record_path(home, installation);
    validate(installation).map_err(|reason| InitError::UnwritableTarget {
        path: path.clone(),
        reason: format!("invalid Pi installation identity ({reason})"),
    })?;
    preflight_targets(home, &[&path])?;
    preflight_file_targets(&[&path])?;
    if directory.is_dir() && read_if_exists(&path)?.is_none() {
        require_registry_capacity(&directory)?;
    }
    Ok(())
}

pub(in crate::init) fn persist(home: &Path, installation: Installation) -> Result<(), InitError> {
    check_record(home, &installation)?;
    create_private_dir_all(&registry(home))?;
    let path = record_path(home, &installation);
    let bytes = serde_json::to_vec(&installation).map_err(|error| InitError::UnwritableTarget {
        path: path.clone(),
        reason: format!("serialize Pi installation ({error})"),
    })?;
    if read_if_exists(&path)?.as_deref().map(str::as_bytes) == Some(bytes.as_slice()) {
        return Ok(());
    }
    commit_write(stage_private_write(&path, &bytes)?)
}

/// The record's file, keyed by its target and adapter.
pub(in crate::init) fn record_path(home: &Path, installation: &Installation) -> PathBuf {
    let mut key = Sha256::new();
    key.update(installation.target.as_os_str().as_encoded_bytes());
    if let Some(managed) = &installation.managed {
        key.update(b"\0");
        key.update(managed.agent.as_bytes());
    }
    registry(home).join(format!("{:x}.json", key.finalize()))
}

/// A full registry needs stale-record cleanup; a stalled scan needs a retry.
pub(super) fn registry_full_reason(directory: &Path) -> String {
    format!(
        "installation registry limit reached ({MAX_INSTALLATIONS}); move confirmed stale registration files from {} to a backup directory, then retry",
        directory.display()
    )
}

pub(super) fn registry_timeout_reason(directory: &Path, stage: &str) -> String {
    format!(
        "installation registry {stage} timed out ({}s); retry, then inspect {} for stale registrations if it stays slow",
        REFRESH_BUDGET.as_secs(),
        directory.display()
    )
}

fn require_registry_capacity(directory: &Path) -> Result<(), InitError> {
    let entries = std::fs::read_dir(directory).map_err(|source| InitError::Read {
        path: directory.to_path_buf(),
        source,
    })?;
    let deadline = Instant::now() + REFRESH_BUDGET;
    for (index, entry) in entries.enumerate() {
        entry.map_err(|source| InitError::Read {
            path: directory.to_path_buf(),
            source,
        })?;
        if index >= MAX_INSTALLATIONS - 1 {
            return Err(InitError::UnwritableTarget {
                path: directory.to_path_buf(),
                reason: registry_full_reason(directory),
            });
        }
        if Instant::now() >= deadline {
            return Err(InitError::UnwritableTarget {
                path: directory.to_path_buf(),
                reason: registry_timeout_reason(directory, "traversal"),
            });
        }
    }
    Ok(())
}

pub(in crate::init) fn read_installation(path: &Path) -> Result<Installation, String> {
    let raw = read_if_exists(path)
        .map_err(|error| error.to_string())?
        .ok_or("Pi installation disappeared during refresh")?;
    let installation: Installation = serde_json::from_str(&raw)
        .map_err(|error| format!("invalid Pi installation {} ({error})", path.display()))?;
    validate(&installation).map_err(|reason| {
        format!(
            "invalid Pi installation identity: {} ({reason})",
            path.display()
        )
    })?;
    Ok(installation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persist_refuses_what_the_reader_would_reject() {
        let home = std::env::temp_dir().join(format!("lgtm-record-{}", std::process::id()));
        let installation = Installation {
            version: 1,
            target: home.join(".pi/extensions/lgtm.ts"),
            binary: PathBuf::from("../bin/lgtm"),
            global: false,
            managed: None,
        };
        let error = persist(&home, installation).expect_err("relative executable");
        assert!(error.to_string().contains("absolute"), "{error}");
        assert!(!home.exists());
    }
}
