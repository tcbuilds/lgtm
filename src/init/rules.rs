//! Binary-free rules mode.
//!
//! The embedded template table keeps this module above the usual file-size target;
//! retain the explicit catalog beside its installation logic for auditability.
//!
//! Writes the standards templates into `.claude/rules/` without registering any
//! hooks. Everything lands under that directory so an existing `CLAUDE.md` is
//! never touched; the entry document carries no `paths:` frontmatter, which
//! Claude Code loads every session.
//!
//! Codex has no path-scoped rule mechanism and does not read `.claude/rules/`,
//! so it gets [`install_agents_md`] instead: every template concatenated into a
//! single `AGENTS.md`. Pi gets the same refreshed `.claude/rules/` files plus a
//! compact entry document in a managed `AGENTS.md` block; enforcement is added
//! by the Pi extension. Antigravity reads the same files through a manifest,
//! `.agents/rules.json`. These choices trade away or preserve lazy loading
//! explicitly rather than hiding it.

use std::ops::Range;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::antigravity::{BridgeScope, check_unselected_manifest, plan_manifest};
use super::fs::{Mode, preflight_file_targets, preflight_targets, read_if_exists};
use super::runner::{PlannedWrite, labels, select_changes, stage_and_commit};
use super::template_digests::LEGACY_TEMPLATE_DIGESTS;
use super::{InitAgent, InitError, MAX_READ_BYTES};

const PREFIX: &str = ".claude/rules";

/// Exact marker written into the shipped entry document and required by the
/// native Claude hook before it suppresses fallback guidance.
pub const ENTRY_DOCUMENT_MARKER: &str = "<!-- lgtm-entry-document: standards-v1 -->";

/// The single file Codex and Pi read for repository guidance.
const AGENTS_FILE: &str = "AGENTS.md";
/// How reports name the project Antigravity manifest.
const BRIDGE_FILE: &str = ".agents/rules.json";
const PI_GUIDANCE_START: &str = "<!-- lgtm-pi-guidance:start -->";
const PI_GUIDANCE_END: &str = "<!-- lgtm-pi-guidance:end -->";

