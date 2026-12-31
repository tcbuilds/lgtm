//! Refresh installed managed output without rerunning repository detection.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::antigravity::{BridgeScope, PlannedManifest, plan_manifest};
use super::config::SettingsOwner;
use super::fs::{
    BatchWrite, Commit, Mode, commit_batch, commit_write, create_dir_all, preflight_file_targets,
    preflight_targets,
};
use super::pi_installations::ManagedInstallation;
use super::{
    InitAgent, InitError, check_output_size, codex, config, global, pi_config, read_if_exists,
    rules, settings,
};

pub(super) fn guidance_paths(root: &Path, agent: InitAgent, is_global: bool) -> Vec<PathBuf> {
    let mut paths = rules::target_paths(root, if is_global { InitAgent::Claude } else { agent });
    if is_global {
        paths.push(root.join(".codex/AGENTS.md"));
        paths.push(root.join(".pi/agent/AGENTS.md"));
    }
    paths
}

/// What refresh does with a Pi settings file that does not exist.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AbsentPiSettings {
    /// Its absence may be deliberate.
    Keep,
    /// The confirmed current project gets the managed defaults.
    Create,
}

/// One registered or adopted installation to refresh.
pub(super) struct Request<'a> {
    pub(super) root: &'a Path,
    /// Whose hooks, settings, and extension LGTM manages here.
    pub(super) agent: InitAgent,
    /// Which guidance is installed; wider than `agent` for a default init.
    pub(super) guidance: InitAgent,
    pub(super) is_global: bool,
    pub(super) rules_only: bool,
    pub(super) known_guidance: &'a [PathBuf],
    pub(super) codex_digest: Option<&'a str>,
    pub(super) home: &'a Path,
    /// `None` leaves the Pi settings alone: LGTM does not own the extension
    /// they configure.
    pub(super) pi_settings: Option<AbsentPiSettings>,
}

pub(super) fn refresh(request: &Request<'_>) -> Result<usize, InitError> {
    let &Request {
        root,
        agent,
        guidance,
        is_global,
        rules_only,
        known_guidance,
        codex_digest,
        home,
        pi_settings,
    } = request;
    let mut writes = Vec::new();
    let guidance = if is_global {
        InitAgent::Claude
    } else {
        guidance
    };
    plan_guidance(root, guidance, known_guidance, &mut writes)?;
    if agent == InitAgent::Codex && !is_global {
        plan_codex_guidance(root, codex_digest, &mut writes)?;
    }
    if is_global {
        plan_global_guidance(root, known_guidance, &mut writes)?;
        plan_global_bridge(root, home, known_guidance, &mut writes)?;
    }
    if !rules_only {
        if guidance.includes_claude_hooks() {
            plan_claude_hooks(&root.join(".claude/settings.json"), &mut writes)?;
        }
        if is_global || agent == InitAgent::Codex {
            plan_codex_hooks(&root.join(".codex/hooks.json"), &mut writes)?;
        }
        if !is_global && agent == InitAgent::Codex {
            plan_execpolicy(root, &mut writes)?;
        }
        match pi_settings {
            Some(_) if is_global => {
                plan_global_pi_settings(root, known_guidance, &mut writes)?;
            }
            Some(absent) => plan_pi_settings(root, home, absent, &mut writes)?,
            None => {}
        }
    }
    write_batch(root, writes)
}

