//! Track and refresh managed installations without searching unrelated repositories.
//! The registry keeps its original Pi directory name for compatibility.

mod record;

use std::path::{Path, PathBuf};
use std::time::Instant;

use sha2::{Digest, Sha256};

use super::antigravity::BridgeScope;
use super::fs::{
    commit_write, preflight_file_targets, preflight_targets, stage_private_write, stage_write,
};
use super::managed_refresh::AbsentPiSettings;
use super::pi::{self, ExtensionScope};
use super::{InitError, check_output_size, current_project, read_if_exists};

pub(super) use record::{
    Installation, ManagedInstallation, check_record, persist, read_installation, record_path,
};
use record::{
    MAX_INSTALLATIONS, REFRESH_BUDGET, registry, registry_full_reason, registry_timeout_reason,
};

/// Counts reported in the refresh summary.
#[derive(Default)]
pub(super) struct Tally {
    refreshed: usize,
    preserved: usize,
    stale: usize,
    file_writes: usize,
    warnings: Vec<String>,
}

impl Tally {
    /// Keep each warning once: two records can share one manifest.
    fn warn(&mut self, warnings: Vec<String>) {
        for warning in warnings {
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
        }
    }

    /// Count one installation that was processed.
    pub(super) fn record(&mut self, writes: usize) {
        if writes > 0 {
            self.refreshed += 1;
            self.file_writes += writes;
        } else {
            self.preserved += 1;
        }
    }
}

/// Register a Pi extension, keeping the wider guidance that an earlier init
/// recorded for this same installation.
pub(crate) fn register(
    home: &Path,
    target: &Path,
    binary: &str,
    scope: ExtensionScope,
) -> Result<(), InitError> {
    let mut installation = extension_installation(home, target, binary, scope)?;
    let previous = recorded_guidance(home, &installation)?;
    retain_recorded_guidance(&mut installation, &previous);
    persist(home, installation)
}

/// Build and check the record of a global init before it changes a file. Only
/// global init starts tracking the personal Antigravity manifest. The extension,
/// and even the home directory, may not exist yet, so the caller resolves it.
pub(super) fn prepare_global_registration(
    resolved_home: &Path,
    binary: &str,
) -> Result<PreparedRegistration, InitError> {
    let mut managed = managed_record(resolved_home, super::InitAgent::Pi, true, false);
    managed
        .guidance
        .push(BridgeScope::Global.target(resolved_home));
    let installation = Installation {
        version: 1,
        target: resolved_home.join(".pi/agent/extensions/lgtm.ts"),
        binary: PathBuf::from(binary),
        global: true,
        managed: Some(managed),
    };
    recorded_scope(resolved_home, &installation)?;
    check_serialized_record(resolved_home, &installation)?;
    Ok(PreparedRegistration {
        home: resolved_home.to_path_buf(),
        installation,
    })
}

/// Check that a finished record can be stored, in the form `persist` writes, and
/// read back. JSON cannot hold a path that is not UTF-8.
fn check_serialized_record(home: &Path, installation: &Installation) -> Result<(), InitError> {
    let path = record_path(home, installation);
    let bytes = serde_json::to_vec(installation).map_err(|error| InitError::UnwritableTarget {
        path: path.clone(),
        reason: format!("serialize the installation record ({error})"),
    })?;
    check_output_size(&path, &bytes)
}

/// The managed scope recorded for this same installation, if it is registered.
pub(super) fn recorded_scope(
    home: &Path,
    installation: &Installation,
) -> Result<Option<ManagedInstallation>, InitError> {
    check_record(home, installation)?;
    let path = record_path(home, installation);
    if read_if_exists(&path)?.is_none() {
        return Ok(None);
    }
    let reject = |reason: String| InitError::UnwritableTarget {
        path: path.clone(),
        reason,
    };
    let recorded = read_installation(&path).map_err(reject)?;
    if !is_same_installation(&recorded, installation) {
        return Err(reject(
            "the registration describes a different installation; move it aside, then retry"
                .to_string(),
        ));
    }
    if let Some(managed) = &recorded.managed {
        recorded_selection(&recorded, managed).map_err(reject)?;
    }
    Ok(recorded.managed)
}

fn recorded_guidance(home: &Path, installation: &Installation) -> Result<Vec<PathBuf>, InitError> {
    Ok(recorded_scope(home, installation)?
        .map(|managed| managed.guidance)
        .unwrap_or_default())
}

/// What a validated record lets a refresh maintain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RecordedSelection {
    /// Whose hooks, settings, and extension belong to the record.
    adapter: super::InitAgent,
    guidance: super::InitAgent,
}

/// Recover the selection behind a record. Its target must be the fixed one for
/// its adapter, and its guidance list only answers whether the project's own
/// manifest is enrolled; no path in it becomes a destination.
fn recorded_selection(
    installation: &Installation,
    managed: &ManagedInstallation,
) -> Result<RecordedSelection, String> {
    use super::InitAgent::{Antigravity, Claude, Codex, Pi};
    let adapter = match managed.agent.as_str() {
        "claude" => Claude,
        "codex" => Codex,
        "pi" => Pi,
        "antigravity" => Antigravity,
        _ => return Err("registered adapter is unsupported".to_string()),
    };
    if !managed.root.is_absolute() || !installation.target.starts_with(&managed.root) {
        return Err("registered installation root is invalid".to_string());
    }
    let expected = if installation.global {
        if adapter != Pi || managed.rules_only {
            return Err("registered global installation is not a Pi extension".to_string());
        }
        ".pi/agent/extensions/lgtm.ts"
    } else {
        let scope = if managed.rules_only {
            RegistrationScope::RulesOnly
        } else {
            RegistrationScope::Full
        };
        record_identity(adapter, scope).target
    };
    if installation.target != managed.root.join(expected) {
        if adapter == Pi && !managed.rules_only {
            return Err("registered path is not a Pi extension location".to_string());
        }
        return Err(format!(
            "registered target does not match its adapter ({}, expected {expected})",
            managed.agent
        ));
    }
    let guidance = if is_combined(managed, installation.global, &managed.guidance) {
        super::InitAgent::ProjectDefault
    } else {
        adapter
    };
    Ok(RecordedSelection { adapter, guidance })
}

/// Whether a project record stands for a default init: a Pi record, or the
/// Claude record left beside a foreign Pi extension, that enrolls the manifest.
fn is_combined(managed: &ManagedInstallation, global: bool, guidance: &[PathBuf]) -> bool {
    let is_default_adapter =
        managed.agent == "pi" || (managed.agent == "claude" && !managed.rules_only);
    !global
        && is_default_adapter
        && guidance.contains(&BridgeScope::WorkspaceWithEntry.target(&managed.root))
}