/// Embedded templates as (path relative to `.claude/rules`, contents).
const TEMPLATES: &[(&str, &str)] = &[
    (
        "standards.md",
        include_str!("../../templates/claude-rules/CLAUDE.md"),
    ),
    (
        "c-cpp.md",
        include_str!("../../templates/claude-rules/rules/c-cpp.md"),
    ),
    (
        "anti-slop.md",
        include_str!("../../templates/claude-rules/rules/anti-slop.md"),
    ),
    (
        "code-organization.md",
        include_str!("../../templates/claude-rules/rules/code-organization.md"),
    ),
    (
        "config.md",
        include_str!("../../templates/claude-rules/rules/config.md"),
    ),
    (
        "csharp.md",
        include_str!("../../templates/claude-rules/rules/csharp.md"),
    ),
    (
        "error-handling.md",
        include_str!("../../templates/claude-rules/rules/error-handling.md"),
    ),
    (
        "go.md",
        include_str!("../../templates/claude-rules/rules/go.md"),
    ),
    (
        "infrastructure.md",
        include_str!("../../templates/claude-rules/rules/infrastructure.md"),
    ),
    (
        "jvm.md",
        include_str!("../../templates/claude-rules/rules/jvm.md"),
    ),
    (
        "naming.md",
        include_str!("../../templates/claude-rules/rules/naming.md"),
    ),
    (
        "observability.md",
        include_str!("../../templates/claude-rules/rules/observability.md"),
    ),
    (
        "performance.md",
        include_str!("../../templates/claude-rules/rules/performance.md"),
    ),
    (
        "python.md",
        include_str!("../../templates/claude-rules/rules/python.md"),
    ),
    (
        "react.md",
        include_str!("../../templates/claude-rules/rules/react.md"),
    ),
    (
        "rust.md",
        include_str!("../../templates/claude-rules/rules/rust.md"),
    ),
    (
        "security.md",
        include_str!("../../templates/claude-rules/rules/security.md"),
    ),
    (
        "shell.md",
        include_str!("../../templates/claude-rules/rules/shell.md"),
    ),
    (
        "sql.md",
        include_str!("../../templates/claude-rules/rules/sql.md"),
    ),
    (
        "testing.md",
        include_str!("../../templates/claude-rules/rules/testing.md"),
    ),
    (
        "typescript.md",
        include_str!("../../templates/claude-rules/rules/typescript.md"),
    ),
    (
        "mobile-ui.md",
        include_str!("../../templates/claude-rules/rules/mobile-ui.md"),
    ),
    (
        "ios-ui.md",
        include_str!("../../templates/claude-rules/rules/ios-ui.md"),
    ),
    (
        "android-ui.md",
        include_str!("../../templates/claude-rules/rules/android-ui.md"),
    ),
    (
        "web-ui.md",
        include_str!("../../templates/claude-rules/rules/web-ui.md"),
    ),
    (
        "state-and-concurrency.md",
        include_str!("../../templates/claude-rules/rules/state-and-concurrency.md"),
    ),
    (
        "patterns/core.md",
        include_str!("../../templates/claude-rules/rules/patterns/core.md"),
    ),
    (
        "patterns/go.md",
        include_str!("../../templates/claude-rules/rules/patterns/go.md"),
    ),
    (
        "patterns/python.md",
        include_str!("../../templates/claude-rules/rules/patterns/python.md"),
    ),
    (
        "patterns/react.md",
        include_str!("../../templates/claude-rules/rules/patterns/react.md"),
    ),
    (
        "patterns/rust.md",
        include_str!("../../templates/claude-rules/rules/patterns/rust.md"),
    ),
    (
        "patterns/sql.md",
        include_str!("../../templates/claude-rules/rules/patterns/sql.md"),
    ),
    (
        "patterns/testing.md",
        include_str!("../../templates/claude-rules/rules/patterns/testing.md"),
    ),
    (
        "patterns/typescript.md",
        include_str!("../../templates/claude-rules/rules/patterns/typescript.md"),
    ),
];

/// Compact always-loaded guidance shared by non-Claude global harnesses.
pub(super) fn entry_document() -> String {
    // The owner lints this generated file and cannot fix it, so the block is
    // laid out here; the shared template also feeds the other agents' output.
    // The headings comment is parser metadata that has to stay on one line.
    strip_frontmatter(TEMPLATES[0].1)
        .split("\n\n")
        .filter(|block| !block.starts_with("<!-- lgtm-normative-headings: "))
        .collect::<Vec<_>>()
        .join("\n\n")
        .trim()
        // Rule titles are level four and need a level-three parent.
        .replacen(
            "<!-- lgtm-rule: ",
            "### Enforced Rules\n\n<!-- lgtm-rule: ",
            1,
        )
        .lines()
        .map(wrap_list_item)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Wrap a long `- ` item with indented continuation lines; other lines pass.
fn wrap_list_item(line: &str) -> String {
    const COLUMNS: usize = 80;
    if !line.starts_with("- ") || line.chars().count() <= COLUMNS {
        return line.to_string();
    }
    let mut wrapped = String::new();
    let mut width = 0;
    for word in line.split(' ') {
        let length = word.chars().count();
        if width > 0 && width + 1 + length > COLUMNS {
            wrapped.push_str("\n  ");
            width = 2;
        } else if width > 0 {
            wrapped.push(' ');
            width += 1;
        }
        wrapped.push_str(word);
        width += length;
    }
    wrapped
}

/// Outcome of a rules-only installation.
///
/// Rule files are named relative to `.claude/rules/`. The entry document and the
/// Antigravity manifest are named `AGENTS.md` and `.agents/rules.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installed {
    pub written: Vec<String>,
    pub updated: Vec<String>,
    pub unchanged: Vec<String>,
    pub kept: Vec<String>,
    /// Owner manifest entries that conflict with the installed guidance.
    pub warnings: Vec<String>,
    /// Every file a guidance-only install changed, backups included, relative to
    /// the project. A full init reports its files itself and leaves this empty.
    pub files_changed: Vec<String>,
}

