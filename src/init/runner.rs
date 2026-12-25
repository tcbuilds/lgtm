use super::fs::stage_private_write;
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
    let settings_path = hooks_path(root, agent);
    let pi_settings_path = (agent == InitAgent::Pi).then(|| root.join(".pi/settings.json"));
    let pi_lsp_path = (agent == InitAgent::Pi).then(|| root.join(".pi/pi-lsp.json"));
    let config_path = root.join(".lgtm").join("config.json");
    if let Some(path) = settings_path.as_deref() {
        let _ = validate_hook_settings(path, agent)?;
    }
    if let Some(path) = pi_settings_path.as_deref() {
        let _ = pi_config::validate_settings(path)?;
    }
    let pi_lsp_render = pi_lsp_path
        .as_deref()
        .map(pi_config::validate_lsp)
        .transpose()?
        .and_then(pi_config::render_lsp);
    let tracks_lsp = tracks_lsp(pi_lsp_path.as_deref(), pi_lsp_render.as_deref());
    let _ = validate_config(&config_path)?;
    let mut notes = vec!["dry-run: no files changed".to_string()];
    note_unsupported_repo(&detection, &mut notes);
    notes.push(track_note(agent, tracks_lsp));
    if let Some(note) = override_precedence_note(root, agent) {
        notes.push(note);
    }
    if agent == InitAgent::Codex
        && let Some(path) = settings_path.as_deref()
    {
        notes.push(codex::trust_note(path));
    }
    for workspace in &workspaces {
        if workspace.commands.is_empty() {
            notes.push(format!(
                "missing gates: workspace `{}` has no recognized quality commands",
                workspace.id
            ));
        }
    }
    let pi_plan = (agent == InitAgent::Pi)
        .then(|| {
            let target = root.join(".pi/extensions/lgtm.ts");
            let backup = root.join(".pi/extensions/lgtm.ts.bak");
            pi::plan(
                &target,
                &backup,
                &pi::hook_binary()?,
                pi::ExtensionScope::Project,
            )
        })
        .transpose()?;
    if pi_plan
        .as_ref()
        .is_some_and(|plan| plan.preserved_collision)
    {
        notes.push(
            "preserved existing .pi/extensions/lgtm.ts; Pi enforcement is not installed at project scope"
                .to_string(),
        );
    }
    let (_, guidance_summary) = rules::plan(root, agent)?;
    let mut files_written = vec![
        ".lgtm/config.json".to_string(),
        ".lgtm/execpolicy.json".to_string(),
        ".gitignore".to_string(),
    ];
    if let Some(label) = hooks_label(agent)
        && pi_plan
            .as_ref()
            .is_none_or(|plan| plan.target_contents.is_some())
    {
        files_written.push(label.to_string());
    }
    if agent == InitAgent::Pi {
        files_written.push(".pi/settings.json".to_string());
    }
    if tracks_lsp {
        files_written.push(".pi/pi-lsp.json".to_string());
    }
    Ok(InitSummary {
        detection,
        workspaces,
        files_written,
        notes,
        rules: Some(guidance_summary),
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
        if !guesses.is_empty() {
            return Err(InitError::LowConfidence {
                details: guesses.join(", "),
            });
        }
    }

    let settings_path = hooks_path(root, agent);
    let rules_path = root.join(".codex/rules/lgtm.rules");
    let pi_settings_path = (agent == InitAgent::Pi).then(|| root.join(".pi/settings.json"));
    let pi_lsp_path = (agent == InitAgent::Pi).then(|| root.join(".pi/pi-lsp.json"));
    let pi_extension_path = (agent == InitAgent::Pi).then(|| root.join(".pi/extensions/lgtm.ts"));
    let pi_backup_path = pi_extension_path
        .as_ref()
        .map(|path| path.with_file_name("lgtm.ts.bak"));
    let validated_settings = settings_path
        .as_deref()
        .map(|path| validate_hook_settings(path, agent))
        .transpose()?;
    let validated_pi_settings = pi_settings_path
        .as_deref()
        .map(pi_config::validate_settings)
        .transpose()?;
    let validated_pi_lsp = pi_lsp_path
        .as_deref()
        .map(pi_config::validate_lsp)
        .transpose()?;

    let config_path = root.join(".lgtm").join("config.json");
    let existing_config = validate_config(&config_path)?;
    let existing_config_contents = existing_config
        .as_ref()
        .map(|config| config.contents.clone())
        .unwrap_or_default();
    let needs_repair = existing_config
        .as_ref()
        .is_some_and(|config| config.needs_repair);
    let existing_config = existing_config.map(|config| config.object);

    let evidence_dir = root.join(".lgtm").join("evidence");
    let execpolicy_path = root.join(".lgtm").join("execpolicy.json");
    let gitignore_path = root.join(".gitignore");
    let mut targets: Vec<&Path> = vec![
        evidence_dir.as_path(),
        config_path.as_path(),
        execpolicy_path.as_path(),
        gitignore_path.as_path(),
    ];
    if let Some(path) = settings_path.as_deref() {
        targets.push(path);
    }
    if let Some(path) = pi_settings_path.as_deref() {
        targets.push(path);
    }
    if let Some(path) = pi_lsp_path.as_deref() {
        targets.push(path);
    }
    let guidance_targets = rules::target_paths(root, agent);
    targets.extend(guidance_targets.iter().map(PathBuf::as_path));
    if agent == InitAgent::Codex {
        targets.push(rules_path.as_path());
    }
    if let Some(path) = pi_extension_path.as_deref() {
        targets.push(path);
    }
    if let Some(path) = pi_backup_path.as_deref() {
        targets.push(path);
    }
    preflight_targets(root, &targets)?;
    let file_targets: Vec<&Path> = targets
        .iter()
        .copied()
        .filter(|path| *path != evidence_dir.as_path())
        .collect();
    preflight_file_targets(&file_targets)?;

    let pi_plan = pi_extension_path
        .as_deref()
        .zip(pi_backup_path.as_deref())
        .map(|(target, backup)| {
            pi::plan(
                target,
                backup,
                &pi::hook_binary()?,
                pi::ExtensionScope::Project,
            )
        })
        .transpose()?;

    let mut files_written = Vec::new();
    let mut notes = Vec::new();

    let pi_lsp_render = validated_pi_lsp.and_then(pi_config::render_lsp);
    let tracks_lsp = tracks_lsp(pi_lsp_path.as_deref(), pi_lsp_render.as_deref());

    note_unsupported_repo(&detection, &mut notes);
    notes.push(track_note(agent, tracks_lsp));
    if let Some(note) = override_precedence_note(root, agent) {
        notes.push(note);
    }
    if agent == InitAgent::Codex
        && let Some(path) = settings_path.as_deref()
    {
        notes.push(codex::trust_note(path));
    }
    if pi_plan
        .as_ref()
        .is_some_and(|plan| plan.preserved_collision)
    {
        notes.push(
            "preserved existing .pi/extensions/lgtm.ts; Pi enforcement is not installed at project scope"
                .to_string(),
        );
    }

    let config_render = render_config(
        &workspaces,
        existing_config,
        &existing_config_contents,
        needs_repair,
        &mut notes,
    )?;
    let (execpolicy_default_render, execpolicy_contents) =
        execpolicy::render_defaults(&execpolicy_path, &mut notes)?;
    let gitignore_render = render_gitignore(&gitignore_path, &mut notes)?;
    let settings_render = match agent {
        InitAgent::Claude => validated_settings.and_then(render_settings),
        InitAgent::Codex => validated_settings.and_then(codex::render_hooks),
        InitAgent::Pi => None,
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let pi_settings_render = validated_pi_settings
        .and_then(|existing| pi_config::render_settings(existing, root, home.as_deref()));
    let (rules_render, rules_notes) = match agent {
        InitAgent::Claude => (None, Vec::new()),
        InitAgent::Codex => {
            codex::render_execpolicy(&execpolicy_path, &execpolicy_contents, &rules_path)?
        }
        InitAgent::Pi => (None, Vec::new()),
    };
    notes.extend(rules_notes);

    let (guidance_plan, guidance_summary) = rules::plan(root, agent)?;
    let guidance_backup_refs: Vec<&Path> = guidance_plan
        .iter()
        .filter_map(|write| write.backup.as_ref().map(|backup| backup.path.as_path()))
        .collect();
    preflight_targets(root, &guidance_backup_refs)?;
    preflight_file_targets(&guidance_backup_refs)?;

    create_output_directories(
        &evidence_dir,
        settings_path.as_deref(),
        rules_render.is_some(),
        &rules_path,
        &guidance_plan,
        pi_extension_path.as_deref(),
    )?;

    let mut planned: Vec<PlannedWrite<'_>> = vec![
        PlannedWrite {
            path: &config_path,
            label: ".lgtm/config.json".to_string(),
            render: config_render,
            private: false,
        },
        PlannedWrite {
            path: &execpolicy_path,
            label: ".lgtm/execpolicy.json".to_string(),
            render: execpolicy_default_render,
            private: false,
        },
        PlannedWrite {
            path: &gitignore_path,
            label: ".gitignore".to_string(),
            render: gitignore_render,
            private: false,
        },
    ];
    if let (Some(path), Some(label)) = (settings_path.as_deref(), hooks_label(agent)) {
        planned.push(PlannedWrite {
            path,
            label: label.to_string(),
            render: settings_render,
            private: false,
        });
    }
    if let Some(path) = pi_settings_path.as_deref() {
        planned.push(PlannedWrite {
            path,
            label: ".pi/settings.json".to_string(),
            render: pi_settings_render,
            private: false,
        });
    }
    if let Some(path) = pi_lsp_path.as_deref() {
        planned.push(PlannedWrite {
            path,
            label: ".pi/pi-lsp.json".to_string(),
            render: pi_lsp_render,
            private: false,
        });
    }
    planned.push(PlannedWrite {
        path: &rules_path,
        label: ".codex/rules/lgtm.rules".to_string(),
        render: rules_render,
        private: false,
    });
    if let Some(plan) = pi_plan.as_ref() {
        if let Some(contents) = plan.backup_contents.as_ref() {
            planned.push(PlannedWrite {
                path: &plan.backup,
                label: ".pi/extensions/lgtm.ts.bak".to_string(),
                render: Some(contents.clone()),
                private: false,
            });
        }
        planned.push(PlannedWrite {
            path: &plan.target,
            label: ".pi/extensions/lgtm.ts".to_string(),
            render: plan.target_contents.clone(),
            private: false,
        });
    }
    for write in &guidance_plan {
        if let Some(backup) = write.backup.as_ref() {
            planned.push(PlannedWrite {
                path: backup.path.as_path(),
                label: guidance_label(agent, &backup.label),
                render: Some(backup.contents.clone()),
                private: true,
            });
        }
        planned.push(PlannedWrite {
            path: write.path.as_path(),
            label: guidance_label(agent, &write.label),
            render: Some(write.contents.clone()),
            private: false,
        });
    }

    stage_and_commit(planned, &mut files_written)?;
    if let Some(plan) = pi_plan.as_ref() {
        if plan.preserved_collision {
            super::pi_installations::register_adapter(root, agent, true)?;
        } else {
            super::pi_installations::register_project(&plan.target, &pi::hook_binary()?)?;
        }
    } else {
        super::pi_installations::register_adapter(root, agent, false)?;
    }
    notes.push("LGTM-managed files registered for automatic refresh by lgtm update".to_string());

    Ok(InitSummary {
        detection,
        workspaces,
        files_written,
        notes,
        rules: Some(guidance_summary),
    })
}