/// The binary and rules-only flag may change between two inits of one target.
fn is_same_installation(recorded: &Installation, expected: &Installation) -> bool {
    let identity = |installation: &Installation| {
        installation
            .managed
            .as_ref()
            .map(|managed| (managed.root.clone(), managed.agent.clone()))
    };
    recorded.target == expected.target
        && recorded.global == expected.global
        && identity(recorded) == identity(expected)
}

/// Keep an enrolled Antigravity manifest, and for a project the whole default
/// selection. Only fixed paths are added, never one read from the record.
fn retain_recorded_guidance(installation: &mut Installation, previous: &[PathBuf]) {
    let Some(managed) = installation.managed.as_mut() else {
        return;
    };
    if installation.global {
        let bridge = BridgeScope::Global.target(&managed.root);
        if previous.contains(&bridge) && !managed.guidance.contains(&bridge) {
            managed.guidance.push(bridge);
        }
    } else if is_combined(managed, false, previous) {
        managed.guidance =
            super::rules::target_paths(&managed.root, super::InitAgent::ProjectDefault);
    }
}

fn extension_installation(
    home: &Path,
    target: &Path,
    binary: &str,
    scope: ExtensionScope,
) -> Result<Installation, InitError> {
    if !home.is_absolute() || !Path::new(binary).is_absolute() {
        return Err(InitError::UnwritableTarget {
            path: target.to_path_buf(),
            reason: "Pi installation HOME and executable must be absolute paths".to_string(),
        });
    }
    preflight_file_targets(&[target])?;
    let target = std::fs::canonicalize(target).map_err(|source| InitError::Read {
        path: target.to_path_buf(),
        source,
    })?;
    let global = scope == ExtensionScope::Global;
    let root = target
        .ancestors()
        .nth(if global { 4 } else { 3 })
        .ok_or_else(|| InitError::UnwritableTarget {
            path: target.clone(),
            reason: "Pi installation has no root".to_string(),
        })?;
    let managed = managed_record(root, super::InitAgent::Pi, global, false);
    Ok(Installation {
        version: 1,
        target,
        binary: PathBuf::from(binary),
        global,
        managed: Some(managed),
    })
}

pub(super) fn managed_record(
    root: &Path,
    agent: super::InitAgent,
    global: bool,
    rules_only: bool,
) -> ManagedInstallation {
    ManagedInstallation {
        root: root.to_path_buf(),
        agent: adapter_name(agent).to_string(),
        rules_only,
        guidance: super::managed_refresh::guidance_paths(root, agent, global),
        codex_digest: (agent == super::InitAgent::Codex && !global).then(|| {
            format!(
                "{:x}",
                Sha256::digest(super::rules::agents_document().as_bytes())
            )
        }),
    }
}

/// What one project init leaves for later refreshes to maintain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegistrationScope {
    Full,
    RulesOnly,
    /// Everything except the owner's own `.pi/extensions/lgtm.ts`.
    ForeignPiExtension,
}

/// A record that passed every check `persist` makes.
pub(super) struct PreparedRegistration {
    home: PathBuf,
    installation: Installation,
}

impl PreparedRegistration {
    /// Write the record as prepared, once the installed files are in place.
    pub(super) fn persist(self) -> Result<(), InitError> {
        if self.installation.global {
            require_installed_file(&self.home, &self.installation.target)?;
        }
        persist(&self.home, self.installation)
    }
}

/// A global record always stands for an extension that exists, be it LGTM's or
/// an owner's, and that no link redirects.
fn require_installed_file(home: &Path, target: &Path) -> Result<(), InitError> {
    preflight_targets(home, &[target])?;
    preflight_file_targets(&[target])?;
    std::fs::symlink_metadata(target)
        .map(|_| ())
        .map_err(|source| InitError::Read {
            path: target.to_path_buf(),
            source,
        })
}

/// Build and check a project's record before init changes any project file.
pub(super) fn prepare_registration(
    root: &Path,
    agent: super::InitAgent,
    scope: RegistrationScope,
) -> Result<PreparedRegistration, InitError> {
    let home = std::env::var_os("HOME").ok_or_else(|| InitError::UnwritableTarget {
        path: root.to_path_buf(),
        reason: "HOME is required to track installations".to_string(),
    })?;
    prepare_registration_at(Path::new(&home), root, agent, scope)
}

fn prepare_registration_at(
    home: &Path,
    root: &Path,
    agent: super::InitAgent,
    scope: RegistrationScope,
) -> Result<PreparedRegistration, InitError> {
    let root = std::fs::canonicalize(root).map_err(|source| InitError::Read {
        path: root.to_path_buf(),
        source,
    })?;
    let identity = record_identity(agent, scope);
    let mut managed = managed_record(&root, agent, false, identity.rules_only);
    managed.agent = identity.adapter.to_string();
    let mut installation = Installation {
        version: 1,
        target: root.join(identity.target),
        binary: PathBuf::from(pi::hook_binary()?),
        global: false,
        managed: Some(managed),
    };
    let previous = recorded_guidance(home, &installation)?;
    retain_recorded_guidance(&mut installation, &previous);
    check_serialized_record(home, &installation)?;
    Ok(PreparedRegistration {
        home: home.to_path_buf(),
        installation,
    })
}

struct RecordIdentity {
    adapter: &'static str,
    /// Relative to the project root; it need not exist yet.
    target: &'static str,
    rules_only: bool,
}

fn record_identity(agent: super::InitAgent, scope: RegistrationScope) -> RecordIdentity {
    use super::InitAgent::{Antigravity, Claude, Codex, Pi, ProjectDefault};
    use RegistrationScope::{ForeignPiExtension, Full, RulesOnly};
    let (target, rules_only) = match (agent, scope) {
        (Claude, RulesOnly) => (".claude/rules", true),
        (Claude, Full | ForeignPiExtension) | (ProjectDefault, ForeignPiExtension) => {
            (".claude/settings.json", false)
        }
        (Codex, RulesOnly) => ("AGENTS.md", true),
        (Codex, Full | ForeignPiExtension) => (".codex/hooks.json", false),
        (Pi | ProjectDefault, Full) => (".pi/extensions/lgtm.ts", false),
        (Pi, RulesOnly | ForeignPiExtension) | (ProjectDefault, RulesOnly) => ("AGENTS.md", true),
        (Antigravity, RulesOnly) => (".agents/rules.json", true),
        (Antigravity, Full | ForeignPiExtension) => (".agents/rules.json", false),
    };
    let adapter = if (agent, scope) == (ProjectDefault, ForeignPiExtension) {
        "claude"
    } else {
        adapter_name(agent)
    };
    RecordIdentity {
        adapter,
        target,
        rules_only,
    }
}

