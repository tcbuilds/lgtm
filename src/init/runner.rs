use super::config::{SettingsOwner, index_json, plan_open_settings};
use super::fs::{BatchWrite, Commit, Mode, commit_batch, preflight_dir_target};
use super::pi_installations::{PreparedRegistration, RegistrationScope, prepare_registration};
use super::*;

/// Migrate `.lgtm/config.json` from V1 shell strings to validated V2 argv.
pub fn migrate_config(root: &Path, dry_run: bool) -> Result<InitSummary, InitError> {
    let detection = detect(root);
    let workspaces = crate::discovery::discover(root)?;
    let config_path = root.join(".lgtm").join("config.json");
    let backup_path = root.join(".lgtm").join("config.v1.bak.json");
    let contents = read_if_exists(&config_path)?.ok_or_else(|| InitError::MalformedConfig {
        path: config_path.clone(),
        reason: "no config exists to migrate".to_string(),
    })?;
    let value: serde_json::Value =
        serde_json::from_str(&contents).map_err(|error| InitError::MalformedConfig {
            path: config_path.clone(),
            reason: error.to_string(),
        })?;
    if value.get("version").and_then(serde_json::Value::as_str) == Some(crate::config_v2::VERSION) {
        crate::config_v2::parse(&value).map_err(|error| InitError::MalformedConfig {
            path: config_path,
            reason: error.to_string(),
        })?;
        return Ok(InitSummary {
            detection,
            workspaces,
            files_written: Vec::new(),
            notes: vec!["config is already V2; no migration needed".to_string()],
            rules: None,
        });
    }
    let config =
        crate::config_v2::migrate_v1_with_workspaces(&value, &workspaces).map_err(|error| {
            InitError::MalformedConfig {
                path: config_path.clone(),
                reason: error.to_string(),
            }
        })?;
    let rendered =
        crate::config_v2::render(&config).map_err(|error| InitError::MalformedConfig {
            path: config_path.clone(),
            reason: error.to_string(),
        })?;
    let labels = vec![".lgtm/config.v1.bak.json", ".lgtm/config.json"];
    if dry_run {
        return Ok(InitSummary {
            detection,
            workspaces,
            files_written: labels.into_iter().map(str::to_string).collect(),
            notes: vec![
                "dry-run: no files changed".to_string(),
                "V1 config will be backed up before V2 replacement".to_string(),
            ],
            rules: None,
        });
    }
    preflight_targets(root, &[&config_path, &backup_path])?;
    let backup = stage_write(&backup_path, contents.as_bytes())?;
    let replacement = stage_write(&config_path, &rendered)?;
    commit_write(backup)?;
    commit_write(replacement)?;
    Ok(InitSummary {
        detection,
        workspaces,
        files_written: labels.into_iter().map(str::to_string).collect(),
        notes: vec!["migrated V1 shell commands to structured V2 argv".to_string()],
        rules: None,
    })
}

/// Inspect the repository and report planned writes without mutating it.
pub fn preview(root: &Path) -> Result<InitSummary, InitError> {
    preview_with_agent(root, InitAgent::Claude)
}

/// Inspect the repository and report planned writes for one agent.
pub fn preview_with_agent(root: &Path, agent: InitAgent) -> Result<InitSummary, InitError> {
    let detection = detect(root);
    let workspaces = crate::discovery::discover(root)?;
    let plan = plan_project(root, agent, &detection, &workspaces)?;
    // The record a real run would write must pass the same checks here.
    prepare_registration(root, agent, plan.registration)?;
    let mut notes =
        vec!["dry-run: no files changed; other notes describe the planned result".to_string()];
    notes.extend(plan.notes);
    notes.push(
        "a real run also registers this installation for lgtm update; the planned files do not include that private record"
            .to_string(),
    );
    note_missing_gates(&workspaces, &mut notes);
    Ok(InitSummary {
        detection,
        workspaces,
        files_written: labels(&plan.writes),
        notes,
        rules: Some(plan.rules),
    })
}

/// Scaffold repo-local configuration and merge Claude Code hooks.
pub fn run(root: &Path) -> Result<InitSummary, InitError> {
    run_with_options(root, true)
}

/// Scaffold configuration, optionally requiring explicit acceptance of
/// medium-confidence fallback commands.
pub fn run_with_options(root: &Path, accept_guesses: bool) -> Result<InitSummary, InitError> {
    run_with_agent(root, accept_guesses, InitAgent::Claude)
}