/// One rule document that is ready to enter init's staged-write batch.
pub(super) struct PlannedRuleWrite {
    pub(super) path: PathBuf,
    pub(super) contents: Vec<u8>,
    pub(super) backup: Option<PlannedRuleBackup>,
}

pub(super) struct PlannedRuleBackup {
    pub(super) path: PathBuf,
    pub(super) contents: Vec<u8>,
}

/// Return every guidance destination for an agent, including locally edited files.
pub(super) fn target_paths(root: &Path, agent: InitAgent) -> Vec<PathBuf> {
    if agent == InitAgent::Codex {
        return vec![root.join(AGENTS_FILE)];
    }
    // The catalog, plus at most the entry document and the bridge.
    let mut paths = Vec::with_capacity(TEMPLATES.len() + 2);
    paths.extend(
        TEMPLATES
            .iter()
            .map(|(relative, _)| root.join(PREFIX).join(relative)),
    );
    if agent.includes_pi() {
        paths.push(root.join(AGENTS_FILE));
    }
    if agent.includes_bridge() {
        paths.push(BridgeScope::WorkspaceOnly.target(root));
    }
    paths
}

/// Move planned guidance into init's shared batch, each backup before its rule.
pub(super) fn into_planned_writes(
    root: &Path,
    guidance: Vec<PlannedRuleWrite>,
) -> Vec<PlannedWrite> {
    let mut writes = Vec::with_capacity(guidance.len());
    for write in guidance {
        if let Some(backup) = write.backup {
            writes.push(PlannedWrite::new(
                root,
                backup.path,
                Some(backup.contents),
                Mode::Private,
            ));
        }
        writes.push(PlannedWrite::new(
            root,
            write.path,
            Some(write.contents),
            Mode::Project,
        ));
    }
    writes
}

/// Plan missing guidance files without changing the repository.
pub(super) fn plan(
    root: &Path,
    agent: InitAgent,
) -> Result<(Vec<PlannedRuleWrite>, Installed), InitError> {
    let mut planned = Vec::new();
    let mut outcome = Installed::default();
    if agent == InitAgent::Codex {
        let document = agents_document();
        let target = root.join(AGENTS_FILE);
        plan_codex_document(&target, document.as_bytes(), &mut planned, &mut outcome)?;
        return Ok((planned, outcome));
    }
    plan_catalog(root, &mut planned, &mut outcome)?;
    if agent.includes_pi() {
        plan_pi_guidance(&root.join(AGENTS_FILE), &mut planned, &mut outcome)?;
    }
    if agent == InitAgent::Pi {
        outcome.warnings.extend(check_unselected_manifest(root)?);
    }
    if agent.includes_bridge() {
        let scope = bridge_scope(root, agent)?;
        plan_bridge(root, scope, &mut planned, &mut outcome)?;
    }
    Ok((planned, outcome))
}

fn plan_catalog(
    root: &Path,
    planned: &mut Vec<PlannedRuleWrite>,
    outcome: &mut Installed,
) -> Result<(), InitError> {
    for (relative, contents) in TEMPLATES {
        let target = root.join(PREFIX).join(relative);
        plan_one(
            &target,
            (*relative).to_string(),
            contents.as_bytes(),
            planned,
            outcome,
        )?;
    }
    Ok(())
}

/// Plan the guidance a refresh may change. Unlike [`plan`], an entry block or a
/// manifest that is gone stays gone: removing either is an explicit opt-out.
pub(super) fn plan_refresh(
    root: &Path,
    agent: InitAgent,
    known: &[PathBuf],
) -> Result<Vec<PlannedRuleWrite>, InitError> {
    if agent == InitAgent::Codex {
        return Ok(plan(root, agent)?.0);
    }
    let mut planned = Vec::new();
    let mut outcome = Installed::default();
    plan_catalog(root, &mut planned, &mut outcome)?;
    let has_block = agent.includes_pi() && has_pi_block(root)?;
    if has_block {
        plan_pi_guidance(&root.join(AGENTS_FILE), &mut planned, &mut outcome)?;
    }
    if agent.includes_bridge() && is_tracked_bridge_present(root, known)? {
        let scope = refreshed_bridge_scope(root, has_block)?;
        plan_bridge(root, scope, &mut planned, &mut outcome)?;
    }
    Ok(planned)
}