/// The stored adapter. The default selection has no name of its own: its record
/// is a Pi record that also lists the other guidance.
fn adapter_name(agent: super::InitAgent) -> &'static str {
    match agent {
        super::InitAgent::Claude => "claude",
        super::InitAgent::Codex => "codex",
        super::InitAgent::Pi | super::InitAgent::ProjectDefault => "pi",
        super::InitAgent::Antigravity => "antigravity",
    }
}

/// Make every registration check for a guidance-only init, without writing.
pub fn check_rules_registration(root: &Path, agent: super::InitAgent) -> Result<(), InitError> {
    prepare_registration(root, agent, RegistrationScope::RulesOnly).map(|_| ())
}

pub fn register_rules(root: &Path, agent: super::InitAgent) -> Result<(), String> {
    prepare_registration(root, agent, RegistrationScope::RulesOnly)
        .and_then(PreparedRegistration::persist)
        .map_err(|error| error.to_string())
}

/// Refresh registered managed output, and the current project's Pi installation,
/// without redetecting repository policy.
/// Never reinstall removed hooks or files: absence may mean deliberate disablement.
pub fn refresh() -> Result<String, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is required to refresh Pi installations")?;
    let binary =
        std::env::current_exe().map_err(|error| format!("resolve executable ({error})"))?;
    let home = Path::new(&home);
    // An unusable working directory only means there is no current project.
    let cwd = std::env::current_dir().ok();
    let (current, others) = match refresh_at(home, &binary, cwd.as_deref()) {
        Ok(outcomes) => outcomes,
        Err(error) => return Err(with_pending_retirement(home, error)),
    };
    let others = match others {
        Ok(summary) => retire_router(home, summary),
        Err(error) => Err(with_pending_retirement(home, error)),
    };
    match (current, others) {
        (Ok(current), Ok(others)) => Ok(format!("{current}\n{others}")),
        // Either failure keeps both reports.
        (current, others) => Err(format!(
            "{}\n{}",
            current.unwrap_or_else(|error| error),
            others.unwrap_or_else(|error| error)
        )),
    }
}

// `lgtm update` discards a failing child's output, so the router is retired only
// once no registered installation can fail and hide the report.
fn retire_router(home: &Path, summary: String) -> Result<String, String> {
    match super::jev_auto::retire(home, false) {
        Ok(Some(note)) => Ok(format!("{summary}\n{note}")),
        Ok(None) => Ok(summary),
        Err(error) => Err(format!(
            "{summary}\nretire global Jev auto ({})",
            super::jev_auto::retirement_failure(&error)
        )),
    }
}

fn with_pending_retirement(home: &Path, error: String) -> String {
    if matches!(super::jev_auto::retire(home, true), Ok(None)) {
        return error;
    }
    format!("{error}\nJEV Auto retirement did not run; it will on the next successful refresh")
}

/// The reports for the current project and for every other installation.
type Outcomes = (Result<String, String>, Result<String, String>);

fn refresh_at(home: &Path, binary: &Path, cwd: Option<&Path>) -> Result<Outcomes, String> {
    if !home.is_absolute() {
        return Err("Pi installation HOME must be an absolute path".to_string());
    }
    let directory = registry(home);
    preflight_targets(home, &[&directory.join("installation.json")])
        .map_err(|error| error.to_string())?;
    // Registration stores canonical targets; HOME may use macOS /var aliases.
    let global_root = std::fs::canonicalize(home)
        .map_err(|error| format!("resolve installation HOME ({error})"))?;
    let global_target = global_root.join(".pi/agent/extensions/lgtm.ts");
    let snapshot = read_registry(&directory, binary, &global_target)?;
    let mut tally = Tally::default();
    let current = current_project::refresh(cwd, &global_root, home, binary, &mut tally);
    if current.report.is_ok()
        && let Some(target) = &current.target
    {
        tally.warn(current_project_warnings(home, target, binary));
    }
    let others = refresh_others(
        home,
        &global_root,
        binary,
        current.target.as_deref(),
        tally,
        snapshot,
    );
    Ok((current.report, others))
}

/// The manifest conflicts of the current project, from the record its refresh
/// has just written.
fn current_project_warnings(home: &Path, target: &Path, binary: &Path) -> Vec<String> {
    let mut identity = Installation {
        version: 1,
        target: target.to_path_buf(),
        binary: binary.to_path_buf(),
        global: false,
        managed: None,
    };
    let recorded = extension_root(&identity)
        .map(|root| managed_record(root, super::InitAgent::Pi, false, false))
        .and_then(|managed| {
            identity.managed = Some(managed);
            read_installation(&record_path(home, &identity))
        });
    match recorded {
        Ok(installation) => bridge_warnings(&installation, home),
        Err(error) => vec![unchecked_manifest(&error)],
    }
}

/// The manifest conflicts of a refreshed installation. The refresh is already
/// done, so failing to look again is itself only a warning.
fn bridge_warnings(installation: &Installation, home: &Path) -> Vec<String> {
    let Some(managed) = &installation.managed else {
        return Vec::new();
    };
    if lacks_project_config(managed, installation.global) {
        return Vec::new();
    }
    recorded_selection(installation, managed)
        .and_then(|selection| {
            super::managed_refresh::bridge_warnings(
                managed,
                selection.guidance,
                installation.global,
                home,
            )
            .map_err(|error| error.to_string())
        })
        .unwrap_or_else(|error| vec![unchecked_manifest(&error)])
}

fn unchecked_manifest(error: &str) -> String {
    format!("warning: Antigravity manifest not checked for conflicting entries ({error})")
}

/// A full project installation without its config was removed by its owner.
fn lacks_project_config(managed: &ManagedInstallation, global: bool) -> bool {
    !global && !managed.rules_only && !managed.root.join(".lgtm/config.json").is_file()
}