/// Scaffold configuration and merge hooks for the selected agent.
pub fn run_with_agent(
    root: &Path,
    accept_guesses: bool,
    agent: InitAgent,
) -> Result<InitSummary, InitError> {
    let detection = detect(root);
    let workspaces = crate::discovery::discover(root)?;
    if !accept_guesses {
        reject_guesses(&workspaces)?;
    }
    let plan = plan_project(root, agent, &detection, &workspaces)?;
    let registration = prepare_registration(root, agent, plan.registration)?;

    create_private_dir_all(&evidence_dir(root))?;
    let files_written = stage_and_register(plan.writes, registration)?;

    let mut notes = plan.notes;
    notes.push("LGTM-managed files registered for automatic refresh by lgtm update".to_string());
    Ok(InitSummary {
        detection,
        workspaces,
        files_written,
        notes,
        rules: Some(plan.rules),
    })
}

fn reject_guesses(workspaces: &[Workspace]) -> Result<(), InitError> {
    let guesses: Vec<_> = workspaces
        .iter()
        .flat_map(|workspace| {
            workspace
                .commands
                .iter()
                .filter(|command| command.confidence == "medium")
                .map(|command| format!("{}:{}", workspace.id, command.argv.join(" ")))
        })
        .collect();
    if guesses.is_empty() {
        return Ok(());
    }
    Err(InitError::LowConfidence {
        details: guesses.join(", "),
    })
}

const PI_SETTINGS: &str = ".pi/settings.json";
const PI_LSP: &str = ".pi/pi-lsp.json";
const PI_EXTENSION: &str = ".pi/extensions/lgtm.ts";
const PI_EXTENSION_BACKUP: &str = ".pi/extensions/lgtm.ts.bak";
const CODEX_RULES: &str = ".codex/rules/lgtm.rules";

/// Everything a project init would change, computed without changing it.
struct ProjectPlan {
    writes: Vec<PlannedWrite>,
    notes: Vec<String>,
    rules: rules::Installed,
    registration: RegistrationScope,
}

/// Plan one project init. Preview reports this plan and apply commits it.
fn plan_project(
    root: &Path,
    agent: InitAgent,
    detection: &Detection,
    workspaces: &[Workspace],
) -> Result<ProjectPlan, InitError> {
    preflight_project(root, agent)?;
    let mut notes = Vec::new();
    note_unsupported_repo(detection, &mut notes);
    let harness = plan_harness(root, agent, &mut notes)?;
    let mut writes = plan_policy(root, agent, workspaces, &mut notes)?;
    writes.extend(harness.writes);
    let (guidance, rules) = rules::plan(root, agent)?;
    notes.extend(rules.warnings.iter().cloned());
    writes.extend(rules::into_planned_writes(root, guidance));
    Ok(ProjectPlan {
        writes: select_changes(root, writes)?,
        notes,
        rules,
        registration: if harness.preserved_collision {
            RegistrationScope::ForeignPiExtension
        } else {
            RegistrationScope::Full
        },
    })
}

fn evidence_dir(root: &Path) -> PathBuf {
    root.join(".lgtm").join("evidence")
}

/// Check every fixed destination before any selected input is opened.
fn preflight_project(root: &Path, agent: InitAgent) -> Result<(), InitError> {
    let harness_files: &[&str] = match agent {
        InitAgent::Claude | InitAgent::Antigravity => &[],
        InitAgent::Codex => &[CODEX_RULES],
        InitAgent::Pi | InitAgent::ProjectDefault => {
            &[PI_SETTINGS, PI_LSP, PI_EXTENSION, PI_EXTENSION_BACKUP]
        }
    };
    let mut files: Vec<PathBuf> = [".lgtm/config.json", ".lgtm/execpolicy.json", ".gitignore"]
        .iter()
        .chain(harness_files)
        .map(|relative| root.join(relative))
        .collect();
    files.extend(hooks_path(root, agent));
    files.extend(rules::target_paths(root, agent));
    let file_refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    preflight_dir_target(root, &evidence_dir(root))?;
    preflight_targets(root, &file_refs)?;
    preflight_file_targets(&file_refs)
}

