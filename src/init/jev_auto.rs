//! Retirement of the automatic JEV Auto router that earlier releases installed.
//!
//! Ownership is proven only by an exact digest of the shipped bytes, never by a
//! receipt. Every file is backed up before it is removed.

use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{InitError, MAX_READ_BYTES, fs};
use crate::fsutil::{StagingDirectory, open_regular_file, write_new_file};

// Every release that shipped the router (v0.14.0 to v0.16.0) shipped these bytes.
const INDEX_SHA256: &str = "27928a28e6029dacbd15289075abd22bb5bac19a412f59f7d8875d7311d56d5e";
const GATES_SHA256: &str = "240cb2826ffbb3812884040e5422aef43f0c41df94e5308805dbb321e761a63c";

// The install receipt is never touched: v0.14 to v0.16 binaries read "receipt
// present, files absent" as a deliberate removal and do not reinstall the router.
const DIRECTORY: &str = ".pi/agent/extensions/jev-auto";
const BACKUPS: &str = ".local/state/lgtm/jev-auto/retired";
// Names the parent of the removal staging directory: outside Pi's extension
// discovery and on the same file system as the sources.
const RETIRING: &str = ".pi/agent/retiring";
// Each pair lists the entry point first so that it is also removed first.
const PAIRS: [[&str; 2]; 2] = [
    [
        ".pi/agent/extensions/jev-auto/index.ts",
        ".pi/agent/extensions/jev-auto/jev-auto-gates.ts",
    ],
    [
        ".pi/agent/extensions/jev-auto.ts",
        ".pi/agent/extensions/jev-auto-gates.ts",
    ],
];

enum Entry {
    Absent,
    File(Vec<u8>),
    Unsafe(String),
}

// A file proven to be LGTM's, with the backup name its role and content select.
struct Owned {
    path: PathBuf,
    backup: PathBuf,
    bytes: Vec<u8>,
}

impl Owned {
    fn new(home: &Path, path: PathBuf, role: &str, bytes: Vec<u8>) -> Self {
        let backup = home
            .join(BACKUPS)
            .join(format!("{role}.{}.bak", digest(&bytes)));
        Self {
            path,
            backup,
            bytes,
        }
    }
}

#[derive(Default)]
struct Plan {
    files: Vec<Owned>,
    preserved: Vec<String>,
}

// Moves a source into removal staging; tests interpose on it.
type Take<'a> = dyn FnMut(&Path, &Path) -> io::Result<()> + 'a;

/// Back up and remove the router copies that LGTM shipped.
///
/// Returns `None` when nothing was found. Files that are edited, linked or
/// otherwise unproven are preserved and described in the returned note. A dry
/// run writes nothing but reports the same errors a real run would hit first.
pub fn retire(home: &Path, dry_run: bool) -> Result<Option<String>, InitError> {
    retire_with(home, dry_run, &mut |from, to| std::fs::rename(from, to))
}

/// Append to a retirement error what it means for the router.
pub fn retirement_failure(error: &InitError) -> String {
    format!(
        "{error}; remaining JEV Auto copies may still make automatic provider requests until moved out of the extensions directory"
    )
}

fn retire_with(
    home: &Path,
    dry_run: bool,
    take: &mut Take<'_>,
) -> Result<Option<String>, InitError> {
    if !home.is_absolute() {
        return Err(refuse(home, "Jev auto HOME must be absolute"));
    }
    let plan = observe(home);
    // Every backup name is checked before the first write.
    for owned in &plan.files {
        backed_up(home, owned)?;
    }
    if !dry_run && !plan.files.is_empty() {
        for owned in &plan.files {
            back_up(home, owned)?;
        }
        sync_directory(&home.join(BACKUPS))?;
        remove_all(home, &plan.files, take)?;
    }
    Ok(finish(home, plan, dry_run))
}

// An error after the first removal also names what is already gone.
fn remove_all(home: &Path, files: &[Owned], take: &mut Take<'_>) -> Result<(), InitError> {
    for (index, owned) in files.iter().enumerate() {
        if let Err(error) = remove_owned(home, owned, take) {
            if index == 0 {
                return Err(error);
            }
            return Err(refuse(
                &owned.path,
                format!(
                    "{error}; {}",
                    describe(home, "already retired", &files[..index])
                ),
            ));
        }
    }
    Ok(())
}