/// Refresh every registration in the snapshot except the current project's Pi
/// installation, and an owned global extension that has none.
fn refresh_others(
    home: &Path,
    global_root: &Path,
    binary: &Path,
    current: Option<&Path>,
    mut tally: Tally,
    snapshot: RegistrySnapshot,
) -> Result<String, String> {
    let directory = registry(home);
    for (_, installation) in snapshot.installations {
        if current == Some(installation.target.as_path()) && is_pi_extension(&installation) {
            continue;
        }
        check_refresh_deadline(&directory, snapshot.deadline)?;
        refresh_record(installation, home, binary, &mut tally)?;
    }
    check_refresh_deadline(&directory, snapshot.deadline)?;
    if !snapshot.global_registered {
        let migrated = refresh_legacy_global(global_root, binary)?;
        if migrated > 0 {
            tally.record(migrated);
        }
    }
    let Tally {
        refreshed,
        preserved,
        stale,
        file_writes,
        warnings,
    } = tally;
    let mut summary = format!(
        "LGTM installations: {refreshed} refreshed, {preserved} unchanged or preserved, {stale} stale registrations skipped (missing project root; records kept for manual cleanup); {file_writes} managed file writes. Reload running agent sessions. Run lgtm refresh inside an existing Pi project to adopt it; register other untracked installations once with the appropriate lgtm init command."
    );
    for warning in warnings {
        summary.push('\n');
        summary.push_str(&warning);
    }
    Ok(summary)
}

/// The registry as it was before a refresh changed anything.
struct RegistrySnapshot {
    /// Every record with its path, in the order to refresh them.
    installations: Vec<(PathBuf, Installation)>,
    /// Whether some record, whatever its executable, is the global extension's.
    global_registered: bool,
    /// When the whole refresh, including this read, must stop starting work.
    deadline: Instant,
}

/// Read and check every record, so that an invalid registry stops a refresh
/// before it changes the current project or any other.
fn read_registry(
    directory: &Path,
    binary: &Path,
    global_target: &Path,
) -> Result<RegistrySnapshot, String> {
    let deadline = Instant::now() + REFRESH_BUDGET;
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("read Pi installation registry ({error})")),
    };
    let mut global_registered = false;
    let mut installations = Vec::new();
    for (index, entry) in entries.into_iter().flatten().enumerate() {
        if index >= MAX_INSTALLATIONS {
            return Err(registry_full_reason(directory));
        }
        check_refresh_deadline(directory, deadline)?;
        let path = entry
            .map_err(|error| format!("read Pi installation entry ({error})"))?
            .path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let installation = read_installation(&path)
            .and_then(|installation| {
                check_identity(&installation, binary)?;
                Ok(installation)
            })
            .map_err(|error| name_record(&path, error))?;
        global_registered |= installation.target == global_target;
        installations.push((path, installation));
    }
    // An Antigravity record only reads the entry block in AGENTS.md, which another
    // record of the same project may restore, so it must come after that one.
    installations.sort_by(|(left_path, left), (right_path, right)| {
        (is_explicit_antigravity(left), left_path)
            .cmp(&(is_explicit_antigravity(right), right_path))
    });
    check_refresh_deadline(directory, deadline)?;
    Ok(RegistrySnapshot {
        installations,
        global_registered,
        deadline,
    })
}

/// Check that a record's adapter, root, and target agree. A record of another
/// executable is preserved, so its adapter need not be known here.
fn check_identity(installation: &Installation, binary: &Path) -> Result<(), String> {
    if !uses_binary(installation, binary) {
        return Ok(());
    }
    match &installation.managed {
        Some(managed) => recorded_selection(installation, managed).map(|_| ()),
        None => extension_root(installation).map(|_| ()),
    }
}

/// Name the record in an error that does not do so yet.
fn name_record(path: &Path, error: String) -> String {
    let record = path.display().to_string();
    if error.contains(&record) {
        return error;
    }
    format!("invalid Pi installation {record} ({error})")
}

fn check_refresh_deadline(directory: &Path, deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err(registry_timeout_reason(directory, "refresh"));
    }
    Ok(())
}

fn uses_binary(installation: &Installation, binary: &Path) -> bool {
    std::fs::canonicalize(&installation.binary).ok().as_deref() == Some(binary)
}

fn is_explicit_antigravity(installation: &Installation) -> bool {
    installation
        .managed
        .as_ref()
        .is_some_and(|managed| managed.agent == "antigravity")
}

fn is_pi_extension(installation: &Installation) -> bool {
    installation
        .managed
        .as_ref()
        .is_none_or(|managed| managed.agent == "pi" && !managed.rules_only)
}

fn refresh_record(
    mut installation: Installation,
    home: &Path,
    binary: &Path,
    tally: &mut Tally,
) -> Result<(), String> {
    if !uses_binary(&installation, binary) {
        tally.preserved += 1;
        return Ok(());
    }
    let Some(managed) = refresh_managed(&mut installation, home, AbsentPiSettings::Keep)? else {
        if installation.managed.is_some() && is_pi_extension(&installation) {
            extension_root(&installation)?;
        }
        tally.stale += 1;
        return Ok(());
    };
    // Migration metadata must survive even when managed files already match.
    // persist avoids writing when the complete registration is unchanged.
    persist(home, installation.clone()).map_err(|error| error.to_string())?;
    let extension = if is_pi_extension(&installation) {
        refresh_one(&installation).map_err(|error| {
            format!(
                "refresh Pi extension {} ({error}); binary is installed, repair and run lgtm refresh-pi",
                installation.target.display()
            )
        })?
    } else {
        0
    };
    tally.record(managed + extension);
    tally.warn(bridge_warnings(&installation, home));
    Ok(())
}

// Discover only the canonical global hook, never scan unrelated repositories.
fn refresh_legacy_global(home: &Path, binary: &Path) -> Result<usize, String> {
    let target = home.join(".pi/agent/extensions/lgtm.ts");
    preflight_targets(home, &[&target]).map_err(|error| error.to_string())?;
    let Some(existing) = read_if_exists(&target).map_err(|error| error.to_string())? else {
        return Ok(0);
    };
    if identify(&existing, binary, ExtensionScope::Global)? != Identity::Owned {
        return Ok(0);
    }
    let mut managed = managed_record(home, super::InitAgent::Pi, true, false);
    managed
        .guidance
        .retain(|path| path != &home.join(".pi/agent/AGENTS.md"));
    let mut installation = Installation {
        version: 1,
        target,
        binary: binary.to_path_buf(),
        global: true,
        managed: Some(managed),
    };
    // The canonical HOME exists here, so this legacy root is never stale.
    let count = refresh_one(&installation)?
        + refresh_managed(&mut installation, home, AbsentPiSettings::Keep)?.unwrap_or(0);
    persist(home, installation).map_err(|error| error.to_string())?;
    Ok(count)
}

