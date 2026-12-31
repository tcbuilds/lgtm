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
use super::{InitError, current_project, read_if_exists};

pub(super) use record::{Installation, check_record, persist, read_installation, record_path};
use record::{
    MAX_INSTALLATIONS, ManagedInstallation, REFRESH_BUDGET, registry, registry_full_reason,
    registry_timeout_reason,
};

/// Counts reported in the refresh summary.
#[derive(Default)]
pub(super) struct Tally {
    refreshed: usize,
    preserved: usize,
    stale: usize,
    file_writes: usize,
}

impl Tally {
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

/// Register a global init, the only caller that starts tracking the personal
/// Antigravity manifest.
pub(super) fn register_global(home: &Path, target: &Path, binary: &str) -> Result<(), InitError> {
    let mut installation = extension_installation(home, target, binary, ExtensionScope::Global)?;
    if let Some(managed) = installation.managed.as_mut() {
        let bridge = BridgeScope::Global.target(&managed.root);
        managed.guidance.push(bridge);
    }
    persist(home, installation)
}

/// The guidance recorded for this same installation, if it is registered.
fn recorded_guidance(home: &Path, installation: &Installation) -> Result<Vec<PathBuf>, InitError> {
    check_record(home, installation)?;
    let path = record_path(home, installation);
    if read_if_exists(&path)?.is_none() {
        return Ok(Vec::new());
    }
    let recorded = read_installation(&path).map_err(|reason| InitError::UnwritableTarget {
        path: path.clone(),
        reason,
    })?;
    if !is_same_installation(&recorded, installation) {
        return Err(InitError::UnwritableTarget {
            path,
            reason:
                "the registration describes a different installation; move it aside, then retry"
                    .to_string(),
        });
    }
    Ok(recorded
        .managed
        .map(|managed| managed.guidance)
        .unwrap_or_default())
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
    let (bridge, retained) = if installation.global {
        let bridge = BridgeScope::Global.target(&managed.root);
        (bridge.clone(), vec![bridge])
    } else {
        (
            BridgeScope::WorkspaceWithEntry.target(&managed.root),
            super::rules::target_paths(&managed.root, super::InitAgent::ProjectDefault),
        )
    };
    let can_be_combined = matches!(managed.agent.as_str(), "pi" | "claude");
    if !can_be_combined || !previous.contains(&bridge) {
        return;
    }
    for path in retained {
        if !managed.guidance.contains(&path) {
            managed.guidance.push(path);
        }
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

/// A project record that passed every check `persist` makes.
pub(super) struct PreparedRegistration {
    home: PathBuf,
    installation: Installation,
}

impl PreparedRegistration {
    pub(super) fn persist(self) -> Result<(), InitError> {
        persist(&self.home, self.installation)
    }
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
    let mut tally = Tally::default();
    let current = current_project::refresh(cwd, &global_root, home, binary, &mut tally);
    let others = refresh_others(home, &global_root, binary, current.target.as_deref(), tally);
    Ok((current.report, others))
}

fn refresh_others(
    home: &Path,
    global_root: &Path,
    binary: &Path,
    current: Option<&Path>,
    mut tally: Tally,
) -> Result<String, String> {
    let global_target = global_root.join(".pi/agent/extensions/lgtm.ts");
    if !refresh_registry(home, binary, &global_target, current, &mut tally)? {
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
    } = tally;
    Ok(format!(
        "LGTM installations: {refreshed} refreshed, {preserved} unchanged or preserved, {stale} stale registrations skipped (missing project root; records kept for manual cleanup); {file_writes} managed file writes. Reload running agent sessions. Run lgtm refresh inside an existing Pi project to adopt it; register other untracked installations once with the appropriate lgtm init command."
    ))
}

/// Refresh every registration except the current project's Pi installation,
/// and report whether the global extension is registered.
fn refresh_registry(
    home: &Path,
    binary: &Path,
    global_target: &Path,
    current: Option<&Path>,
    tally: &mut Tally,
) -> Result<bool, String> {
    let directory = registry(home);
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => Some(entries),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("read Pi installation registry ({error})")),
    };
    let deadline = Instant::now() + REFRESH_BUDGET;
    let mut global_registered = false;
    for (index, entry) in entries.into_iter().flatten().enumerate() {
        if index >= MAX_INSTALLATIONS {
            return Err(registry_full_reason(&directory));
        }
        if Instant::now() >= deadline {
            return Err(registry_timeout_reason(&directory, "refresh"));
        }
        let path = entry
            .map_err(|error| format!("read Pi installation entry ({error})"))?
            .path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let installation = read_installation(&path)?;
        global_registered |= installation.target == global_target;
        if current == Some(installation.target.as_path()) && is_pi_extension(&installation) {
            continue;
        }
        refresh_record(installation, home, binary, tally)?;
    }
    Ok(global_registered)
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
    if std::fs::canonicalize(&installation.binary).ok().as_deref() != Some(binary) {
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
    let Some(managed) = installation.managed.as_mut() else {
        return Ok(Some(0));
    };
    let agent = match managed.agent.as_str() {
        "claude" => super::InitAgent::Claude,
        "codex" => super::InitAgent::Codex,
        "pi" => super::InitAgent::Pi,
        "antigravity" => super::InitAgent::Antigravity,
        _ => return Err("registered adapter is unsupported".to_string()),
    };
    if !managed.root.is_absolute() || !installation.target.starts_with(&managed.root) {
        return Err("registered installation root is invalid".to_string());
    }
    let metadata = match std::fs::symlink_metadata(&managed.root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("inspect registered installation root ({error})")),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("registered installation root is not a regular directory".to_string());
    }
    if !installation.global
        && !managed.rules_only
        && !managed.root.join(".lgtm/config.json").is_file()
    {
        return Ok(Some(0));
    }
    let count = super::managed_refresh::refresh(&super::managed_refresh::Request {
        root: &managed.root,
        agent,
        is_global: installation.global,
        rules_only: managed.rules_only,
        known_guidance: &managed.guidance,
        codex_digest: managed.codex_digest.as_deref(),
        home,
        absent_pi_settings,
    })
    .map_err(|error| {
        format!(
            "refresh managed files in {} ({error})",
            managed.root.display()
        )
    })?;
    let guidance =
        super::managed_refresh::guidance_paths(&managed.root, agent, installation.global);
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

/// Every check the extension step makes, without writing. `None` leaves the
/// extension alone.
pub(super) fn plan_extension(
    installation: &Installation,
) -> Result<Option<pi::ExtensionPlan>, String> {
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
    if identify(&existing, &installation.binary, scope)? != Identity::Owned {
        return Ok(None);
    }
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
        register_global(&home, &target, BINARY).expect("global init");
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
}
