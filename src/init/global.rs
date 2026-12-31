//! Global harness installation under the current user's home directory.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::antigravity::{BridgeScope, plan_manifest_at, resolve_root};
use super::config::SettingsOwner;
use super::fs::Mode;
use super::pi_installations::prepare_global_registration;
use super::runner::{PlannedWrite, labels, select_changes, stage_and_register};
use super::*;

const MANAGED_START: &str = "<!-- lgtm-global-guidance:start -->";
const MANAGED_END: &str = "<!-- lgtm-global-guidance:end -->";

/// Result of installing every harness LGTM currently supports globally.
#[derive(Debug)]
pub struct GlobalInitSummary {
    pub files_written: Vec<String>,
    pub notes: Vec<String>,
    pub rules: rules::Installed,
}

/// Install global Claude, Codex, Pi, and Antigravity configuration below `home`.
pub fn run(home: &Path, dry_run: bool) -> Result<GlobalInitSummary, InitError> {
    if !home.is_absolute() {
        return Err(InitError::UnwritableTarget {
            path: home.to_path_buf(),
            reason: "HOME must be an absolute path".to_string(),
        });
    }

    // Everything below uses this one identity; HOME as spelled only helps to
    // recognize the owner's own manifest entries.
    let spelled_home = home;
    let resolved_home = resolve_root(home)?;
    let home = resolved_home.as_path();
    let binary = pi::hook_binary()?;

    let claude_settings = home.join(".claude/settings.json");
    let codex_hooks = home.join(".codex/hooks.json");
    let codex_agents = home.join(".codex/AGENTS.md");
    let pi_agents = home.join(".pi/agent/AGENTS.md");
    let pi_settings = home.join(".pi/agent/settings.json");
    let pi_extension = home.join(".pi/agent/extensions/lgtm.ts");
    let pi_backup = pi_extension.with_file_name("lgtm.ts.bak");
    let antigravity_manifest = BridgeScope::Global.target(home);
    let mut targets = vec![
        claude_settings.clone(),
        codex_hooks.clone(),
        codex_agents.clone(),
        pi_agents.clone(),
        pi_settings.clone(),
        pi_extension.clone(),
        pi_backup.clone(),
        antigravity_manifest.clone(),
    ];
    targets.extend(rules::target_paths(home, InitAgent::Claude));
    let target_refs: Vec<&Path> = targets.iter().map(PathBuf::as_path).collect();
    preflight_targets(home, &target_refs)?;
    preflight_file_targets(&target_refs)?;

    let claude_render =
        config::plan_open_settings(&claude_settings, SettingsOwner::Claude, |existing, _| {
            let existing = config::validate_claude_settings(&claude_settings, existing)?;
            Ok(render_claude_hooks(existing, &codex::hook_binary()))
        })?;
    let codex_render = codex::render_hooks(config::validate_settings(&codex_hooks)?);
    let agents_render = render_agents(&codex_agents)?;
    let pi_agents_render = render_agents(&pi_agents)?;
    let pi_plan = pi::plan(
        &pi_extension,
        &pi_backup,
        &binary,
        pi::ExtensionScope::Global,
    )?;
    let pi_settings_render = if pi_plan.preserved_collision {
        // The owner's extension reads this file, so it is only checked.
        pi_config::validate_settings(&pi_settings)?;
        None
    } else {
        pi_config::plan_codemode_settings(&pi_settings)?
    };
    let antigravity_plan = plan_manifest_at(
        spelled_home,
        home,
        BridgeScope::Global,
        read_if_exists(&antigravity_manifest)?.as_deref(),
    )?;
    let (guidance, rules) = rules::plan(home, InitAgent::Claude)?;

    let mut planned: Vec<PlannedWrite> = [
        (claude_settings, claude_render, Mode::Project),
        (codex_hooks, codex_render, Mode::Project),
        (codex_agents, agents_render, Mode::Project),
        (pi_agents, pi_agents_render, Mode::Private),
        (pi_settings, pi_settings_render, Mode::Private),
        (pi_plan.backup, pi_plan.backup_contents, Mode::Project),
        (pi_plan.target, pi_plan.target_contents, Mode::Project),
        (antigravity_manifest, antigravity_plan.bytes, Mode::Private),
    ]
    .into_iter()
    .map(|(path, render, mode)| PlannedWrite::new(home, path, render, mode))
    .collect();
    planned.extend(rules::into_planned_writes(home, guidance));
    let changes = select_changes(home, planned)?;
    let mut notes = vec![
        "global install targets $HOME; no repository .lgtm config was written".to_string(),
        "Codex global hooks require review in `/hooks` after changes".to_string(),
        "Antigravity gets path-scoped rules only from .gemini/config/rules.json, not an always-on entry"
            .to_string(),
    ];
    if !pi_plan.preserved_collision {
        notes.push(
            "Pi global extension handles initialized repositories, including nested cwd launches"
                .to_string(),
        );
    }
    if home.join(".codex/AGENTS.override.md").is_file() {
        notes.push(
            "Codex AGENTS.override.md is active; it hides .codex/AGENTS.md until removed"
                .to_string(),
        );
    }
    notes.extend(antigravity_plan.warnings);
    if pi_plan.preserved_collision {
        notes.push(
            "preserved existing .pi/agent/extensions/lgtm.ts; Pi enforcement is not installed globally"
                .to_string(),
        );
    }
    // The record a real run would write must pass the same checks here.
    let registration = prepare_global_registration(home, &binary)?;
    if dry_run {
        notes.insert(0, "dry-run: no files changed".to_string());
        notes.push(
            "a real run also registers these files for lgtm update and maintains personal extensions; the planned files above do not include that"
                .to_string(),
        );
        return Ok(GlobalInitSummary {
            files_written: labels(&changes),
            notes,
            rules,
        });
    }

    let files_written = stage_and_register(changes, registration)?;
    notes.push(
        "LGTM-managed global files registered for automatic refresh by lgtm update".to_string(),
    );

    Ok(GlobalInitSummary {
        files_written,
        notes,
        rules,
    })
}