/// Without a block, `AGENTS.md` no longer supplies the entry rule.
fn refreshed_bridge_scope(root: &Path, has_block: bool) -> Result<BridgeScope, InitError> {
    if has_block {
        return Ok(BridgeScope::WorkspaceWithEntry);
    }
    bridge_scope(root, InitAgent::Antigravity)
}

/// The conflicts in a tracked manifest, judged as [`plan_refresh`] judges it.
pub(super) fn tracked_bridge_warnings(
    root: &Path,
    agent: InitAgent,
    known: &[PathBuf],
) -> Result<Vec<String>, InitError> {
    let mut outcome = Installed::default();
    if agent.includes_bridge() && is_tracked_bridge_present(root, known)? {
        let has_block = agent.includes_pi() && has_pi_block(root)?;
        let scope = refreshed_bridge_scope(root, has_block)?;
        plan_bridge(root, scope, &mut Vec::new(), &mut outcome)?;
    }
    Ok(outcome.warnings)
}

fn has_pi_block(root: &Path) -> Result<bool, InitError> {
    let entry = root.join(AGENTS_FILE);
    match read_if_exists(&entry)? {
        Some(existing) => Ok(find_pi_guidance(&entry, &existing)?.is_some()),
        None => Ok(false),
    }
}

/// A linked manifest is an error, not an absent one.
fn is_tracked_bridge_present(root: &Path, known: &[PathBuf]) -> Result<bool, InitError> {
    let target = BridgeScope::WorkspaceOnly.target(root);
    if !known.contains(&target) {
        return Ok(false);
    }
    preflight_targets(root, &[&target])?;
    preflight_file_targets(&[&target])?;
    Ok(read_if_exists(&target)?.is_some())
}

/// Choose whether the bridge may leave the entry rule to `AGENTS.md`. The
/// default selection plans that entry itself; Antigravity alone only reads it.
fn bridge_scope(root: &Path, agent: InitAgent) -> Result<BridgeScope, InitError> {
    if agent.includes_pi() {
        return Ok(BridgeScope::WorkspaceWithEntry);
    }
    let entry = root.join(AGENTS_FILE);
    preflight_targets(root, &[&entry])?;
    preflight_file_targets(&[&entry])?;
    let Some(existing) = read_if_exists(&entry)? else {
        return Ok(BridgeScope::WorkspaceOnly);
    };
    let has_entry = find_pi_guidance(&entry, &existing)?
        .is_some_and(|block| supplies_entry_rule(&existing[block]));
    Ok(if has_entry {
        BridgeScope::WorkspaceWithEntry
    } else {
        BridgeScope::WorkspaceOnly
    })
}

/// Whether a managed block, markers included, holds the whole entry rule: the
/// current layout, or the template body that releases through v0.16.0 wrote.
fn supplies_entry_rule(block: &str) -> bool {
    let interior = block
        .trim_start_matches(PI_GUIDANCE_START)
        .trim_end_matches(PI_GUIDANCE_END)
        .trim();
    let is_shipped = |document: &str| interior.lines().eq(document.lines());
    is_shipped(&entry_document()) || is_shipped(strip_frontmatter(TEMPLATES[0].1).trim())
}

/// Plan the Antigravity manifest; its merge keeps owner content, so it needs no
/// backup.
fn plan_bridge(
    root: &Path,
    scope: BridgeScope,
    planned: &mut Vec<PlannedRuleWrite>,
    outcome: &mut Installed,
) -> Result<(), InitError> {
    let target = scope.target(root);
    preflight_targets(root, &[&target])?;
    preflight_file_targets(&[&target])?;
    let existing = read_if_exists(&target)?;
    let label = BRIDGE_FILE.to_string();
    let manifest = plan_manifest(root, scope, existing.as_deref())?;
    outcome.warnings.extend(manifest.warnings);
    let Some(contents) = manifest.bytes else {
        outcome.unchanged.push(label);
        return Ok(());
    };
    planned.push(PlannedRuleWrite {
        path: target,
        contents,
        backup: None,
    });
    if existing.is_some() {
        outcome.updated.push(label);
    } else {
        outcome.written.push(label);
    }
    Ok(())
}