fn describe(home: &Path, verb: &str, files: &[Owned]) -> String {
    let names: Vec<String> = files
        .iter()
        .map(|owned| owned.path.display().to_string())
        .collect();
    format!(
        "{verb} JEV Auto files {} with backups in {}; open Pi sessions need /reload",
        names.join(", "),
        home.join(BACKUPS).display()
    )
}

fn observe(home: &Path) -> Plan {
    let mut plan = Plan::default();
    for pair in &PAIRS {
        let mut owned = Vec::new();
        let mut foreign = Vec::new();
        let mut has_entry_point = false;
        for (file, (role, shipped)) in pair
            .iter()
            .zip([("index", INDEX_SHA256), ("gates", GATES_SHA256)])
        {
            let path = home.join(file);
            let entry = inspect(home, &path, MAX_READ_BYTES);
            has_entry_point |= role == "index" && !matches!(entry, Entry::Absent);
            let reason = match entry {
                Entry::Absent => continue,
                Entry::File(bytes) if digest(&bytes) == shipped => {
                    owned.push(Owned::new(home, path, role, bytes));
                    continue;
                }
                Entry::File(_) => "differs from the shipped file".to_string(),
                Entry::Unsafe(reason) => reason,
            };
            foreign.push(format!("{} {reason}", path.display()));
        }
        if foreign.is_empty() {
            plan.files.append(&mut owned);
            continue;
        }
        let mut note = format!(
            "preserved the JEV Auto pair because {}",
            foreign.join(" and ")
        );
        // Pi loads only the entry point, so a lone helper makes no requests.
        if has_entry_point {
            note.push_str("; it may still make automatic provider requests, so move it out of the extensions directory to stop it");
        }
        plan.preserved.push(note);
    }
    plan
}

// Never follows a link, either at the path itself or in a directory below HOME.
fn inspect(home: &Path, path: &Path, max_bytes: u64) -> Entry {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Entry::Absent;
        }
        Err(error) => return Entry::Unsafe(format!("cannot be read ({error})")),
    };
    let linked_directory = path
        .parent()
        .is_some_and(|parent| reached_through_link(home, parent));
    if metadata.is_symlink() {
        return Entry::Unsafe("is a link".to_string());
    }
    if linked_directory {
        return Entry::Unsafe("is reached through a linked directory".to_string());
    }
    let mut bytes = Vec::new();
    let read = open_regular_file(path).and_then(|file| match file {
        Some(file) => file
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map(|_| true),
        None => Ok(false),
    });
    match read {
        Ok(true) if bytes.len() as u64 > max_bytes => Entry::Unsafe("is too large".to_string()),
        Ok(true) => Entry::File(bytes),
        // A concurrent retirement can remove the file between the two probes.
        Ok(false) if std::fs::symlink_metadata(path).is_err() => Entry::Absent,
        Ok(false) => Entry::Unsafe("is not a regular file".to_string()),
        Err(error) => Entry::Unsafe(format!("cannot be read ({error})")),
    }
}

fn reached_through_link(home: &Path, directory: &Path) -> bool {
    directory
        .ancestors()
        .take_while(|ancestor| *ancestor != home)
        .any(|ancestor| std::fs::symlink_metadata(ancestor).is_ok_and(|entry| entry.is_symlink()))
}

// True when an identical backup already exists; anything else there is refused.
fn backed_up(home: &Path, owned: &Owned) -> Result<bool, InitError> {
    match inspect(home, &owned.backup, owned.bytes.len() as u64) {
        Entry::Absent => {
            fs::preflight_targets(home, &[&owned.backup])?;
            Ok(false)
        }
        Entry::File(bytes) if bytes == owned.bytes => Ok(true),
        _ => Err(refuse(
            &owned.path,
            format!(
                "not removed because its backup path {} holds something else; move that entry away and retry",
                owned.backup.display()
            ),
        )),
    }
}

