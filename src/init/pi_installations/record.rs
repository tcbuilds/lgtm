//! Installation records: their shape, validation, reading and persisting. Init
//! persists one record at a time; a refresh reads the whole registry once and
//! admits every record it may write before it writes anything.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::fsutil::{StagingDirectory, write_new_file};
use crate::init::fs::{
    commit_write, create_private_dir_all, preflight_file_targets, preflight_targets,
    stage_private_write,
};
use crate::init::{InitError, check_output_size, read_if_exists};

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
    let directory = registry(home);
    let path = check_destination(home, installation)?;
    if directory.is_dir() && read_if_exists(&path)?.is_none() {
        require_registry_capacity(&directory)?;
    }
    Ok(())
}

/// Check a record and the place it would be stored, but not the room for it.
fn check_destination(home: &Path, installation: &Installation) -> Result<PathBuf, InitError> {
    if !home.is_absolute() {
        return Err(InitError::UnwritableTarget {
            path: home.to_path_buf(),
            reason: "installation HOME must be absolute".to_string(),
        });
    }
    let path = record_path(home, installation);
    validate(installation).map_err(|reason| InitError::UnwritableTarget {
        path: path.clone(),
        reason: format!("invalid Pi installation identity ({reason})"),
    })?;
    preflight_targets(home, &[&path])?;
    preflight_file_targets(&[&path])?;
    Ok(path)
}

pub(in crate::init) fn persist(home: &Path, installation: Installation) -> Result<(), InitError> {
    check_record(home, &installation)?;
    create_private_dir_all(&registry(home))?;
    let path = record_path(home, &installation);
    let bytes = serialize(&path, &installation)?;
    if read_if_exists(&path)?.as_deref().map(str::as_bytes) == Some(bytes.as_slice()) {
        return Ok(());
    }
    commit_write(stage_private_write(&path, &bytes)?)
}

fn serialize(path: &Path, installation: &Installation) -> Result<Vec<u8>, InitError> {
    serde_json::to_vec(installation).map_err(|error| InitError::UnwritableTarget {
        path: path.to_path_buf(),
        reason: format!("serialize Pi installation ({error})"),
    })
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
    read_with_fingerprint(path).map(|(installation, _)| installation)
}

fn read_with_fingerprint(path: &Path) -> Result<(Installation, Fingerprint), String> {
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
    Ok((installation, Fingerprint::of(&raw)))
}

/// Identifies the exact text of a record.
#[derive(Clone, PartialEq, Eq)]
struct Fingerprint([u8; 32]);

impl Fingerprint {
    fn of(raw: &str) -> Self {
        Self(Sha256::digest(raw.as_bytes()).into())
    }
}

/// When a refresh must stop starting work.
#[derive(Clone)]
pub(super) struct Deadline {
    directory: PathBuf,
    expires: Instant,
}

impl Deadline {
    pub(super) fn check(&self) -> Result<(), String> {
        if Instant::now() >= self.expires {
            return Err(registry_timeout_reason(&self.directory, "refresh"));
        }
        Ok(())
    }
}

/// Permission for a refresh to store one record at one path, given what the
/// registry held there when it was read.
pub(in crate::init) struct Admission {
    path: PathBuf,
    /// Absent when the record will be new.
    prior: Option<Fingerprint>,
    deadline: Deadline,
}

impl Admission {
    /// Whether the refresh that this belongs to may still start work.
    pub(in crate::init) fn check_deadline(&self) -> Result<(), String> {
        self.deadline.check()
    }

    /// Store the record, unless its place changed after it was admitted. This
    /// reads that one file, never the registry.
    pub(in crate::init) fn persist(
        &self,
        home: &Path,
        installation: &Installation,
    ) -> Result<(), InitError> {
        let refuse = |reason: String| InitError::UnwritableTarget {
            path: self.path.clone(),
            reason,
        };
        let changed = || refuse("the registration changed during the refresh; retry".to_string());
        if check_destination(home, installation)? != self.path {
            return Err(refuse("the refresh did not admit this record".to_string()));
        }
        let bytes = serialize(&self.path, installation)?;
        check_output_size(&self.path, &bytes)?;
        let current = read_if_exists(&self.path)?;
        if current.as_deref().map(Fingerprint::of) != self.prior {
            return Err(changed());
        }
        if current.is_some_and(|current| current.as_bytes() == bytes) {
            return Ok(());
        }
        self.check_deadline().map_err(refuse)?;
        if self.prior.is_some() {
            return commit_write(stage_private_write(&self.path, &bytes)?);
        }
        create_private_dir_all(&registry(home))?;
        publish_new(&self.path, &bytes).map_err(|source| match source.kind() {
            std::io::ErrorKind::AlreadyExists => changed(),
            _ => InitError::Write {
                path: self.path.clone(),
                source,
            },
        })
    }
}