/// Plan the compact Pi entry while preserving all user-authored content.
fn plan_pi_guidance(
    target: &Path,
    planned: &mut Vec<PlannedRuleWrite>,
    outcome: &mut Installed,
) -> Result<(), InitError> {
    let managed = pi_guidance_document();
    match read_if_exists(target)? {
        Some(existing) => {
            let merged = merge_pi_guidance(target, &existing, &managed)?;
            // The next run could not read a larger file back.
            if merged.len() as u64 > MAX_READ_BYTES {
                return Err(InitError::FileTooLarge {
                    path: target.to_path_buf(),
                    max_bytes: MAX_READ_BYTES,
                });
            }
            if merged == existing {
                outcome.unchanged.push(AGENTS_FILE.to_string());
            } else {
                planned.push(PlannedRuleWrite {
                    path: target.to_path_buf(),
                    contents: merged.into_bytes(),
                    backup: None,
                });
                outcome.updated.push(AGENTS_FILE.to_string());
            }
        }
        None => {
            planned.push(PlannedRuleWrite {
                path: target.to_path_buf(),
                contents: managed.into_bytes(),
                backup: None,
            });
            outcome.written.push(AGENTS_FILE.to_string());
        }
    }
    Ok(())
}

/// Preserve Codex's existing AGENTS.md behavior while supporting known legacy upgrades.
fn plan_codex_document(
    target: &Path,
    contents: &[u8],
    planned: &mut Vec<PlannedRuleWrite>,
    outcome: &mut Installed,
) -> Result<(), InitError> {
    match read_if_exists(target)? {
        Some(existing) if existing.as_bytes() == contents => {
            outcome.unchanged.push(AGENTS_FILE.to_string())
        }
        Some(existing) if same_template_line_endings(existing.as_bytes(), contents) => {
            outcome.unchanged.push(AGENTS_FILE.to_string())
        }
        Some(existing) if matches_legacy_template(AGENTS_FILE, existing.as_bytes()) => {
            planned.push(PlannedRuleWrite {
                path: target.to_path_buf(),
                contents: contents.to_vec(),
                backup: None,
            });
            outcome.updated.push(AGENTS_FILE.to_string());
        }
        Some(_) => outcome.kept.push(AGENTS_FILE.to_string()),
        None => {
            planned.push(PlannedRuleWrite {
                path: target.to_path_buf(),
                contents: contents.to_vec(),
                backup: None,
            });
            outcome.written.push(AGENTS_FILE.to_string());
        }
    }
    Ok(())
}

/// Wrap the frontmatter-free entry document in the owned Pi marker block.
fn pi_guidance_document() -> String {
    format!(
        "{PI_GUIDANCE_START}\n{}\n{PI_GUIDANCE_END}\n",
        entry_document()
    )
}

/// Find the owned Pi block, markers included. Ambiguous markers are an error.
fn find_pi_guidance(path: &Path, existing: &str) -> Result<Option<Range<usize>>, InitError> {
    let start_count = existing.matches(PI_GUIDANCE_START).count();
    let end_count = existing.matches(PI_GUIDANCE_END).count();
    if start_count > 1 || end_count > 1 {
        return Err(InitError::MalformedGuidance {
            path: path.to_path_buf(),
            reason: "found duplicate Pi managed-block markers".to_string(),
        });
    }
    match (
        existing.find(PI_GUIDANCE_START),
        existing.find(PI_GUIDANCE_END),
    ) {
        (Some(start), Some(end)) if start <= end => Ok(Some(start..end + PI_GUIDANCE_END.len())),
        (None, None) => Ok(None),
        _ => Err(InitError::MalformedGuidance {
            path: path.to_path_buf(),
            reason: "found only one Pi managed-block marker".to_string(),
        }),
    }
}