/// Refresh the managed files of one registration. `Ok(None)` reports a stale
/// registration whose managed root no longer exists.
pub(super) fn refresh_managed(
    installation: &mut Installation,
    home: &Path,
    absent_pi_settings: AbsentPiSettings,
) -> Result<Option<usize>, String> {
    let selection = match &installation.managed {
        Some(managed) => recorded_selection(installation, managed)?,
        None => return Ok(Some(0)),
    };
    let Some(managed) = &installation.managed else {
        return Ok(Some(0));
    };
    let agent = selection.adapter;
    let metadata = match std::fs::symlink_metadata(&managed.root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("inspect registered installation root ({error})")),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("registered installation root is not a regular directory".to_string());
    }
    if lacks_project_config(managed, installation.global) {
        return Ok(Some(0));
    }
    // The extension reads these settings, so whoever owns it owns them too.
    let configures_pi = agent == super::InitAgent::Pi
        && !managed.rules_only
        && owned_extension_scope(installation)
            .map_err(|error| {
                format!(
                    "inspect Pi extension {} ({error})",
                    installation.target.display()
                )
            })?
            .is_some();
    let count = super::managed_refresh::refresh(&super::managed_refresh::Request {
        root: &managed.root,
        agent,
        guidance: selection.guidance,
        is_global: installation.global,
        rules_only: managed.rules_only,
        known_guidance: &managed.guidance,
        codex_digest: managed.codex_digest.as_deref(),
        home,
        pi_settings: configures_pi.then_some(absent_pi_settings),
    })
    .map_err(|error| {
        format!(
            "refresh managed files in {} ({error})",
            managed.root.display()
        )
    })?;
    let mut guidance =
        super::managed_refresh::guidance_paths(&managed.root, agent, installation.global);
    // Only init starts tracking a manifest, so a record without it stays so.
    let bridge = BridgeScope::WorkspaceOnly.target(&managed.root);
    if !managed.guidance.contains(&bridge) {
        guidance.retain(|path| path != &bridge);
    }
    let Some(managed) = installation.managed.as_mut() else {
        return Ok(Some(count));
    };
    let previous = std::mem::replace(&mut managed.guidance, guidance);
    if agent == super::InitAgent::Codex && !installation.global {
        managed.codex_digest = Some(format!(
            "{:x}",
            Sha256::digest(super::rules::agents_document().as_bytes())
        ));
    }
    retain_recorded_guidance(installation, &previous);
    Ok(Some(count))
}

fn extension_root(installation: &Installation) -> Result<&Path, String> {
    let target = &installation.target;
    let suffix = if installation.global {
        ".pi/agent/extensions/lgtm.ts"
    } else {
        ".pi/extensions/lgtm.ts"
    };
    if !target.ends_with(suffix) {
        return Err("registered path is not a Pi extension location".to_string());
    }
    target
        .ancestors()
        .nth(if installation.global { 4 } else { 3 })
        .ok_or_else(|| "registered extension has no installation root".to_string())
}

/// What an installed extension is, relative to one executable.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Identity {
    Owned,
    OtherExecutable,
    Edited,
}

/// The executable an extension says it runs.
pub(super) fn declared_binary(extension: &str) -> Option<PathBuf> {
    extension.lines().find_map(|line| {
        line.strip_prefix("const LGTM_BINARY = ")
            .and_then(|value| value.strip_suffix(';'))
            .and_then(|value| serde_json::from_str::<String>(value).ok())
            .map(PathBuf::from)
    })
}

/// A tracked path must still reference the same executable. Do not repoint
/// extensions that the owner deliberately moved to a different installation.
pub(super) fn identify(
    existing: &str,
    binary: &Path,
    scope: ExtensionScope,
) -> Result<Identity, String> {
    if declared_binary(existing).as_deref() != Some(binary) {
        return Ok(Identity::OtherExecutable);
    }
    let binary = binary.to_str().ok_or("Pi executable path is not UTF-8")?;
    let generated = pi::render(binary, scope).map_err(|error| error.to_string())?;
    Ok(if pi::owned_template(existing, &generated, scope) {
        Identity::Owned
    } else {
        Identity::Edited
    })
}

/// The scope of an installed extension that LGTM wrote for this executable, or
/// `None` when it is missing, edited, or runs another one. Reads only.
fn owned_extension_scope(installation: &Installation) -> Result<Option<ExtensionScope>, String> {
    let target = &installation.target;
    let root = extension_root(installation)?;
    preflight_targets(root, &[target]).map_err(|error| error.to_string())?;
    preflight_file_targets(&[target]).map_err(|error| error.to_string())?;
    let Some(existing) = read_if_exists(target).map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    let scope = if installation.global {
        ExtensionScope::Global
    } else {
        ExtensionScope::Project
    };
    let identity = identify(&existing, &installation.binary, scope)?;
    Ok((identity == Identity::Owned).then_some(scope))
}

/// Every check the extension step makes, without writing. `None` leaves the
/// extension alone.
pub(super) fn plan_extension(
    installation: &Installation,
) -> Result<Option<pi::ExtensionPlan>, String> {
    let Some(scope) = owned_extension_scope(installation)? else {
        return Ok(None);
    };
    let target = &installation.target;
    let binary = installation
        .binary
        .to_str()
        .ok_or("Pi executable path is not UTF-8")?;
    let backup = target.with_file_name("lgtm.ts.bak");
    preflight_file_targets(&[&backup]).map_err(|error| error.to_string())?;
    pi::plan(target, &backup, binary, scope)
        .map(Some)
        .map_err(|error| error.to_string())
}