/// Create a private file. A hard link, unlike a rename, refuses an existing name.
fn publish_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let staging = StagingDirectory::create_beside(path)?;
    let staged = staging.path().join("staged");
    write_new_file(&staged, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::hard_link(&staged, path)
}

/// One record as a refresh found it.
pub(super) struct Record {
    path: PathBuf,
    pub(super) installation: Installation,
    fingerprint: Fingerprint,
    /// Whether it belongs to this executable, so that a refresh may use it.
    pub(super) is_eligible: bool,
}

/// The registry as it was before a refresh changed anything. A record's name and
/// the key of its contents can differ, so each has its own index.
pub(super) struct RegistrySnapshot {
    home: PathBuf,
    /// In the order to refresh them.
    pub(super) records: Vec<Record>,
    /// Whether some record, whatever its executable, is the global extension's.
    pub(super) global_registered: bool,
    pub(super) deadline: Deadline,
    /// Every directory entry, whether or not it is a record.
    entry_count: usize,
    /// The record stored at each path.
    occupants: BTreeMap<PathBuf, usize>,
    /// The eligible record to use for each key: the one stored there, or an alias.
    sources: BTreeMap<PathBuf, usize>,
    /// The keys that this refresh will add.
    reserved: BTreeSet<PathBuf>,
}

impl RegistrySnapshot {
    /// Read and check every record, so that an invalid registry stops a refresh
    /// before it changes any project.
    pub(super) fn read(home: &Path, binary: &Path, global_target: &Path) -> Result<Self, String> {
        let directory = registry(home);
        let mut snapshot = Self {
            home: home.to_path_buf(),
            records: Vec::new(),
            global_registered: false,
            deadline: Deadline {
                directory: directory.clone(),
                expires: Instant::now() + REFRESH_BUDGET,
            },
            entry_count: 0,
            occupants: BTreeMap::new(),
            sources: BTreeMap::new(),
            reserved: BTreeSet::new(),
        };
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("read Pi installation registry ({error})")),
        };
        for entry in entries.into_iter().flatten() {
            if snapshot.entry_count >= MAX_INSTALLATIONS {
                return Err(registry_full_reason(&directory));
            }
            snapshot.entry_count += 1;
            snapshot.deadline.check()?;
            let path = entry
                .map_err(|error| format!("read Pi installation entry ({error})"))?
                .path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let record =
                    read_record(&path, binary).map_err(|error| name_record(&path, error))?;
                snapshot.global_registered |= record.installation.target == global_target;
                snapshot.records.push(record);
            }
        }
        // An Antigravity record only reads the entry block in AGENTS.md, which
        // another record of the same project may restore, so it comes after that.
        snapshot.records.sort_by(|left, right| {
            (is_explicit_antigravity(&left.installation), &left.path)
                .cmp(&(is_explicit_antigravity(&right.installation), &right.path))
        });
        snapshot.index()?;
        snapshot.deadline.check()?;
        Ok(snapshot)
    }

    fn index(&mut self) -> Result<(), String> {
        let mut aliases = Vec::new();
        for (index, record) in self.records.iter().enumerate() {
            self.deadline.check()?;
            self.occupants.insert(record.path.clone(), index);
            if !record.is_eligible {
                continue;
            }
            let key = record_path(&self.home, &record.installation);
            if record.path == key {
                self.sources.insert(key, index);
            } else if has_key_name(&record.path) {
                return Err(conflict(&record.path));
            } else {
                aliases.push((key, index));
            }
        }
        // A record stored under its own key is newer than any alias. Without one,
        // the aliases must agree, or their names would decide what is enrolled.
        for (key, index) in aliases {
            self.deadline.check()?;
            let Some(&source) = self.sources.get(&key) else {
                self.sources.insert(key, index);
                continue;
            };
            let (source, alias) = (&self.records[source], &self.records[index]);
            if source.path != key && !has_same_scope(&source.installation, &alias.installation) {
                return Err(conflict(&alias.path));
            }
        }
        Ok(())
    }

    /// Whether the record at `index` is the one to use for its installation.
    pub(super) fn is_source(&self, index: usize) -> bool {
        let key = record_path(&self.home, &self.records[index].installation);
        self.sources.get(&key) == Some(&index)
    }

    /// What this executable's records say about the scope of an installation.
    pub(super) fn recorded_scope(
        &self,
        installation: &Installation,
    ) -> Option<&ManagedInstallation> {
        let index = self.sources.get(&record_path(&self.home, installation))?;
        self.records[*index].installation.managed.as_ref()
    }

    /// Check that a refresh may store this record: nothing else is stored in its
    /// place, and there is room if it is new. Writes nothing.
    pub(super) fn admit(&mut self, installation: &Installation) -> Result<Admission, String> {
        self.deadline.check()?;
        let path =
            check_destination(&self.home, installation).map_err(|error| error.to_string())?;
        let prior = match self.occupants.get(&path) {
            Some(&occupant) => {
                let occupant = &self.records[occupant];
                if !occupant.is_eligible
                    || !super::is_same_installation(&occupant.installation, installation)
                {
                    return Err(conflict(&path));
                }
                Some(occupant.fingerprint.clone())
            }
            None => {
                self.reserve(&path)?;
                None
            }
        };
        Ok(Admission {
            path,
            prior,
            deadline: self.deadline.clone(),
        })
    }

    fn reserve(&mut self, path: &Path) -> Result<(), String> {
        // A file system that ignores case, or another writer, can put a file here
        // that the listing did not name.
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(name_record(path, error.to_string())),
            Ok(_) => return Err(conflict(path)),
        }
        self.reserved.insert(path.to_path_buf());
        if self.entry_count + self.reserved.len() > MAX_INSTALLATIONS {
            return Err(registry_full_reason(&registry(&self.home)));
        }
        Ok(())
    }
}