/// Merge the owned Pi block without changing bytes outside its markers.
fn merge_pi_guidance(path: &Path, existing: &str, managed: &str) -> Result<String, InitError> {
    if let Some(block) = find_pi_guidance(path, existing)? {
        let mut merged = String::with_capacity(existing.len() + managed.len());
        merged.push_str(&existing[..block.start]);
        merged.push_str(managed.trim_end_matches('\n'));
        merged.push_str(&existing[block.end..]);
        return Ok(merged);
    }
    if existing.is_empty() {
        return Ok(managed.to_string());
    }
    let separator = if existing.ends_with("\n\n") {
        ""
    } else if existing.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    Ok(format!("{existing}{separator}{managed}"))
}

/// Classify one destination and add it to the staged batch when it is new or stale.
fn plan_one(
    target: &Path,
    label: String,
    contents: &[u8],
    planned: &mut Vec<PlannedRuleWrite>,
    outcome: &mut Installed,
) -> Result<(), InitError> {
    match read_if_exists(target)? {
        Some(existing) if existing.as_bytes() == contents => outcome.unchanged.push(label),
        Some(existing) if same_template_line_endings(existing.as_bytes(), contents) => {
            outcome.unchanged.push(label);
        }
        Some(existing) => {
            let backup = plan_rule_backup(target, existing.as_bytes())?;
            planned.push(PlannedRuleWrite {
                path: target.to_path_buf(),
                contents: contents.to_vec(),
                backup,
            });
            outcome.updated.push(label);
        }
        None => {
            planned.push(PlannedRuleWrite {
                path: target.to_path_buf(),
                contents: contents.to_vec(),
                backup: None,
            });
            outcome.written.push(label);
        }
    }
    Ok(())
}

fn same_template_line_endings(left: &[u8], right: &[u8]) -> bool {
    normalized_template_digest(left) == normalized_template_digest(right)
}

fn normalized_template_digest(contents: &[u8]) -> Sha256Digest {
    let mut normalized = Vec::with_capacity(contents.len());
    let mut index = 0;
    while index < contents.len() {
        if contents[index] == b'\r' && contents.get(index + 1) == Some(&b'\n') {
            index += 1;
        }
        normalized.push(contents[index]);
        index += 1;
    }
    Sha256::digest(normalized)
}

type Sha256Digest = sha2::digest::Output<Sha256>;

/// Recognize only bytes previously emitted for this exact generated path.
fn matches_legacy_template(path: &str, contents: &[u8]) -> bool {
    let mut candidates = LEGACY_TEMPLATE_DIGESTS
        .iter()
        .filter(|record| record.path == path);
    let digest = format!("{:x}", normalized_template_digest(contents));
    candidates.any(|record| record.sha256 == digest)
}

fn plan_rule_backup(
    target: &Path,
    existing: &[u8],
) -> Result<Option<PlannedRuleBackup>, InitError> {
    let digest = format!("{:x}", Sha256::digest(existing));
    let backup = target.with_file_name(format!(
        "{}.{digest}.bak",
        target.file_name().unwrap_or_default().to_string_lossy()
    ));
    match read_if_exists(&backup)? {
        None => Ok(Some(PlannedRuleBackup {
            path: backup,
            contents: existing.to_vec(),
        })),
        Some(previous) if previous.as_bytes() == existing => Ok(None),
        Some(_) => Err(InitError::UnwritableTarget {
            path: backup,
            reason: "existing rule backup differs; resolve it before replacing the rule"
                .to_string(),
        }),
    }
}

/// Describe the files a fresh Claude rules installation would write.
pub fn planned() -> Installed {
    Installed {
        written: TEMPLATES
            .iter()
            .map(|(relative, _)| (*relative).to_string())
            .collect(),
        ..Installed::default()
    }
}

/// Describe the file a fresh Codex guidance installation would write.
pub fn planned_agents_md() -> Installed {
    Installed {
        written: vec![AGENTS_FILE.to_string()],
        ..Installed::default()
    }
}