// Staging plus a hard link, which refuses an existing name, means a partial backup never has the final name.
fn back_up(home: &Path, owned: &Owned) -> Result<(), InitError> {
    if backed_up(home, owned)? {
        return Ok(());
    }
    fs::create_private_dir_all(&home.join(BACKUPS))?;
    let publish = || -> io::Result<()> {
        let staging = StagingDirectory::create_beside(&owned.backup)?;
        let staged = staging.path().join("staged");
        write_new_file(&staged, &owned.bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::hard_link(&staged, &owned.backup)
    };
    match publish() {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists && backed_up(home, owned)? => Ok(()),
        Err(source) => Err(InitError::Write {
            path: owned.backup.clone(),
            source,
        }),
    }
}

// Backups must be durable before any source disappears.
fn sync_directory(directory: &Path) -> Result<(), InitError> {
    #[cfg(unix)]
    std::fs::File::open(directory)
        .and_then(|handle| handle.sync_all())
        .map_err(|source| InitError::Write {
            path: directory.to_path_buf(),
            source,
        })?;
    Ok(())
}

// The source is moved out of extension discovery before it is judged for the last
// time, so a later edit is seen and put back rather than deleted.
fn remove_owned(home: &Path, owned: &Owned, take: &mut Take<'_>) -> Result<(), InitError> {
    let changed = || {
        refuse(
            &owned.path,
            "changed after it was backed up and was not removed; retry after the other writer finishes",
        )
    };
    match inspect(home, &owned.path, owned.bytes.len() as u64) {
        Entry::Absent => return Ok(()),
        Entry::File(bytes) if bytes == owned.bytes => {}
        _ => return Err(changed()),
    }
    let write_error = |source| InitError::Write {
        path: owned.path.clone(),
        source,
    };
    let staging = StagingDirectory::create_beside(&home.join(RETIRING)).map_err(write_error)?;
    let moved = staging.path().join("source");
    match take(&owned.path, &moved) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        result => result.map_err(write_error)?,
    }
    let failure = match inspect(home, &moved, owned.bytes.len() as u64) {
        Entry::File(bytes) if bytes == owned.bytes => match std::fs::remove_file(&moved) {
            Ok(()) => return Ok(()),
            Err(source) => write_error(source),
        },
        _ => changed(),
    };
    Err(put_back(staging, &owned.path, failure))
}

// A hard link never replaces what another writer has since created at `path`.
fn put_back(staging: StagingDirectory, path: &Path, failure: InitError) -> InitError {
    let moved = staging.path().join("source");
    match std::fs::hard_link(&moved, path) {
        Ok(()) => failure,
        Err(error) => {
            // Dropping the staging directory would delete the only copy.
            std::mem::forget(staging);
            refuse(
                path,
                format!(
                    "{failure}; it could not be put back ({error}) and is kept at {}",
                    moved.display()
                ),
            )
        }
    }
}

// Drops the emptied extension directory and describes what happened.
fn finish(home: &Path, plan: Plan, dry_run: bool) -> Option<String> {
    let mut notes = Vec::new();
    let directory = home.join(DIRECTORY);
    let touched = plan
        .files
        .iter()
        .any(|owned| owned.path.starts_with(&directory));
    if !plan.files.is_empty() {
        let verb = if dry_run { "would retire" } else { "retired" };
        notes.push(describe(home, verb, &plan.files));
    }
    // With nothing preserved and nothing retired, an empty directory is left
    // over from an earlier partial run.
    let leftover = !plan.files.is_empty() || plan.preserved.is_empty();
    notes.extend(plan.preserved);
    if touched && has_other_entries(home, &directory) {
        notes.push(format!(
            "kept {} and the other files in it",
            directory.display()
        ));
    } else if !dry_run && (touched || leftover) {
        notes.extend(remove_if_empty(home, &directory));
    }
    (!notes.is_empty()).then(|| notes.join("; "))
}

fn has_other_entries(home: &Path, directory: &Path) -> bool {
    std::fs::read_dir(directory).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| !PAIRS[0].iter().any(|file| home.join(file) == entry.path()))
    })
}