fn render_claude_hooks(validated: config::ValidatedSettings, binary: &str) -> Option<Vec<u8>> {
    let existing = validated.unwrap_or_default();
    let merged = settings::merge_settings_with_binary(&existing, binary);
    if merged == existing {
        return None;
    }
    let mut serialized = serde_json::to_string_pretty(&Value::Object(merged))
        .expect("Claude hooks map serializes as a JSON object");
    serialized.push('\n');
    Some(serialized.into_bytes())
}

pub(super) fn render_agents(path: &Path) -> Result<Option<Vec<u8>>, InitError> {
    let existing = read_if_exists(path)?.unwrap_or_default();
    let managed = format!(
        "{MANAGED_START}\n{}\n{MANAGED_END}\n",
        rules::entry_document()
    );
    let merged = merge_managed_block(path, &existing, &managed)?;
    (merged != existing)
        .then(|| Ok(merged.into_bytes()))
        .transpose()
}

fn merge_managed_block(path: &Path, existing: &str, managed: &str) -> Result<String, InitError> {
    let start_count = existing.matches(MANAGED_START).count();
    let end_count = existing.matches(MANAGED_END).count();
    if start_count > 1 || end_count > 1 {
        return Err(InitError::MalformedGuidance {
            path: path.to_path_buf(),
            reason: "found duplicate LGTM managed-block markers".to_string(),
        });
    }

    let start = existing.find(MANAGED_START);
    let end = existing.find(MANAGED_END);
    match (start, end) {
        (Some(start), Some(end)) if start <= end => {
            let after = end + MANAGED_END.len();
            let mut merged = String::with_capacity(existing.len() + managed.len());
            merged.push_str(&existing[..start]);
            merged.push_str(managed.trim_end_matches('\n'));
            merged.push_str(&existing[after..]);
            Ok(merged)
        }
        (None, None) if existing.is_empty() => Ok(managed.to_string()),
        (None, None) => {
            let separator = if existing.ends_with("\n\n") {
                ""
            } else if existing.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            Ok(format!("{existing}{separator}{managed}"))
        }
        _ => Err(InitError::MalformedGuidance {
            path: path.to_path_buf(),
            reason: "found only one LGTM managed-block marker".to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_block_preserves_existing_guidance_and_is_idempotent() {
        let path = Path::new("AGENTS.md");
        let existing = "# Personal defaults\n\n- Keep this exact.\n";
        let managed = format!("{MANAGED_START}\nLGTM\n{MANAGED_END}\n");
        let once = merge_managed_block(path, existing, &managed).expect("first merge");
        let twice = merge_managed_block(path, &once, &managed).expect("second merge");
        assert!(once.starts_with(existing));
        assert_eq!(once, twice);
    }

    #[test]
    fn incomplete_managed_block_is_rejected() {
        let error = merge_managed_block(Path::new("AGENTS.md"), MANAGED_START, "replacement")
            .expect_err("incomplete marker must fail");
        assert!(error.to_string().contains("managed-block marker"));
    }

    #[test]
    fn duplicate_managed_block_markers_are_rejected() {
        let existing = format!("{MANAGED_START}\n{MANAGED_END}\n{MANAGED_START}\n{MANAGED_END}\n");
        let error = merge_managed_block(Path::new("AGENTS.md"), &existing, "replacement")
            .expect_err("duplicate markers must fail");
        assert!(error.to_string().contains("duplicate"));
    }
}