/// Write the shipped templates under `.claude/rules`.
///
/// A file whose contents already match the template is reported as unchanged. A
/// file that differs is backed up once beside the rule and replaced with the
/// current shipped template.
pub fn install(root: &Path) -> Result<Installed, String> {
    install_transaction(root, InitAgent::Claude).map_err(|error| error.to_string())
}

/// Write every template concatenated into `AGENTS.md`, preserving an edited file.
///
/// Codex loads one repository document and has no `paths:` mechanism, so the
/// standards cannot be lazily scoped the way `.claude/rules/` scopes them for
/// Claude Code. The entry document leads and the path-scoped templates follow in
/// [`TEMPLATES`] order. Per-template `paths:` frontmatter is stripped, because it
/// is Claude-specific metadata that would both render as stray YAML and imply a
/// lazy-loading behavior this file does not have.
///
/// An existing `AGENTS.md` is never overwritten: it is reported as kept so
/// repository-authored guidance remains intact.
pub fn install_agents_md(root: &Path) -> Result<Installed, String> {
    install_transaction(root, InitAgent::Codex).map_err(|error| error.to_string())
}

/// Merge the compact Pi entry document into the repository guidance file.
pub fn install_pi_guidance(root: &Path) -> Result<Installed, String> {
    install_transaction(root, InitAgent::Pi).map_err(|error| error.to_string())
}

/// Install only the guidance files of the selected agent, without hooks.
pub fn install_guidance(root: &Path, agent: InitAgent) -> Result<Installed, InitError> {
    install_transaction(root, agent)
}

/// Apply guidance files only after every destination has passed preflight.
fn install_transaction(root: &Path, agent: InitAgent) -> Result<Installed, InitError> {
    let targets = target_paths(root, agent);
    let target_refs: Vec<&Path> = targets.iter().map(PathBuf::as_path).collect();
    preflight_targets(root, &target_refs)?;
    preflight_file_targets(&target_refs)?;
    let (planned, mut outcome) = plan(root, agent)?;
    let changes = select_changes(root, into_planned_writes(root, planned))?;
    outcome.files_changed = labels(&changes);
    stage_and_commit(changes)?;
    Ok(outcome)
}

/// Number of lines in the rendered `AGENTS.md`, so the CLI can state the cost of
/// inlining every standard without re-deriving it.
pub fn agents_document_lines() -> usize {
    agents_document().lines().count()
}

/// Preamble correcting the entry document's Claude-specific loading claim.
///
/// The entry template tells the reader that language rules live in
/// `.claude/rules/` and load on demand. That is true for Claude Code and false
/// here, so the concatenated document opens by saying what it actually is
/// instead of leaving a reader to trust a lazy-loading promise nothing keeps.
const AGENTS_PREAMBLE: &str = "<!-- Generated by `lgtm init --rules-only --agent codex`. -->\n\nEvery standard below is inlined because this agent has no path-scoped rule\nloading. Sections that name `.claude/rules/` describe the Claude Code layout,\nnot this file: here the rules are already present and always in context. Apply\nthe section matching the file you are editing.\n";

/// Concatenate every template into the single Codex guidance document.
pub(super) fn agents_document() -> String {
    let mut document = AGENTS_PREAMBLE.to_string();
    for (_, contents) in TEMPLATES {
        document.push_str("\n---\n\n");
        document.push_str(strip_frontmatter(contents).trim_end());
        document.push('\n');
    }
    document
}

/// Remove a leading `---`-delimited YAML frontmatter block, if present.
///
/// Returns the input unchanged when it does not open with a frontmatter block or
/// when the block is unterminated, so a malformed template degrades to being
/// included verbatim rather than being silently truncated.
fn strip_frontmatter(contents: &str) -> &str {
    crate::policy::frontmatter::body(contents)
        .map(|body| body.trim_start_matches(['\n', '\r']))
        .unwrap_or(contents)
}

#[cfg(test)]
#[path = "rules/tests.rs"]
mod tests;