pub(super) fn refresh_one(installation: &Installation) -> Result<usize, String> {
    let Some(plan) = plan_extension(installation)? else {
        return Ok(0);
    };
    let mut writes = 0;
    if let Some(bytes) = plan.backup_contents {
        let staged =
            stage_private_write(&plan.backup, &bytes).map_err(|error| error.to_string())?;
        commit_write(staged).map_err(|error| error.to_string())?;
        writes += 1;
    }
    if let Some(bytes) = plan.target_contents {
        let staged = stage_write(&plan.target, &bytes).map_err(|error| error.to_string())?;
        commit_write(staged).map_err(|error| error.to_string())?;
        writes += 1;
    }
    Ok(writes)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::init::antigravity::plan_manifest;
    use crate::init::fs::Mode;
    use crate::init::runner::{PlannedWrite, labels, select_changes, stage_and_register};

    const BINARY: &str = "/opt/lgtm/bin/lgtm";

    fn tracks_bridge(home: &Path, target: &Path) -> bool {
        let installation =
            extension_installation(home, target, BINARY, ExtensionScope::Global).expect("record");
        let guidance = recorded_guidance(home, &installation).expect("recorded guidance");
        guidance.contains(&home.join(".gemini/config/rules.json"))
    }

    #[test]
    fn only_global_init_tracks_the_bridge_and_later_registration_and_refresh_keep_it() {
        let home = std::env::temp_dir().join(format!("lgtm-bridge-{}", std::process::id()));
        fs::create_dir_all(home.join(".pi/agent/extensions")).expect("extension directory");
        let home = fs::canonicalize(home).expect("resolved home");
        let target = home.join(".pi/agent/extensions/lgtm.ts");
        fs::write(&target, "// owner extension").expect("extension");
        let register = || register(&home, &target, BINARY, ExtensionScope::Global);

        register().expect("first registration");
        let session_start_enrolled = tracks_bridge(&home, &target);
        prepare_global_registration(&home, BINARY)
            .and_then(PreparedRegistration::persist)
            .expect("global init");
        let init_enrolled = tracks_bridge(&home, &target);
        register().expect("second registration");
        let registration_kept = tracks_bridge(&home, &target);

        let probe = extension_installation(&home, &target, BINARY, ExtensionScope::Global)
            .expect("identity");
        let path = record_path(&home, &probe);
        let mut installation = read_installation(&path).expect("record");
        refresh_managed(&mut installation, &home, AbsentPiSettings::Keep).expect("refresh");
        persist(&home, installation).expect("persist");
        let refresh_kept = tracks_bridge(&home, &target);
        let recreated = home.join(".gemini").exists();
        fs::write(&path, "{").expect("corrupt record");
        let corrupt = register();
        fs::remove_dir_all(&home).expect("cleanup");

        assert!(!session_start_enrolled);
        assert!(init_enrolled && registration_kept && refresh_kept);
        assert!(!recreated, "refresh must not create a missing manifest");
        assert!(matches!(corrupt, Err(InitError::UnwritableTarget { .. })));
    }

    /// Publish `writes` with a record that passed its checks, but whose path a
    /// directory then takes; then clear the path and run the same init again.
    fn assert_late_failure_is_disclosed_and_retried(
        root: &Path,
        writes: impl Fn() -> Vec<PlannedWrite>,
        prepare: impl Fn() -> PreparedRegistration,
    ) {
        let changes = select_changes(root, writes()).expect("changes");
        let files = labels(&changes);
        assert!(!files.is_empty());
        let prepared = prepare();
        let record = record_path(&prepared.home, &prepared.installation);
        assert!(!record.exists(), "preparing must not write");
        fs::create_dir_all(&record).expect("obstacle");

        let error = stage_and_register(changes, prepared).expect_err("late failure");

        let message = error.to_string();
        let InitError::RegistrationIncomplete { cause, files: kept } = error else {
            panic!("{message}");
        };
        assert_eq!(kept, files.join(", "));
        assert!(cause.contains(&record.display().to_string()), "{cause}");
        assert!(cause.contains("not a regular file"), "{cause}");
        assert!(message.contains("rerun") && message.contains("lgtm init"));
        let retried = select_changes(root, writes()).expect("no rollback");
        assert_eq!(labels(&retried), Vec::<String>::new(), "bytes were kept");

        fs::remove_dir(&record).expect("clear the obstacle");
        let written = stage_and_register(retried, prepare()).expect("retry");
        assert_eq!(written, Vec::<String>::new());
        read_installation(&record).expect("readable record");
        let after = select_changes(root, writes()).expect("unchanged files");
        assert_eq!(labels(&after), Vec::<String>::new());
    }

    #[test]
    fn a_late_global_registration_failure_keeps_the_installed_files() {
        let project = Project::new("late-global");
        let home = project.0.as_path();
        let writes = || {
            let extension = home.join(".pi/agent/extensions/lgtm.ts");
            let backup = extension.with_file_name("lgtm.ts.bak");
            let pi = pi::plan(&extension, &backup, BINARY, ExtensionScope::Global);
            let bridge = BridgeScope::Global.target(home);
            let existing = read_if_exists(&bridge).expect("readable bridge");
            let plan = plan_manifest(home, BridgeScope::Global, existing.as_deref());
            let codex = home.join(".codex/AGENTS.md");
            let agents = crate::init::global::render_agents(&codex).expect("Codex entry");
            [
                (extension, pi.expect("extension").target_contents),
                (bridge, plan.expect("bridge").bytes),
                (codex, agents),
            ]
            .into_iter()
            .map(|(path, bytes)| PlannedWrite::new(home, path, bytes, Mode::Project))
            .collect()
        };
        assert_late_failure_is_disclosed_and_retried(home, writes, || {
            prepare_global_registration(home, BINARY).expect("prepared")
        });
    }

    #[test]
    fn a_late_project_registration_failure_keeps_the_installed_files() {
        let (project, home) = (Project::new("late-project"), Project::new("late-home"));
        let root = project.0.as_path();
        let writes = || {
            let scope = BridgeScope::WorkspaceWithEntry;
            let bridge = scope.target(root);
            let existing = read_if_exists(&bridge).expect("readable bridge");
            let plan = plan_manifest(root, scope, existing.as_deref()).expect("bridge");
            let config = root.join(".lgtm/config.json");
            [(bridge, plan.bytes), (config, Some(b"{}\n".to_vec()))]
                .into_iter()
                .map(|(path, bytes)| PlannedWrite::new(root, path, bytes, Mode::Project))
                .collect()
        };
        assert_late_failure_is_disclosed_and_retried(root, writes, || {
            let agent = crate::init::InitAgent::ProjectDefault;
            prepare_registration_at(&home.0, root, agent, RegistrationScope::Full)
                .expect("prepared")
        });
    }

    #[test]
    fn a_global_record_needs_its_extension_to_be_a_present_regular_file() {
        let home = Project::new("late-target");
        let home = home.0.as_path();
        let target = home.join(".pi/agent/extensions/lgtm.ts");
        let persist = || {
            prepare_global_registration(home, BINARY)
                .expect("prepared")
                .persist()
        };
        assert!(matches!(persist(), Err(InitError::Read { .. })), "absent");
        fs::create_dir_all(&target).expect("directory");
        assert!(matches!(persist(), Err(InitError::UnwritableTarget { .. })));
        assert!(!home.join(".local").exists(), "nothing is recorded");
        fs::remove_dir(&target).expect("remove directory");
        fs::write(&target, "// owner extension").expect("owner extension");
        persist().expect("an owner's extension counts");
    }

    struct Project(PathBuf);

    impl Project {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("lgtm-registration-{}-{name}", std::process::id()));
            fs::create_dir_all(&path).expect("project");
            Self(fs::canonicalize(path).expect("resolved project"))
        }

        fn prepare(
            &self,
            agent: crate::init::InitAgent,
            scope: RegistrationScope,
        ) -> Result<PreparedRegistration, InitError> {
            prepare_registration_at(&self.0, &self.0, agent, scope)
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn records_use_the_documented_identity_and_guidance() {
        use crate::init::InitAgent::{Antigravity, ProjectDefault};
        use RegistrationScope::{ForeignPiExtension, Full, RulesOnly};
        let project = Project::new("identity");
        for (agent, scope, adapter, target, rules_only, guidance) in [
            (
                ProjectDefault,
                Full,
                "pi",
                ".pi/extensions/lgtm.ts",
                false,
                36,
            ),
            (ProjectDefault, RulesOnly, "pi", "AGENTS.md", true, 36),
            (
                ProjectDefault,
                ForeignPiExtension,
                "claude",
                ".claude/settings.json",
                false,
                36,
            ),
            (
                Antigravity,
                Full,
                "antigravity",
                ".agents/rules.json",
                false,
                35,
            ),
            (
                Antigravity,
                RulesOnly,
                "antigravity",
                ".agents/rules.json",
                true,
                35,
            ),
        ] {
            let prepared = project.prepare(agent, scope).expect("prepared");
            let installation = prepared.installation;
            let managed = installation.managed.expect("managed");
            assert_eq!(installation.target, project.0.join(target));
            assert_eq!(managed.agent, adapter, "{agent:?} {scope:?}");
            assert_eq!(managed.rules_only, rules_only, "{agent:?} {scope:?}");
            assert_eq!(managed.guidance.len(), guidance, "{agent:?} {scope:?}");
            assert!(
                managed
                    .guidance
                    .contains(&project.0.join(".agents/rules.json"))
            );
        }
        assert!(
            !project.0.join(".local").exists(),
            "preparing must not write"
        );
    }

    #[test]
    fn a_narrower_init_keeps_the_default_guidance_but_never_adds_it() {
        use crate::init::InitAgent::{Claude, Pi, ProjectDefault};
        use RegistrationScope::{ForeignPiExtension, Full, RulesOnly};
        for (narrow, narrow_scope, default_scope) in [
            (Pi, Full, Full),
            (Pi, RulesOnly, RulesOnly),
            (Claude, Full, ForeignPiExtension),
        ] {
            let project = Project::new(&format!("narrow-{narrow:?}-{narrow_scope:?}"));
            let tracks_bridge = || {
                let prepared = project.prepare(narrow, narrow_scope).expect("prepared");
                let guidance = prepared
                    .installation
                    .managed
                    .clone()
                    .expect("managed")
                    .guidance;
                prepared.persist().expect("persist");
                guidance.contains(&project.0.join(".agents/rules.json"))
            };
            assert!(!tracks_bridge(), "{narrow:?}");
            let default = project.prepare(ProjectDefault, default_scope);
            default.expect("prepared").persist().expect("persist");
            assert!(tracks_bridge(), "{narrow:?}");
        }
    }

    #[test]
    fn a_corrupt_or_mismatched_record_is_rejected_and_kept() {
        let project = Project::new("corrupt");
        let agent = crate::init::InitAgent::ProjectDefault;
        let prepare = || project.prepare(agent, RegistrationScope::Full);
        let prepared = prepare().expect("prepared");
        let path = record_path(&project.0, &prepared.installation);
        let mut other = prepared.installation.clone();
        other.target = project.0.join("elsewhere.ts");
        prepared.persist().expect("persist");
        for contents in [
            "{".to_string(),
            serde_json::to_string(&other).expect("JSON"),
        ] {
            fs::write(&path, &contents).expect("record");
            assert!(matches!(
                prepare().map(|_| ()),
                Err(InitError::UnwritableTarget { .. })
            ));
            assert_eq!(fs::read_to_string(&path).expect("record"), contents);
        }
    }

    #[test]
    fn a_record_the_reader_could_not_load_back_is_refused_before_it_is_written() {
        let project = Project::new("oversized");
        let agent = crate::init::InitAgent::Antigravity;
        let prepared = project.prepare(agent, RegistrationScope::Full);
        let mut installation = prepared.expect("prepared").installation;
        check_serialized_record(&project.0, &installation).expect("ordinary record");
        let managed = installation.managed.as_mut().expect("managed");
        let long = "x".repeat(crate::init::MAX_READ_BYTES as usize);
        managed.guidance.push(project.0.join(long));
        let refused = check_serialized_record(&project.0, &installation);
        assert!(matches!(refused, Err(InitError::FileTooLarge { .. })));
    }

    const BRIDGE: &str = ".agents/rules.json";
    const STALE_HOOKS: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Stale","hooks":[{"type":"command","command":"lgtm hook pre-tool-use"}]}]}}"#;

    /// A project whose managed files are all out of date.
    fn stale_project(name: &str) -> Project {
        let project = Project::new(name);
        for (file, contents) in [
            (".lgtm/config.json", "{}"),
            (".claude/settings.json", STALE_HOOKS),
            (".claude/rules/rust.md", "stale"),
            (".pi/extensions/lgtm.ts", "// owner extension"),
            (BRIDGE, r#"{"owner":1}"#),
            (
                "AGENTS.md",
                "# Owner\n<!-- lgtm-pi-guidance:start -->\nstale\n<!-- lgtm-pi-guidance:end -->\n",
            ),
        ] {
            project.write(file, contents);
        }
        project
    }

    impl Project {
        fn write(&self, file: &str, contents: &str) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().expect("parent")).expect("directory");
            fs::write(path, contents).expect("file");
        }

        fn read(&self, file: &str) -> Option<String> {
            fs::read_to_string(self.0.join(file)).ok()
        }

        fn refresh(&self, installation: &mut Installation) -> Result<Option<usize>, String> {
            refresh_managed(installation, &self.0, AbsentPiSettings::Keep)
        }
    }

    #[test]
    fn refresh_maintains_exactly_the_recorded_selection() {
        use crate::init::InitAgent::{Antigravity, Claude, Pi, ProjectDefault};
        use RegistrationScope::{ForeignPiExtension, Full, RulesOnly};
        // Which of the hooks, the entry document, and the manifest change.
        for (agent, scope, hooks, entry, bridge) in [
            (ProjectDefault, Full, true, true, true),
            (ProjectDefault, RulesOnly, false, true, true),
            (ProjectDefault, ForeignPiExtension, true, true, true),
            (Antigravity, Full, false, false, true),
            (Antigravity, RulesOnly, false, false, true),
            (Claude, Full, true, false, false),
            (Claude, RulesOnly, false, false, false),
            (Pi, Full, false, true, false),
            (Pi, RulesOnly, false, true, false),
        ] {
            let case = format!("{agent:?}-{scope:?}");
            let project = stale_project(&case);
            let files = [".claude/settings.json", "AGENTS.md", BRIDGE];
            let before = files.map(|file| project.read(file));
            let mut installation = project
                .prepare(agent, scope)
                .expect("prepared")
                .installation;
            let guidance = installation.managed.clone().expect("managed").guidance;

            project.refresh(&mut installation).expect("refresh");

            let after = files.map(|file| project.read(file));
            let changed: Vec<bool> = before.iter().zip(&after).map(|(a, b)| a != b).collect();
            assert_eq!(changed, [hooks, entry, bridge], "{case}");
            assert_ne!(
                project.read(".claude/rules/rust.md").as_deref(),
                Some("stale")
            );
            let extension = project.read(".pi/extensions/lgtm.ts");
            assert_eq!(extension.as_deref(), Some("// owner extension"), "{case}");
            assert!(!project.0.join(".pi/settings.json").exists(), "{case}");
            let kept = installation.managed.as_ref().expect("managed");
            assert_eq!(kept.guidance, guidance, "{case}: scope must survive");
            assert_eq!(project.refresh(&mut installation), Ok(Some(0)), "{case}");
        }
    }

    #[test]
    fn deleted_manifest_and_entry_block_stay_deleted() {
        let agent = crate::init::InitAgent::ProjectDefault;
        let project = stale_project("opt-out");
        let mut installation = project
            .prepare(agent, RegistrationScope::Full)
            .expect("prepared")
            .installation;
        project.write("AGENTS.md", "# Owner only\n");
        project.refresh(&mut installation).expect("refresh");
        assert_eq!(project.read("AGENTS.md").as_deref(), Some("# Owner only\n"));
        let manifest = project.read(BRIDGE).expect("manifest");
        assert!(
            !manifest.contains("standards.md"),
            "the only entry copy must load"
        );

        fs::remove_file(project.0.join(BRIDGE)).expect("delete manifest");
        for _ in 0..2 {
            assert_eq!(project.refresh(&mut installation), Ok(Some(0)));
        }
        assert!(!project.0.join(BRIDGE).exists());
    }

    #[test]
    fn an_unusable_manifest_or_entry_marker_stops_the_whole_project_batch() {
        let oversized = " ".repeat(crate::init::MAX_READ_BYTES as usize + 1);
        let orphan = "<!-- lgtm-pi-guidance:start -->\n";
        for (name, file, contents) in [
            ("malformed", BRIDGE, "{"),
            ("oversized", BRIDGE, oversized.as_str()),
            ("orphan", "AGENTS.md", orphan),
        ] {
            for agent in [
                crate::init::InitAgent::ProjectDefault,
                crate::init::InitAgent::Antigravity,
            ] {
                let project = stale_project(&format!("{name}-{agent:?}"));
                project.write(file, contents);
                let mut installation = project
                    .prepare(agent, RegistrationScope::Full)
                    .expect("prepared")
                    .installation;
                project.refresh(&mut installation).expect_err(name);
                assert_eq!(
                    project.read(".claude/rules/rust.md").as_deref(),
                    Some("stale")
                );
                let hooks = project.read(".claude/settings.json");
                assert_eq!(hooks.as_deref(), Some(STALE_HOOKS));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_manifest_stops_the_batch_and_a_refreshed_one_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let agent = crate::init::InitAgent::ProjectDefault;
        let project = stale_project("linked");
        let bridge = project.0.join(BRIDGE);
        let mut installation = project
            .prepare(agent, RegistrationScope::Full)
            .expect("prepared")
            .installation;
        fs::rename(&bridge, project.0.join("owner.json")).expect("move manifest");
        std::os::unix::fs::symlink(project.0.join("owner.json"), &bridge).expect("link");
        project
            .refresh(&mut installation)
            .expect_err("linked manifest");
        assert_eq!(
            project.read(".claude/rules/rust.md").as_deref(),
            Some("stale")
        );
        assert_eq!(
            project.read("owner.json").as_deref(),
            Some(r#"{"owner":1}"#)
        );

        fs::remove_file(&bridge).expect("unlink");
        project.write(BRIDGE, "{}");
        fs::set_permissions(&bridge, fs::Permissions::from_mode(0o644)).expect("mode");
        project.refresh(&mut installation).expect("refresh");
        let mode = fs::metadata(&bridge)
            .expect("metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o644);
    }

    #[test]
    fn a_record_whose_target_or_adapter_does_not_match_is_not_refreshed() {
        let project = stale_project("mismatch");
        let agent = crate::init::InitAgent::ProjectDefault;
        let valid = project
            .prepare(agent, RegistrationScope::Full)
            .expect("prepared")
            .installation;
        let edits: [fn(&mut Installation); 4] = [
            |record| record.target.set_file_name("other.ts"),
            |record| record.global = true,
            |record| record.managed.as_mut().expect("managed").rules_only = true,
            |record| record.managed.as_mut().expect("managed").agent = "codex".to_string(),
        ];
        for (index, edit) in edits.into_iter().enumerate() {
            let mut installation = valid.clone();
            edit(&mut installation);
            project
                .refresh(&mut installation)
                .expect_err("mismatched record");
            let rule = project.read(".claude/rules/rust.md");
            assert_eq!(rule.as_deref(), Some("stale"), "edit {index}");
        }
    }

    #[test]
    fn global_init_rejects_a_corrupt_or_mismatched_record_before_any_write() {
        let home = Project::new("global-precheck");
        let run = || crate::init::run_global(&home.0, false);
        run().expect("first global init");
        run().expect("a valid record is accepted");
        let registry = registry(&home.0);
        let entry = fs::read_dir(registry).expect("registry").next();
        let path = entry.expect("record").expect("entry").path();
        let mut other = read_installation(&path).expect("record");
        other.managed.as_mut().expect("managed").root = home.0.join("elsewhere");
        for contents in [
            "{".to_string(),
            serde_json::to_string(&other).expect("JSON"),
        ] {
            fs::write(&path, &contents).expect("record");
            home.write(".claude/rules/rust.md", "stale");
            home.write(".gemini/config/rules.json", "{}");
            assert!(matches!(run(), Err(InitError::UnwritableTarget { .. })));
            assert_eq!(home.read(".claude/rules/rust.md").as_deref(), Some("stale"));
            assert_eq!(
                home.read(".gemini/config/rules.json").as_deref(),
                Some("{}")
            );
            let backups = fs::read_dir(home.0.join(".claude/rules"))
                .expect("rules")
                .filter(|entry| {
                    let name = entry.as_ref().expect("entry").file_name();
                    name.to_string_lossy().ends_with(".bak")
                })
                .count();
            assert_eq!(backups, 0);
            assert_eq!(fs::read_to_string(&path).expect("record"), contents);
        }
    }
}
