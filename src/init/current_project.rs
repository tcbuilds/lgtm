//! Refresh the Pi installation of the project in the current directory, whether
//! or not it is registered. No other directory is searched.

use std::fs;
use std::path::{Component, Path, PathBuf};

use super::config::validate_config;
use super::fs::{preflight_file_targets, preflight_targets};
use super::managed_refresh::AbsentPiSettings;
use super::pi::ExtensionScope;
use super::pi_installations::{
    Identity, Installation, Tally, check_record, declared_binary, identify, managed_record,
    persist, plan_extension, recorded_scope, refresh_managed, refresh_one,
};
use super::{InitAgent, read_if_exists};
use crate::pi_state::resolve_initialized_root;

const CONFIG: &str = ".lgtm/config.json";
const EXTENSION: &str = ".pi/extensions/lgtm.ts";
const REPORTED: [&str; 3] = [".pi/settings.json", ".pi/pi-lsp.json", EXTENSION];

/// What happened to the current project.
pub(super) struct Current {
    /// The lines shown to the user, or why refreshing the project failed.
    pub(super) report: Result<String, String>,
    /// The confirmed extension, so that its registration is not processed
    /// again, whether or not its refresh succeeded.
    pub(super) target: Option<PathBuf>,
}

/// A project whose Pi extension is proven to be an owned one that runs this
/// executable. The root is canonical, so it is a real directory.
struct Confirmed {
    root: PathBuf,
    /// The path the extension declares, which resolves to this executable.
    binary: PathBuf,
}

pub(super) fn refresh(
    cwd: Option<&Path>,
    home_root: &Path,
    home: &Path,
    binary: &Path,
    tally: &mut Tally,
) -> Current {
    let project = match confirm(cwd, home_root, binary) {
        Ok(project) => project,
        Err(reason) => {
            return Current {
                report: Ok(reason),
                target: None,
            };
        }
    };
    let report = apply(&project, home, tally).map_err(|error| {
        format!(
            "refresh current project {} ({error}); binary is installed, repair and run lgtm refresh",
            project.root.display()
        )
    });
    Current {
        report,
        target: Some(project.root.join(EXTENSION)),
    }
}

// The error is the one-line reason that nothing is adopted.
fn confirm(cwd: Option<&Path>, home_root: &Path, binary: &Path) -> Result<Confirmed, String> {
    let cwd = cwd.ok_or("Current project: none, the current directory is unusable.")?;
    let root = resolve_initialized_root(cwd);
    if let Some(config) = linked_config(cwd, root.as_deref()) {
        return Err(format!(
            "Current project not adopted: linked path {}.",
            config.display()
        ));
    }
    let root = root.ok_or("Current project: none, not an LGTM project.")?;
    if root == home_root {
        return Err("Current project: none, HOME is not a project.".to_string());
    }
    let declared = owned_extension(&root, binary)
        .map_err(|reason| format!("Current project {} not adopted: {reason}.", root.display()))?;
    Ok(Confirmed {
        root,
        binary: declared,
    })
}

// The resolver passes over a linked config, so one below the resolved root
// would otherwise hand the refresh to an outer project.
fn linked_config(cwd: &Path, root: Option<&Path>) -> Option<PathBuf> {
    let cwd = cwd.canonicalize().ok()?;
    cwd.ancestors()
        .take_while(|directory| Some(*directory) != root)
        .map(|directory| directory.join(CONFIG))
        .find(|config| fs::symlink_metadata(config).is_ok_and(|found| found.is_symlink()))
}

// A relative path means something else from each directory, and /proc or /dev
// from each process.
fn is_stable_path(declared: &Path) -> bool {
    declared.is_absolute()
        && !declared
            .components()
            .any(|component| component == Component::ParentDir)
        && !declared.starts_with("/proc")
        && !declared.starts_with("/dev")
}

