use super::fs::{BatchWrite, Commit, Mode, commit_batch};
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
    let mut notes =
        vec!["dry-run: no files changed; other notes describe the planned result".to_string()];
    notes.extend(plan.notes);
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
    let files_written = labels(&plan.writes);

    create_private_dir_all(&evidence_dir(root))?;
    stage_and_commit(plan.writes)?;
    register_installation(root, agent, plan.preserved_collision)?;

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

fn register_installation(
    root: &Path,
    agent: InitAgent,
    preserved_collision: bool,
) -> Result<(), InitError> {
    if agent == InitAgent::Pi && !preserved_collision {
        return super::pi_installations::register_project(
            &root.join(PI_EXTENSION),
            &pi::hook_binary()?,
        );
    }
    super::pi_installations::register_adapter(root, agent, preserved_collision)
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
    /// A foreign Pi extension stays, so only guidance is registered.
    preserved_collision: bool,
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
    let mut writes = plan_policy(root, workspaces, &mut notes)?;
    writes.extend(harness.writes);
    let (guidance, rules) = rules::plan(root, agent)?;
    writes.extend(rules::into_planned_writes(root, guidance));
    Ok(ProjectPlan {
        writes: select_changes(root, writes)?,
        notes,
        rules,
        preserved_collision: harness.preserved_collision,
    })
}

fn evidence_dir(root: &Path) -> PathBuf {
    root.join(".lgtm").join("evidence")
}

/// Check every fixed destination before any selected input is opened.
fn preflight_project(root: &Path, agent: InitAgent) -> Result<(), InitError> {
    let harness_files: &[&str] = match agent {
        InitAgent::Claude => &[],
        InitAgent::Codex => &[CODEX_RULES],
        InitAgent::Pi => &[PI_SETTINGS, PI_LSP, PI_EXTENSION, PI_EXTENSION_BACKUP],
    };
    let mut files: Vec<PathBuf> = [".lgtm/config.json", ".lgtm/execpolicy.json", ".gitignore"]
        .iter()
        .chain(harness_files)
        .map(|relative| root.join(relative))
        .collect();
    files.extend(hooks_path(root, agent));
    files.extend(rules::target_paths(root, agent));
    let file_refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    // A path inside the evidence directory makes that directory an ancestor,
    // which must be absent or a real directory.
    preflight_targets(root, &[&evidence_dir(root).join("entry")])?;
    preflight_targets(root, &file_refs)?;
    preflight_file_targets(&file_refs)
}

/// Plan the agent-independent policy files.
fn plan_policy(
    root: &Path,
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
    let (execpolicy, _) = execpolicy::render_defaults(&execpolicy_path, notes)?;
    let gitignore = render_gitignore(&gitignore_path, notes)?;
    Ok(vec![
        PlannedWrite::new(root, config_path, config, Mode::Project),
        PlannedWrite::new(root, execpolicy_path, execpolicy, Mode::Project),
        PlannedWrite::new(root, gitignore_path, gitignore, Mode::Project),
    ])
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
        InitAgent::Pi => return plan_pi(root, notes),
        InitAgent::Claude => {
            let path = claude_settings_path(root);
            let settings = render_settings(validate_claude_settings(&path)?);
            note_harness(root, agent, false, notes);
            vec![PlannedWrite::new(root, path, settings, Mode::Project)]
        }
        InitAgent::Codex => {
            let path = codex_hooks_path(root);
            let hooks = codex::render_hooks(validate_settings(&path)?);
            let rules_path = root.join(CODEX_RULES);
            let source = root.join(".lgtm").join("execpolicy.json");
            let (retired, retired_notes) = codex::render_execpolicy(&source, "", &rules_path)?;
            note_harness(root, agent, false, notes);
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

fn plan_pi(root: &Path, notes: &mut Vec<String>) -> Result<HarnessPlan, InitError> {
    let settings_path = root.join(PI_SETTINGS);
    let lsp_path = root.join(PI_LSP);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let settings = pi_config::render_settings(
        pi_config::validate_settings(&settings_path)?,
        root,
        home.as_deref(),
    );
    let lsp = pi_config::render_lsp(pi_config::validate_lsp(&lsp_path)?);
    let extension = pi::plan(
        &root.join(PI_EXTENSION),
        &root.join(PI_EXTENSION_BACKUP),
        &pi::hook_binary()?,
        pi::ExtensionScope::Project,
    )?;
    // The server file is only worth tracking when init writes it or it is there.
    let tracks_lsp = lsp.is_some() || lsp_path.is_file();
    note_harness(root, InitAgent::Pi, tracks_lsp, notes);
    if extension.preserved_collision {
        notes.push(
            "preserved existing .pi/extensions/lgtm.ts; Pi enforcement is not installed at project scope"
                .to_string(),
        );
    }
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
        preserved_collision: extension.preserved_collision,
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
    match agent {
        InitAgent::Claude => Some(claude_settings_path(root)),
        InitAgent::Codex => Some(codex_hooks_path(root)),
        InitAgent::Pi => None,
    }
}

fn hooks_label(agent: InitAgent) -> Option<&'static str> {
    match agent {
        InitAgent::Claude => Some(".claude/settings.json"),
        InitAgent::Codex => Some(".codex/hooks.json"),
        InitAgent::Pi => Some(".pi/extensions/lgtm.ts"),
    }
}

fn override_precedence_note(root: &Path, agent: InitAgent) -> Option<String> {
    if matches!(agent, InitAgent::Codex | InitAgent::Pi)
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

fn track_note(agent: InitAgent, tracks_lsp: bool) -> String {
    let hook_target = hooks_label(agent).unwrap_or("no hook configuration (guidance only)");
    if agent == InitAgent::Pi {
        let settings = if tracks_lsp {
            ".pi/settings.json, and .pi/pi-lsp.json"
        } else {
            "and .pi/settings.json"
        };
        return format!(
            "track .lgtm/config.json, .lgtm/execpolicy.json, {hook_target}, {settings}; **/.lgtm/evidence/ is transient"
        );
    }
    format!(
        "track .lgtm/config.json, .lgtm/execpolicy.json, and {hook_target}; **/.lgtm/evidence/ is transient"
    )
}

fn note_harness(root: &Path, agent: InitAgent, tracks_lsp: bool, notes: &mut Vec<String>) {
    notes.push(track_note(agent, tracks_lsp));
    notes.extend(override_precedence_note(root, agent));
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
        if read_if_exists(&write.path)?.as_deref().map(str::as_bytes) != Some(bytes) {
            changes.push(write);
        }
    }
    Ok(changes)
}

pub(super) fn labels(writes: &[PlannedWrite]) -> Vec<String> {
    writes.iter().map(|write| write.label.clone()).collect()
}

/// Publish every planned write, or restore the files already replaced.
pub(super) fn stage_and_commit(planned: Vec<PlannedWrite>) -> Result<(), InitError> {
    stage_and_commit_with(planned, &mut commit_write)
}

fn stage_and_commit_with(
    planned: Vec<PlannedWrite>,
    commit: &mut Commit<'_>,
) -> Result<(), InitError> {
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
        for agent in [InitAgent::Claude, InitAgent::Codex, InitAgent::Pi] {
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
}