/// Plan the agent-independent policy files.
fn plan_policy(
    root: &Path,
    agent: InitAgent,
    workspaces: &[Workspace],
    notes: &mut Vec<String>,
) -> Result<Vec<PlannedWrite>, InitError> {
    let config_path = root.join(".lgtm").join("config.json");
    let execpolicy_path = root.join(".lgtm").join("execpolicy.json");
    let gitignore_path = root.join(".gitignore");
    let (object, contents, needs_repair) = match validate_config(&config_path)? {
        Some(config) => (Some(config.object), config.contents, config.needs_repair),
        None => (None, String::new(), false),
    };
    let config = render_config(workspaces, object, &contents, needs_repair, notes)?;
    let (execpolicy, policy) = execpolicy::render_defaults(&execpolicy_path, notes)?;
    // Older explicit selections keep passing over a policy they never read.
    if matches!(agent, InitAgent::ProjectDefault | InitAgent::Antigravity) {
        validate_execpolicy(&execpolicy_path, &policy)?;
    }
    let gitignore = render_gitignore(&gitignore_path, notes)?;
    Ok(vec![
        PlannedWrite::new(root, config_path, config, Mode::Project),
        PlannedWrite::new(root, execpolicy_path, execpolicy, Mode::Project),
        PlannedWrite::new(root, gitignore_path, gitignore, Mode::Project),
    ])
}

/// Check only the shape: init neither runs nor reinterprets an old policy, so
/// its numbers need not fit a native type.
fn validate_execpolicy(path: &Path, contents: &str) -> Result<(), InitError> {
    let reason = match index_json(contents, &mut Vec::new()) {
        Ok(serde_json::Value::Object(_)) => return Ok(()),
        Ok(_) => "the root is not a JSON object".to_string(),
        Err(error) => error.to_string(),
    };
    Err(InitError::MalformedExecPolicy {
        path: path.to_path_buf(),
        reason,
    })
}

/// The selected agent's own settings, hooks, and extension.
struct HarnessPlan {
    writes: Vec<PlannedWrite>,
    preserved_collision: bool,
}

fn plan_harness(
    root: &Path,
    agent: InitAgent,
    notes: &mut Vec<String>,
) -> Result<HarnessPlan, InitError> {
    let writes = match agent {
        InitAgent::Pi => return plan_pi(root, agent, notes),
        InitAgent::ProjectDefault => {
            let claude_settings = plan_claude_settings(root)?;
            let mut harness = plan_pi(root, agent, notes)?;
            harness.writes.insert(0, claude_settings);
            return Ok(harness);
        }
        InitAgent::Claude => {
            let settings = plan_claude_settings(root)?;
            note_harness(root, agent, &[], notes);
            vec![settings]
        }
        InitAgent::Antigravity => {
            note_harness(root, agent, &[], notes);
            Vec::new()
        }
        InitAgent::Codex => {
            let path = codex_hooks_path(root);
            let hooks = codex::render_hooks(validate_settings(&path)?);
            let rules_path = root.join(CODEX_RULES);
            let source = root.join(".lgtm").join("execpolicy.json");
            let (retired, retired_notes) = codex::render_execpolicy(&source, "", &rules_path)?;
            note_harness(root, agent, &[], notes);
            notes.push(codex::trust_note(&path));
            notes.extend(retired_notes);
            vec![
                PlannedWrite::new(root, path, hooks, Mode::Project),
                PlannedWrite::new(root, rules_path, retired, Mode::Project),
            ]
        }
    };
    Ok(HarnessPlan {
        writes,
        preserved_collision: false,
    })
}

fn plan_claude_settings(root: &Path) -> Result<PlannedWrite, InitError> {
    let path = claude_settings_path(root);
    let settings = plan_open_settings(&path, SettingsOwner::Claude, |existing, _| {
        Ok(render_settings(validate_claude_settings(&path, existing)?))
    })?;
    Ok(PlannedWrite::new(root, path, settings, Mode::Project))
}