fn owned_extension(root: &Path, binary: &Path) -> Result<PathBuf, String> {
    let config = root.join(CONFIG);
    let target = root.join(EXTENSION);
    preflight_targets(root, &[&config, &target])
        .and_then(|()| preflight_file_targets(&[&config, &target]))
        .map_err(|error| format!("linked or unusable path ({error})"))?;
    match validate_config(&config) {
        Ok(Some(_)) => {}
        Ok(None) => return Err("invalid config (it is empty)".to_string()),
        Err(error) => return Err(format!("invalid config ({error})")),
    }
    let existing = read_if_exists(&target)
        .map_err(|error| format!("unreadable Pi extension ({error})"))?
        .ok_or("no Pi extension (missing or disabled)")?;
    let edited = "edited Pi extension";
    let declared = declared_binary(&existing).ok_or(edited)?;
    if !is_stable_path(&declared) {
        return Err(format!(
            "its Pi extension declares an unusable executable path ({}); it must be absolute, \
             without `..`, and outside /proc and /dev",
            declared.display()
        ));
    }
    let resolved = fs::canonicalize(&declared).ok();
    if resolved.is_none() || resolved != fs::canonicalize(binary).ok() {
        return Err(format!(
            "its Pi extension runs a different executable ({})",
            declared.display()
        ));
    }
    match identify(&existing, &declared, ExtensionScope::Project)? {
        Identity::Owned => Ok(declared),
        Identity::OtherExecutable | Identity::Edited => Err(edited.to_string()),
    }
}

// Refresh, and describe the three reported files whether or not it succeeded.
fn apply(project: &Confirmed, home: &Path, tally: &mut Tally) -> Result<String, String> {
    let files = REPORTED.map(|relative| project.root.join(relative));
    // A file that cannot be read makes the refresh fail and say why.
    let read = |path: &PathBuf| read_if_exists(path).ok().flatten();
    let before = files.each_ref().map(read);
    let outcome = write(project, home);
    let mut states = String::new();
    for ((relative, path), before) in REPORTED.iter().zip(&files).zip(before) {
        let state = match (before, read(path)) {
            (None, Some(_)) => "created",
            (None, None) => "not created",
            (before, after) if before == after => "unchanged",
            _ => "updated",
        };
        states.push_str(&format!("\n  {relative}: {state}"));
    }
    match outcome {
        Ok(writes) => {
            tally.record(writes);
            Ok(format!(
                "Current project {}:{states}",
                project.root.display()
            ))
        }
        Err(error) => Err(format!("{error}{states}\n")),
    }
}

// Whatever can be checked in advance is, so that a foreign extension backup or a
// full registry leaves the project untouched.
fn write(project: &Confirmed, home: &Path) -> Result<usize, String> {
    let mut installation = installation(project, home)?;
    plan_extension(&installation)?;
    check_record(home, &installation).map_err(|error| error.to_string())?;
    let managed = refresh_managed(&mut installation, home, AbsentPiSettings::Create)?
        .ok_or("the project root disappeared")?;
    let extension = refresh_one(&installation)?;
    persist(home, installation).map_err(|error| error.to_string())?;
    Ok(managed + extension)
}

// The guidance recorded for this same installation is kept, and with it the
// scope of a default init. A new record knows no guidance, so that only guidance
// files that exist are refreshed and an owner's manifest is not adopted.
fn installation(project: &Confirmed, home: &Path) -> Result<Installation, String> {
    let mut managed = managed_record(&project.root, InitAgent::Pi, false, false);
    managed.guidance.clear();
    let mut installation = Installation {
        version: 1,
        target: project.root.join(EXTENSION),
        binary: project.binary.clone(),
        global: false,
        managed: Some(managed),
    };
    let recorded = recorded_scope(home, &installation).map_err(|error| error.to_string())?;
    if let Some(existing) = recorded
        && let Some(managed) = installation.managed.as_mut()
    {
        managed.guidance = existing.guidance;
        managed.codex_digest = existing.codex_digest;
    }
    Ok(installation)
}