// Emptiness is checked first: an unwritable parent fails `rmdir` even when the
// directory is not empty.
fn remove_if_empty(home: &Path, directory: &Path) -> Option<String> {
    let empty = !reached_through_link(home, directory)
        && std::fs::read_dir(directory).is_ok_and(|mut entries| entries.next().is_none());
    if !empty {
        return None;
    }
    match std::fs::remove_dir(directory) {
        Err(error) if error.kind() != ErrorKind::NotFound => Some(format!(
            "could not remove the empty directory {} ({error})",
            directory.display()
        )),
        _ => None,
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn refuse(path: &Path, reason: impl Into<String>) -> InitError {
    InitError::UnwritableTarget {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A scratch HOME holding the directory install, removed on drop.
    struct Home(PathBuf);

    impl Home {
        fn installed(name: &str) -> Self {
            let home =
                std::env::temp_dir().join(format!("lgtm-retire-{name}-{}", std::process::id()));
            std::fs::create_dir_all(home.join(DIRECTORY)).expect("extension directory");
            for (file, role) in PAIRS[0].iter().zip(["index", "gates"]) {
                std::fs::write(home.join(file), shipped(role)).expect("router file");
            }
            Self(home)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    // Read at run time so the retired router is never embedded in the crate.
    fn shipped(role: &str) -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("tests/fixtures/pi/retired-jev-auto-{role}.txt")),
        )
        .expect("historical fixture")
    }

    fn rename(from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    #[test]
    fn interruption_between_removals_keeps_the_helper_and_a_retry_converges() {
        let home = Home::installed("interrupted");
        let [index, gates] = PAIRS[0].map(|file| home.0.join(file));
        let mut removals = 0;
        let interrupted = retire_with(&home.0, false, &mut |from, to| {
            removals += 1;
            if removals > 1 {
                return Err(io::Error::other("interrupted"));
            }
            rename(from, to)
        });
        let message = interrupted.expect_err("interrupted").to_string();
        for needle in ["interrupted", "already retired", BACKUPS, "/reload"] {
            assert!(message.contains(needle), "{needle}: {message}");
        }
        assert!(message.contains(&index.display().to_string()), "{message}");
        assert!(!index.exists(), "entry point goes first");
        assert_eq!(std::fs::read(&gates).expect("helper"), shipped("gates"));

        let retried = retire(&home.0, false).expect("retry");
        assert!(retried.is_some_and(|note| note.starts_with("retired")));
        assert!(!home.0.join(DIRECTORY).exists());
        assert!(matches!(retire(&home.0, false), Ok(None)));
    }

    // The edit lands after the last check of the source path, just before the move.
    #[test]
    fn an_edit_landing_after_the_check_survives() {
        let home = Home::installed("late-edit");
        let [index, gates] = PAIRS[0].map(|file| home.0.join(file));
        let result = retire_with(&home.0, false, &mut |from, to| {
            if from == gates {
                std::fs::write(from, b"edited")?;
            }
            rename(from, to)
        });
        let message = result.expect_err("changed source").to_string();
        for needle in ["changed after it was backed up", "already retired"] {
            assert!(message.contains(needle), "{needle}: {message}");
        }
        assert!(!index.exists());
        assert_eq!(std::fs::read(&gates).expect("edited helper"), b"edited");
        assert_eq!(staged(&home.0), Vec::<PathBuf>::new());
        let backup = home
            .0
            .join(BACKUPS)
            .join(format!("gates.{GATES_SHA256}.bak"));
        assert_eq!(std::fs::read(backup).expect("backup"), shipped("gates"));
    }

    #[test]
    fn a_failed_put_back_keeps_the_moved_bytes_and_names_them() {
        let home = Home::installed("put-back");
        let [index, _] = PAIRS[0].map(|file| home.0.join(file));
        let result = retire_with(&home.0, false, &mut |from, to| {
            std::fs::write(from, b"edited")?;
            rename(from, to)?;
            std::fs::write(from, b"newer")
        });
        let message = result.expect_err("occupied source").to_string();
        let kept = staged(&home.0);
        assert_eq!(kept.len(), 1, "{kept:?}");
        let moved = kept[0].join("source");
        assert!(message.contains(&moved.display().to_string()), "{message}");
        assert_eq!(std::fs::read(moved).expect("kept bytes"), b"edited");
        assert_eq!(std::fs::read(index).expect("newer file"), b"newer");
    }

    // Removal staging directories left under `.pi/agent`.
    fn staged(home: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(home.join(".pi/agent"))
            .expect("agent directory")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.to_string_lossy().contains(".lgtm-staging-"))
            .collect()
    }
}