fn plan_global_guidance(
    root: &Path,
    known: &[PathBuf],
    writes: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<(), InitError> {
    let pi_agents = root.join(".pi/agent/AGENTS.md");
    for target in [root.join(".codex/AGENTS.md"), pi_agents.clone()] {
        let existing = read_if_exists(&target)?;
        let owned = existing
            .as_ref()
            .is_some_and(|text| text.contains("<!-- lgtm-global-guidance:start -->"));
        // Older registrations predate Pi guidance. Add it once, then respect removal.
        let first_pi_migration = target == pi_agents && !known.contains(&target);
        if (owned || first_pi_migration)
            && let Some(bytes) = global::render_agents(&target)?
        {
            writes.push((target, bytes));
        }
    }
    Ok(())
}

/// Refresh a tracked personal Antigravity manifest that still exists. Deleting
/// it is an opt-out, and one LGTM never enrolled belongs to its owner.
fn plan_global_bridge(
    root: &Path,
    home: &Path,
    known: &[PathBuf],
    writes: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<(), InitError> {
    let plan = plan_tracked_global_manifest(root, home, known)?;
    if let Some(bytes) = plan.and_then(|plan| plan.bytes) {
        writes.push((BridgeScope::Global.target(root), bytes));
    }
    Ok(())
}

fn plan_tracked_global_manifest(
    root: &Path,
    home: &Path,
    known: &[PathBuf],
) -> Result<Option<PlannedManifest>, InitError> {
    let target = BridgeScope::Global.target(root);
    if !known.contains(&target) {
        return Ok(None);
    }
    preflight_targets(root, &[&target])?;
    preflight_file_targets(&[&target])?;
    let Some(existing) = read_if_exists(&target)? else {
        return Ok(None);
    };
    // Entries may spell HOME as the owner does; the registry stores it resolved.
    let is_home = std::fs::canonicalize(home).is_ok_and(|resolved| resolved == root);
    let spelled_root = if is_home { home } else { root };
    plan_manifest(spelled_root, BridgeScope::Global, Some(&existing)).map(Some)
}

/// The conflicts in the tracked Antigravity manifest of one installation, read
/// without changing it. `guidance` is the selection [`refresh`] was given.
pub(super) fn bridge_warnings(
    managed: &ManagedInstallation,
    guidance: InitAgent,
    is_global: bool,
    home: &Path,
) -> Result<Vec<String>, InitError> {
    let (root, known) = (&managed.root, &managed.guidance);
    if is_global {
        let plan = plan_tracked_global_manifest(root, home, known)?;
        return Ok(plan.map(|plan| plan.warnings).unwrap_or_default());
    }
    rules::tracked_bridge_warnings(root, guidance, known)
}

fn plan_guidance(
    root: &Path,
    agent: InitAgent,
    known: &[PathBuf],
    writes: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<(), InitError> {
    for write in rules::plan_refresh(root, agent, known)? {
        let existing = read_if_exists(&write.path)?;
        if write.path.starts_with(root.join(".claude/rules"))
            && !root.join(".claude/rules").is_dir()
        {
            continue;
        }
        if existing.is_none() && (known.is_empty() || known.contains(&write.path)) {
            continue;
        }
        if let Some(backup) = write.backup {
            writes.push((backup.path, backup.contents));
        }
        writes.push((write.path, write.contents));
    }
    Ok(())
}

fn plan_codex_guidance(
    root: &Path,
    expected_digest: Option<&str>,
    writes: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<(), InitError> {
    let target = root.join("AGENTS.md");
    if writes.iter().any(|(path, _)| path == &target) {
        return Ok(());
    }
    if let Some(existing) = read_if_exists(&target)? {
        let digest = format!("{:x}", Sha256::digest(existing.as_bytes()));
        let desired = rules::agents_document();
        if expected_digest == Some(digest.as_str()) && existing != desired {
            writes.push((target, desired.into_bytes()));
        }
    }
    Ok(())
}

fn plan_claude_hooks(path: &Path, writes: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<(), InitError> {
    let rendered = config::plan_open_settings(path, SettingsOwner::Claude, |existing, _| {
        let Some(original) = config::validate_claude_settings(path, existing)? else {
            return Ok(None);
        };
        let updated = settings::refresh_existing_hooks(&original);
        if updated == original {
            return Ok(None);
        }
        render_json(path, updated).map(Some)
    })?;
    if let Some(bytes) = rendered {
        writes.push((path.to_path_buf(), bytes));
    }
    Ok(())
}

fn plan_codex_hooks(path: &Path, writes: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<(), InitError> {
    let Some(original) = config::validate_settings(path)? else {
        return Ok(());
    };
    let updated = codex::refresh_existing_hooks(&original);
    if updated != original {
        writes.push((path.to_path_buf(), render_json(path, updated)?));
    }
    Ok(())
}

fn render_json(path: &Path, value: Map<String, Value>) -> Result<Vec<u8>, InitError> {
    serde_json::to_vec_pretty(&Value::Object(value)).map_err(|error| InitError::UnwritableTarget {
        path: path.to_path_buf(),
        reason: format!("serialize refreshed settings ({error})"),
    })
}

fn plan_execpolicy(root: &Path, writes: &mut Vec<(PathBuf, Vec<u8>)>) -> Result<(), InitError> {
    let source = root.join(".lgtm/execpolicy.json");
    let target = root.join(".codex/rules/lgtm.rules");
    let (rendered, _) = codex::render_execpolicy(&source, "", &target)?;
    if let Some(bytes) = rendered {
        writes.push((target, bytes));
    }
    Ok(())
}

fn plan_global_pi_settings(
    root: &Path,
    known: &[PathBuf],
    writes: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<(), InitError> {
    let path = root.join(".pi/agent/settings.json");
    let first_migration = !known.contains(&root.join(".pi/agent/AGENTS.md"));
    if (path.exists() || first_migration)
        && let Some(bytes) = pi_config::plan_codemode_settings(&path)?
    {
        writes.push((path, bytes));
    }
    Ok(())
}

fn plan_pi_settings(
    root: &Path,
    home: &Path,
    absent: AbsentPiSettings,
    writes: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<(), InitError> {
    let settings = root.join(".pi/settings.json");
    let lsp = root.join(".pi/pi-lsp.json");
    let create = absent == AbsentPiSettings::Create;
    // A linked file reads as absent, so it must be refused before creating one.
    if create {
        preflight_targets(root, &[&settings, &lsp])?;
        preflight_file_targets(&[&settings, &lsp])?;
    }
    if (create || read_if_exists(&settings)?.is_some())
        && let Some(bytes) = pi_config::plan_settings(&settings, root, Some(home))?
    {
        writes.push((settings, bytes));
    }
    if (create || read_if_exists(&lsp)?.is_some())
        && let Some(bytes) = pi_config::plan_lsp(&lsp)?
    {
        writes.push((lsp, bytes));
    }
    Ok(())
}

fn write_batch(root: &Path, writes: Vec<(PathBuf, Vec<u8>)>) -> Result<usize, InitError> {
    write_batch_with(root, writes, &mut commit_write)
}

fn write_batch_with(
    root: &Path,
    writes: Vec<(PathBuf, Vec<u8>)>,
    commit: &mut Commit<'_>,
) -> Result<usize, InitError> {
    let targets: Vec<&Path> = writes.iter().map(|(path, _)| path.as_path()).collect();
    preflight_targets(root, &targets)?;
    preflight_file_targets(&targets)?;
    for (path, bytes) in &writes {
        check_output_size(path, bytes)?;
    }
    let mut staged = Vec::new();
    for (path, bytes) in writes {
        let existing = read_if_exists(&path)?;
        if existing.as_deref().map(str::as_bytes) == Some(bytes.as_slice()) {
            continue;
        }
        if let Some(parent) = path.parent() {
            create_dir_all(parent)?;
        }
        // These are ordinary project files, not owner-only state.
        let mode = if [".pi/settings.json", ".pi/pi-lsp.json", ".agents/rules.json"]
            .iter()
            .any(|relative| path == root.join(relative))
        {
            Mode::Project
        } else {
            Mode::Private
        };
        staged.push(BatchWrite::stage(path, bytes, existing, mode)?);
    }
    commit_batch(staged, commit)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("lgtm-batch-{}-{name}", std::process::id()));
            fs::create_dir_all(&path).expect("scratch directory");
            Self(path)
        }

        /// One replaced file, one created file, then a second replaced file.
        fn writes(&self) -> Vec<(PathBuf, Vec<u8>)> {
            fs::write(self.0.join("first"), "old first").expect("first");
            fs::write(self.0.join("last"), "old last").expect("last");
            ["first", "created", "last"]
                .map(|name| (self.0.join(name), format!("new {name}").into_bytes()))
                .into()
        }

        fn read(&self, name: &str) -> Option<String> {
            fs::read_to_string(self.0.join(name)).ok()
        }

        /// Run the batch, failing the numbered commits, after `before` each one.
        fn run(&self, failing: &[usize], mut before: impl FnMut(usize)) -> InitError {
            let writes = self.writes();
            #[cfg(unix)]
            set_mode(&self.0.join("first"), 0o640);
            let mut call = 0;
            write_batch_with(&self.0, writes, &mut |staged| {
                call += 1;
                before(call);
                if failing.contains(&call) {
                    return Err(InitError::Write {
                        path: staged.final_path.clone(),
                        source: std::io::Error::other("injected"),
                    });
                }
                commit_write(staged)
            })
            .expect_err("batch must fail")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
    }

    /// Refresh a global installation that has one stale managed rule.
    fn refresh_global(scratch: &Scratch, known: &[PathBuf]) -> Result<usize, InitError> {
        let rules = scratch.0.join(".claude/rules");
        fs::create_dir_all(&rules).expect("rules directory");
        fs::write(rules.join("rust.md"), "stale").expect("stale rule");
        refresh(&Request {
            root: &scratch.0,
            agent: InitAgent::Pi,
            guidance: InitAgent::Pi,
            is_global: true,
            rules_only: false,
            known_guidance: known,
            codex_digest: None,
            home: &scratch.0,
            pi_settings: None,
        })
    }

    fn known_guidance(scratch: &Scratch, bridge: Option<PathBuf>) -> Vec<PathBuf> {
        let mut known = guidance_paths(&scratch.0, InitAgent::Pi, true);
        known.extend(bridge);
        known
    }

    const BRIDGE: &str = ".gemini/config/rules.json";

    #[test]
    fn global_refresh_merges_only_a_tracked_manifest_that_still_exists() {
        for (name, tracked, contents, is_merged) in [
            ("tracked", true, Some(r#"{"owner":1}"#), true),
            ("untracked", false, Some(r#"{"owner":1}"#), false),
            ("deleted", true, None, false),
        ] {
            let scratch = Scratch::new(name);
            let bridge = scratch.0.join(BRIDGE);
            if let Some(contents) = contents {
                fs::create_dir_all(scratch.0.join(".gemini/config")).expect("directory");
                fs::write(&bridge, contents).expect("manifest");
            }
            let known = known_guidance(&scratch, tracked.then(|| bridge.clone()));

            refresh_global(&scratch, &known).expect("refresh");

            assert_ne!(
                scratch.read(".claude/rules/rust.md").as_deref(),
                Some("stale")
            );
            let after = scratch.read(BRIDGE);
            if !is_merged {
                assert_eq!(after.as_deref(), contents, "{name}");
                continue;
            }
            let merged: Value = serde_json::from_str(&after.expect("kept")).expect("JSON");
            assert_eq!(merged["owner"], 1);
            assert_eq!(merged["entries"].as_array().map(Vec::len), Some(2));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let metadata = fs::metadata(&bridge).expect("metadata");
                assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
            }
        }
    }

    #[test]
    fn an_unusable_tracked_manifest_stops_every_global_write() {
        let oversized = " ".repeat(crate::init::MAX_READ_BYTES as usize + 1);
        for (name, contents) in [("invalid", "{"), ("oversized", oversized.as_str())] {
            let scratch = Scratch::new(name);
            let bridge = scratch.0.join(BRIDGE);
            fs::create_dir_all(scratch.0.join(".gemini/config")).expect("directory");
            fs::write(&bridge, contents).expect("manifest");
            let known = known_guidance(&scratch, Some(bridge));
            refresh_global(&scratch, &known).expect_err(name);
            assert_eq!(
                scratch.read(".claude/rules/rust.md").as_deref(),
                Some("stale")
            );
            assert_eq!(scratch.read(BRIDGE).as_deref(), Some(contents));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_tracked_manifest_stops_every_global_write() {
        let scratch = Scratch::new("linked");
        let bridge = scratch.0.join(BRIDGE);
        fs::create_dir_all(scratch.0.join(".gemini/config")).expect("directory");
        fs::write(scratch.0.join("owner.json"), "{}").expect("owner file");
        std::os::unix::fs::symlink(scratch.0.join("owner.json"), &bridge).expect("link");
        let known = known_guidance(&scratch, Some(bridge));
        let error = refresh_global(&scratch, &known).expect_err("linked manifest");
        assert!(matches!(error, InitError::SymlinkTarget { .. }), "{error}");
        assert_eq!(
            scratch.read(".claude/rules/rust.md").as_deref(),
            Some("stale")
        );
        assert_eq!(scratch.read("owner.json").as_deref(), Some("{}"));
    }

    #[test]
    fn a_failed_commit_restores_replaced_files_and_removes_created_ones() {
        let scratch = Scratch::new("restore");
        let error = scratch.run(&[3], |_| {});
        assert!(matches!(error, InitError::Write { .. }), "{error}");
        assert_eq!(scratch.read("first").as_deref(), Some("old first"));
        assert_eq!(scratch.read("created"), None);
        assert_eq!(scratch.read("last").as_deref(), Some("old last"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let metadata = fs::metadata(scratch.0.join("first")).expect("metadata");
            assert_eq!(metadata.permissions().mode() & 0o777, 0o640);
        }
        assert_eq!(fs::read_dir(&scratch.0).expect("entries").count(), 2);
    }

    #[test]
    fn a_failed_second_settings_write_restores_the_first() {
        let scratch = Scratch::new("planned");
        let settings = scratch.0.join(".pi/settings.json");
        let lsp = scratch.0.join(".pi/pi-lsp.json");
        fs::create_dir_all(scratch.0.join(".pi")).expect("Pi directory");
        fs::write(&settings, r#"{"theme":"dark"}"#).expect("settings");
        // A flat server map is rewritten whatever servers this machine has.
        let owned = r#"{"owner":{"command":["owner-lsp"],"extensions":[".own"]}}"#;
        fs::write(&lsp, owned).expect("LSP config");
        let mut writes = Vec::new();
        plan_pi_settings(
            &scratch.0,
            &scratch.0,
            AbsentPiSettings::Create,
            &mut writes,
        )
        .expect("plan");
        assert_eq!(writes.len(), 2);
        let mut call = 0;
        write_batch_with(&scratch.0, writes, &mut |staged| {
            call += 1;
            if call == 2 {
                return Err(InitError::Write {
                    path: staged.final_path.clone(),
                    source: std::io::Error::other("injected"),
                });
            }
            commit_write(staged)
        })
        .expect_err("second write fails");
        assert_eq!(
            fs::read_to_string(settings).expect("settings"),
            r#"{"theme":"dark"}"#
        );
        assert_eq!(fs::read_to_string(lsp).expect("LSP config"), owned);
    }

    #[test]
    fn an_output_past_the_read_cap_stops_the_batch_before_any_directory() {
        let scratch = Scratch::new("size");
        let cap = crate::init::MAX_READ_BYTES as usize;
        let writes = |length: usize| {
            vec![
                (scratch.0.join("nested/first"), b"first".to_vec()),
                (scratch.0.join("nested/last"), vec![b'x'; length]),
            ]
        };
        let refused = write_batch(&scratch.0, writes(cap + 1));
        assert!(matches!(refused, Err(InitError::FileTooLarge { .. })));
        assert!(!scratch.0.join("nested").exists());
        assert_eq!(write_batch(&scratch.0, writes(cap)).expect("full size"), 2);
    }

    #[test]
    fn a_failed_second_commit_restores_the_first() {
        let scratch = Scratch::new("second");
        scratch.run(&[2], |_| {});
        assert_eq!(scratch.read("first").as_deref(), Some("old first"));
        assert_eq!(scratch.read("created"), None);
    }

    #[test]
    fn a_failed_restore_names_every_file_that_keeps_new_content() {
        let scratch = Scratch::new("unrestored");
        let message = scratch.run(&[3, 4], |_| {}).to_string();
        for name in ["first", "created"] {
            let path = scratch.0.join(name);
            assert!(message.contains(&path.display().to_string()), "{message}");
            assert_eq!(scratch.read(name), Some(format!("new {name}")));
        }
        let (_, unrestored) = message.split_once("not restored: ").expect("list");
        assert!(!unrestored.contains(&scratch.0.join("last").display().to_string()));
        assert!(message.contains("lgtm refresh"), "{message}");
    }

    #[test]
    fn rollback_leaves_and_reports_a_file_changed_after_its_commit() {
        let scratch = Scratch::new("changed");
        let first = scratch.0.join("first");
        let message = scratch
            .run(&[3], |call| {
                if call == 3 {
                    fs::write(&first, "owner edit").expect("concurrent edit");
                }
            })
            .to_string();
        assert_eq!(scratch.read("first").as_deref(), Some("owner edit"));
        assert!(
            message.contains("changed after it was written"),
            "{message}"
        );
    }
}