fn validate_hook_settings(path: &Path, agent: InitAgent) -> Result<ValidatedSettings, InitError> {
    match agent {
        InitAgent::Claude => validate_claude_settings(path),
        InitAgent::Codex => validate_settings(path),
        InitAgent::Pi => Ok(None),
    }
}

fn hooks_path(root: &Path, agent: InitAgent) -> Option<PathBuf> {
    match agent {
        InitAgent::Claude => Some(root.join(".claude").join("settings.json")),
        InitAgent::Codex => Some(root.join(".codex").join("hooks.json")),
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

// The server file is only worth tracking when init writes it or it is there.
fn tracks_lsp(path: Option<&Path>, render: Option<&[u8]>) -> bool {
    path.is_some_and(|path| render.is_some() || path.is_file())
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

/// Convert a rules-relative label into the repo-relative path reported by init.
fn guidance_label(agent: InitAgent, label: &str) -> String {
    match agent {
        InitAgent::Claude => format!(".claude/rules/{label}"),
        InitAgent::Codex => label.to_string(),
        InitAgent::Pi if label == "AGENTS.md" => label.to_string(),
        InitAgent::Pi => format!(".claude/rules/{label}"),
    }
}

struct PlannedWrite<'a> {
    path: &'a Path,
    label: String,
    render: Option<Vec<u8>>,
    private: bool,
}

fn note_unsupported_repo(detection: &Detection, notes: &mut Vec<String>) {
    if detection.languages.is_empty() {
        notes.push("no MVP-supported languages detected (python only in MVP)".to_string());
    }
}

fn create_output_directories(
    evidence_dir: &Path,
    settings_path: Option<&Path>,
    create_rules: bool,
    rules_path: &Path,
    guidance_plan: &[rules::PlannedRuleWrite],
    pi_extension_path: Option<&Path>,
) -> Result<(), InitError> {
    create_private_dir_all(evidence_dir)?;
    if let Some(parent) = settings_path.and_then(Path::parent) {
        create_dir_all(parent)?;
    }
    if create_rules && let Some(parent) = rules_path.parent() {
        create_dir_all(parent)?;
    }
    for write in guidance_plan {
        if let Some(parent) = write.path.parent() {
            create_dir_all(parent)?;
        }
    }
    if let Some(path) = pi_extension_path
        && let Some(parent) = path.parent()
    {
        create_dir_all(parent)?;
    }
    Ok(())
}

fn stage_and_commit<'a>(
    planned: impl IntoIterator<Item = PlannedWrite<'a>>,
    files_written: &mut Vec<String>,
) -> Result<(), InitError> {
    let mut staged = Vec::new();
    for write in planned {
        if let Some(bytes) = write.render {
            let handle = if write.private {
                stage_private_write(write.path, &bytes)?
            } else {
                stage_write(write.path, &bytes)?
            };
            staged.push((handle, write.label));
        }
    }
    for (handle, label) in staged {
        commit_write(handle)?;
        files_written.push(label);
    }
    Ok(())
}