fn plan_pi(
    root: &Path,
    agent: InitAgent,
    notes: &mut Vec<String>,
) -> Result<HarnessPlan, InitError> {
    let settings_path = root.join(PI_SETTINGS);
    let lsp_path = root.join(PI_LSP);
    let extension = pi::plan(
        &root.join(PI_EXTENSION),
        &root.join(PI_EXTENSION_BACKUP),
        &pi::hook_binary()?,
        pi::ExtensionScope::Project,
    )?;
    if extension.preserved_collision {
        // The owner's extension reads these files, so they are only checked.
        pi_config::validate_settings(&settings_path)?;
        pi_config::validate_lsp(&lsp_path)?;
        note_harness(root, agent, &[], notes);
        notes.push(
            "preserved existing .pi/extensions/lgtm.ts; Pi enforcement is not installed at project scope"
                .to_string(),
        );
        return Ok(HarnessPlan {
            writes: Vec::new(),
            preserved_collision: true,
        });
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let settings = pi_config::plan_settings(&settings_path, root, home.as_deref())?;
    let lsp = pi_config::plan_lsp(&lsp_path)?;
    let mut tracked = vec![PI_EXTENSION, PI_SETTINGS];
    // The server file is only worth tracking when init writes it or it is there.
    if lsp.is_some() || lsp_path.is_file() {
        tracked.push(PI_LSP);
    }
    note_harness(root, agent, &tracked, notes);
    Ok(HarnessPlan {
        writes: vec![
            PlannedWrite::new(root, settings_path, settings, Mode::Project),
            PlannedWrite::new(root, lsp_path, lsp, Mode::Project),
            PlannedWrite::new(
                root,
                extension.backup,
                extension.backup_contents,
                Mode::Project,
            ),
            PlannedWrite::new(
                root,
                extension.target,
                extension.target_contents,
                Mode::Project,
            ),
        ],
        preserved_collision: false,
    })
}

fn claude_settings_path(root: &Path) -> PathBuf {
    root.join(".claude").join("settings.json")
}

fn codex_hooks_path(root: &Path) -> PathBuf {
    root.join(".codex").join("hooks.json")
}

/// The JSON hook settings file; Pi's hooks live in its extension instead.
fn hooks_path(root: &Path, agent: InitAgent) -> Option<PathBuf> {
    if agent == InitAgent::Codex {
        return Some(codex_hooks_path(root));
    }
    agent
        .includes_claude_hooks()
        .then(|| claude_settings_path(root))
}

fn override_precedence_note(root: &Path, agent: InitAgent) -> Option<String> {
    if (agent == InitAgent::Codex || agent.includes_pi())
        && root.join("AGENTS.override.md").is_file()
    {
        Some(
            "AGENTS.override.md takes precedence over AGENTS.md; review it before relying on LGTM guidance"
                .to_string(),
        )
    } else {
        None
    }
}

/// The project files a selection asks the owner to commit. `pi_files` are the
/// ones that belong to an extension LGTM installs.
fn track_note(agent: InitAgent, pi_files: &[&'static str]) -> String {
    let mut files = vec![".lgtm/config.json", ".lgtm/execpolicy.json"];
    if agent.includes_claude_hooks() {
        files.push(".claude/settings.json");
    }
    if agent == InitAgent::Codex {
        files.push(".codex/hooks.json");
    }
    files.extend(pi_files);
    if agent == InitAgent::ProjectDefault {
        files.push("AGENTS.md");
    }
    if agent.includes_bridge() {
        files.extend([".claude/rules/", ".agents/rules.json"]);
    }
    let last = files.pop().unwrap_or_default();
    format!(
        "track {}, and {last}; **/.lgtm/evidence/ is transient",
        files.join(", ")
    )
}

fn note_harness(root: &Path, agent: InitAgent, pi_files: &[&'static str], notes: &mut Vec<String>) {
    notes.push(track_note(agent, pi_files));
    notes.extend(override_precedence_note(root, agent));
    if agent.includes_bridge() {
        notes.push(
            "Antigravity gets guidance through .agents/rules.json; LGTM installs no Antigravity hooks"
                .to_string(),
        );
    }
}

fn note_unsupported_repo(detection: &Detection, notes: &mut Vec<String>) {
    if detection.languages.is_empty() {
        notes.push("no MVP-supported languages detected (python only in MVP)".to_string());
    }
}

fn note_missing_gates(workspaces: &[Workspace], notes: &mut Vec<String>) {
    for workspace in workspaces {
        if workspace.commands.is_empty() {
            notes.push(format!(
                "missing gates: workspace `{}` has no recognized quality commands",
                workspace.id
            ));
        }
    }
}

/// One file an init batch may write; no rendering means it stays as it is.
pub(super) struct PlannedWrite {
    path: PathBuf,
    label: String,
    render: Option<Vec<u8>>,
    mode: Mode,
}

impl PlannedWrite {
    /// Plan `path`, reported by its location below `root`.
    pub(super) fn new(root: &Path, path: PathBuf, render: Option<Vec<u8>>, mode: Mode) -> Self {
        let label = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        Self {
            path,
            label,
            render,
            mode,
        }
    }
}

/// Keep the writes that change bytes on disk, after checking their targets.
pub(super) fn select_changes(
    root: &Path,
    planned: Vec<PlannedWrite>,
) -> Result<Vec<PlannedWrite>, InitError> {
    let mut changes = Vec::with_capacity(planned.len());
    for write in planned {
        let Some(bytes) = write.render.as_deref() else {
            continue;
        };
        preflight_targets(root, &[&write.path])?;
        preflight_file_targets(&[&write.path])?;
        check_output_size(&write.path, bytes)?;
        if read_if_exists(&write.path)?.as_deref().map(str::as_bytes) != Some(bytes) {
            changes.push(write);
        }
    }
    Ok(changes)
}

pub(super) fn labels(writes: &[PlannedWrite]) -> Vec<String> {
    writes.iter().map(|write| write.label.clone()).collect()
}

/// Publish the batch, then record the installation. Returns the changed files. A
/// record that fails now leaves those files in place, and the error lists them.
pub(super) fn stage_and_register(
    writes: Vec<PlannedWrite>,
    registration: PreparedRegistration,
) -> Result<Vec<String>, InitError> {
    let files_written = labels(&writes);
    stage_and_commit(writes)?;
    registration
        .persist()
        .map_err(|error| InitError::after_install(error, &files_written))?;
    Ok(files_written)
}

/// Publish every planned write, or restore the files already replaced.
pub(super) fn stage_and_commit(planned: Vec<PlannedWrite>) -> Result<(), InitError> {
    stage_and_commit_with(planned, &mut commit_write)
}

fn stage_and_commit_with(
    planned: Vec<PlannedWrite>,
    commit: &mut Commit<'_>,
) -> Result<(), InitError> {
    for write in &planned {
        if let Some(bytes) = &write.render {
            check_output_size(&write.path, bytes)?;
        }
    }
    let mut staged = Vec::with_capacity(planned.len());
    for write in planned {
        let Some(bytes) = write.render else {
            continue;
        };
        let previous = read_if_exists(&write.path)?;
        if let Some(parent) = write.path.parent() {
            create_dir_all(parent)?;
        }
        staged.push(BatchWrite::stage(write.path, bytes, previous, write.mode)?);
    }
    commit_batch(staged, commit)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("lgtm-runner-{}-{name}", std::process::id()));
            fs::create_dir_all(&path).expect("scratch directory");
            Self(path)
        }

        fn planned(&self, relative: &str, contents: &str, mode: Mode) -> PlannedWrite {
            let render = Some(contents.as_bytes().to_vec());
            PlannedWrite::new(&self.0, self.0.join(relative), render, mode)
        }

        fn read(&self, relative: &str) -> Option<String> {
            fs::read_to_string(self.0.join(relative)).ok()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn failed_commit_rolls_back_replaced_files_and_new_backups() {
        let scratch = Scratch::new("rollback");
        fs::write(scratch.0.join("rule.md"), "owner edit").expect("rule");
        fs::write(scratch.0.join("last"), "old last").expect("last");
        let planned = vec![
            scratch.planned("rule.md.bak", "owner edit", Mode::Private),
            scratch.planned("rule.md", "shipped", Mode::Project),
            scratch.planned("last", "new last", Mode::Project),
        ];
        let last = scratch.0.join("last");

        let error = stage_and_commit_with(planned, &mut |staged| {
            if staged.final_path == last {
                return Err(InitError::Write {
                    path: staged.final_path.clone(),
                    source: std::io::Error::other("injected"),
                });
            }
            commit_write(staged)
        })
        .expect_err("batch must fail");

        assert!(matches!(error, InitError::Write { .. }), "{error}");
        assert_eq!(scratch.read("rule.md").as_deref(), Some("owner edit"));
        assert_eq!(scratch.read("last").as_deref(), Some("old last"));
        let entries = fs::read_dir(&scratch.0).expect("entries").count();
        assert_eq!(entries, 2, "no backup or staged file may remain");
    }

    #[test]
    fn an_output_past_the_read_cap_stops_the_batch_before_any_directory() {
        let scratch = Scratch::new("size");
        let cap = MAX_READ_BYTES as usize;
        let planned = |length: usize| {
            vec![
                scratch.planned("nested/first", "first", Mode::Project),
                scratch.planned("nested/last", &"x".repeat(length), Mode::Project),
            ]
        };

        let selected = select_changes(&scratch.0, planned(cap + 1)).map(|_| ());
        let committed = stage_and_commit(planned(cap + 1));

        for refused in [selected, committed] {
            assert!(matches!(refused, Err(InitError::FileTooLarge { .. })));
        }
        assert!(!scratch.0.join("nested").exists());
        stage_and_commit(planned(cap)).expect("a full-size output");
        assert_eq!(
            scratch.read("nested/last").map(|text| text.len()),
            Some(cap)
        );
    }

    #[test]
    fn a_failed_commit_restores_a_file_that_was_replaced_at_the_read_cap() {
        let scratch = Scratch::new("cap-rollback");
        fs::write(scratch.0.join("grown"), "owner").expect("owner file");
        let full = "x".repeat(MAX_READ_BYTES as usize);
        let planned = vec![
            scratch.planned("grown", &full, Mode::Project),
            scratch.planned("last", "last", Mode::Project),
        ];
        let last = scratch.0.join("last");

        let error = stage_and_commit_with(planned, &mut |staged| {
            if staged.final_path == last {
                return Err(InitError::Write {
                    path: staged.final_path.clone(),
                    source: std::io::Error::other("injected"),
                });
            }
            commit_write(staged)
        })
        .expect_err("batch must fail");

        assert!(matches!(error, InitError::Write { .. }), "{error}");
        assert_eq!(scratch.read("grown").as_deref(), Some("owner"));
        assert_eq!(scratch.read("last"), None);
    }

    #[test]
    fn changes_exclude_unrendered_and_identical_files_and_use_root_relative_labels() {
        let scratch = Scratch::new("changes");
        fs::write(scratch.0.join("same"), "same").expect("same");
        let skipped = scratch.0.join("skipped");
        let planned = vec![
            scratch.planned("nested/new", "new", Mode::Project),
            scratch.planned("same", "same", Mode::Project),
            PlannedWrite::new(&scratch.0, skipped, None, Mode::Project),
        ];

        let changes = select_changes(&scratch.0, planned).expect("valid targets");

        assert_eq!(labels(&changes), ["nested/new"]);
        assert!(!scratch.0.join("nested").exists());
    }

    #[test]
    fn project_plan_matches_the_changes_it_applies_and_is_then_empty() {
        for agent in [
            InitAgent::ProjectDefault,
            InitAgent::Claude,
            InitAgent::Codex,
            InitAgent::Pi,
            InitAgent::Antigravity,
        ] {
            let scratch = Scratch::new(&format!("parity-{agent:?}"));
            let root = scratch.0.as_path();
            fs::create_dir_all(root.join(".claude/rules")).expect("rules");
            fs::write(root.join(".claude/rules/rust.md"), "owner edit").expect("rule");
            let plan = || plan_project(root, agent, &detect(root), &[]).expect("plan");

            let first = plan();
            let expected = labels(&first.writes);
            assert!(!root.join(".lgtm").exists(), "{agent:?}: planning wrote");
            stage_and_commit(first.writes).expect("apply");

            for label in &expected {
                assert!(root.join(label).is_file(), "{agent:?}: {label}");
            }
            let backs_up = expected.iter().any(|label| {
                label.starts_with(".claude/rules/rust.md.") && label.ends_with(".bak")
            });
            assert_eq!(backs_up, agent != InitAgent::Codex, "{expected:?}");
            // Codex hooks name the running binary, and a test binary is not `lgtm`.
            let mut repeated = labels(&plan().writes);
            repeated.retain(|label| label != ".codex/hooks.json");
            assert!(repeated.is_empty(), "{agent:?}: {repeated:?}");
        }
    }

    #[test]
    fn planning_rejects_a_file_in_place_of_the_evidence_directory() {
        let scratch = Scratch::new("evidence");
        let root = scratch.0.as_path();
        fs::create_dir_all(root.join(".lgtm")).expect("policy directory");
        fs::write(root.join(".lgtm/evidence"), "not a directory").expect("file");

        let result = plan_project(root, InitAgent::Claude, &detect(root), &[]);

        assert!(matches!(result, Err(InitError::UnwritableTarget { .. })));
    }

    #[test]
    fn default_and_antigravity_plan_exactly_their_own_surfaces() {
        let pi = [PI_SETTINGS, PI_EXTENSION];
        for (agent, present, absent) in [
            (
                InitAgent::ProjectDefault,
                vec![".claude/settings.json", "AGENTS.md", ".agents/rules.json"],
                vec![".codex/"],
            ),
            (
                InitAgent::Antigravity,
                vec![".agents/rules.json"],
                vec![".codex/", ".pi/", "AGENTS.md", ".claude/settings.json"],
            ),
        ] {
            let scratch = Scratch::new(&format!("surface-{agent:?}"));
            let root = scratch.0.as_path();
            let plan = plan_project(root, agent, &detect(root), &[]).expect("plan");
            let files = labels(&plan.writes);
            let catalog = files
                .iter()
                .filter(|file| file.starts_with(".claude/rules/"));
            assert_eq!(catalog.count(), 34, "{agent:?}");
            for file in present {
                assert!(files.iter().any(|label| label == file), "{agent:?}: {file}");
            }
            let has_pi = pi
                .iter()
                .all(|file| files.iter().any(|label| label == file));
            assert_eq!(has_pi, agent.includes_pi(), "{files:?}");
            for prefix in absent {
                assert!(
                    !files.iter().any(|label| label.starts_with(prefix)),
                    "{prefix}"
                );
            }
        }
    }

    #[test]
    fn antigravity_ignores_unselected_settings_but_rejects_its_own_bad_inputs() {
        let plan = |root: &Path| plan_project(root, InitAgent::Antigravity, &detect(root), &[]);
        let scratch = Scratch::new("antigravity-inputs");
        let root = scratch.0.as_path();
        for directory in [".claude", ".pi", ".agents", ".lgtm"] {
            fs::create_dir_all(root.join(directory)).expect("directory");
        }
        fs::write(root.join(".claude/settings.json"), "{").expect("Claude settings");
        fs::write(root.join(".pi/settings.json"), "{").expect("Pi settings");
        assert!(plan(root).is_ok());

        fs::write(root.join(".agents/rules.json"), "[]").expect("manifest");
        assert!(matches!(
            plan(root),
            Err(InitError::SettingsNotObject { .. })
        ));
        fs::remove_file(root.join(".agents/rules.json")).expect("remove manifest");
        for policy in ["{", "[]"] {
            fs::write(root.join(".lgtm/execpolicy.json"), policy).expect("policy");
            assert!(
                matches!(plan(root), Err(InitError::MalformedExecPolicy { .. })),
                "{policy}"
            );
        }
    }

    #[test]
    fn antigravity_leaves_standards_to_agents_md_only_beside_a_managed_entry() {
        let scratch = Scratch::new("antigravity-entry");
        let root = scratch.0.as_path();
        let block = |body: &str| {
            format!("<!-- lgtm-pi-guidance:start -->\n{body}\n<!-- lgtm-pi-guidance:end -->\n")
        };
        for (document, excludes) in [
            (format!("# Owner\n{ENTRY_DOCUMENT_MARKER}\n"), false),
            (block("owner text"), false),
            (block(ENTRY_DOCUMENT_MARKER), false),
            (block(&rules::entry_document()), true),
        ] {
            fs::write(root.join("AGENTS.md"), &document).expect("document");
            let plan = plan_project(root, InitAgent::Antigravity, &detect(root), &[]);
            let writes = plan.expect("plan").writes;
            let bridge = writes
                .iter()
                .find(|write| write.label == ".agents/rules.json")
                .and_then(|write| write.render.as_deref())
                .expect("bridge");
            let manifest = String::from_utf8_lossy(bridge);
            assert_eq!(manifest.contains("standards.md"), excludes, "{document}");
        }
        fs::write(root.join("AGENTS.md"), "<!-- lgtm-pi-guidance:start -->\n").expect("orphan");
        let orphaned = plan_project(root, InitAgent::Antigravity, &detect(root), &[]);
        assert!(matches!(orphaned, Err(InitError::MalformedGuidance { .. })));
    }
}