/// Read a record and, if it belongs to this executable, check that its adapter,
/// root, and target agree. Any other record is preserved, so its adapter need not
/// be known here.
fn read_record(path: &Path, binary: &Path) -> Result<Record, String> {
    let (installation, fingerprint) = read_with_fingerprint(path)?;
    let is_eligible = super::uses_binary(&installation, binary);
    if is_eligible {
        match &installation.managed {
            Some(managed) => super::recorded_selection(&installation, managed).map(|_| ())?,
            None => super::extension_root(&installation).map(|_| ())?,
        }
    }
    Ok(Record {
        path: path.to_path_buf(),
        installation,
        fingerprint,
        is_eligible,
    })
}

/// Name the record in an error that does not do so yet.
fn name_record(path: &Path, error: String) -> String {
    let record = path.display().to_string();
    if error.contains(&record) {
        return error;
    }
    format!("invalid Pi installation {record} ({error})")
}

fn conflict(path: &Path) -> String {
    format!(
        "invalid Pi installation {} (the registration describes a different installation or executable; move it aside, then retry)",
        path.display()
    )
}

/// Whether a file is named as [`record_path`] names one. Any other name is an
/// alias, which an owner or an earlier release may have chosen.
fn has_key_name(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| {
            stem.len() == 64
                && stem
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Whether two records of one installation maintain the same files.
fn has_same_scope(left: &Installation, right: &Installation) -> bool {
    let scope = |installation: &Installation| {
        installation.managed.as_ref().map(|managed| {
            (
                managed.rules_only,
                managed.guidance.iter().cloned().collect::<BTreeSet<_>>(),
                managed.codex_digest.clone(),
            )
        })
    };
    super::is_same_installation(left, right) && scope(left) == scope(right)
}

fn is_explicit_antigravity(installation: &Installation) -> bool {
    installation
        .managed
        .as_ref()
        .is_some_and(|managed| managed.agent == "antigravity")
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
