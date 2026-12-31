//! End-to-end coverage for the complete plain-init rules installation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use lgtm::policy::frontmatter::{RULE_DOCUMENT_SOURCES, body};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

mod common;
use common::{TempRepo, bounded_output};

/// Rule documents one install writes below `.claude/rules`.
const RULE_COUNT: usize = 34;
/// Antigravity cuts off rule files at this size, so each must stay below it.
const MAX_RULE_BYTES: usize = 24_000;

fn run_init(repo: &TempRepo, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(args)
        .env("HOME", repo.path())
        .current_dir(repo.path())
        .output()
        .expect("lgtm init should execute")
}

fn rule_files(repo: &TempRepo) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    collect_files(
        &repo.path().join(".claude/rules"),
        Path::new(""),
        &mut files,
    );
    files
}

fn collect_files(root: &Path, relative: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
    let directory = root.join(relative);
    for entry in std::fs::read_dir(directory).expect("rules directory should be readable") {
        let entry = entry.expect("rules entry should be readable");
        let path = relative.join(entry.file_name());
        if entry
            .file_type()
            .expect("rules entry type should be readable")
            .is_dir()
        {
            collect_files(root, &path, files);
        } else {
            files.insert(
                path,
                std::fs::read(root.join(relative).join(entry.file_name()))
                    .expect("rule file should be readable"),
            );
        }
    }
}

#[test]
fn plain_init_installs_complete_rules_and_hooks_idempotently() {
    let plain = TempRepo::new();
    plain.write("requirements.txt", "pytest\n");

    let first = run_init(&plain, &["init", "--accept-guesses"]);
    assert!(first.status.success(), "plain init must succeed");
    assert!(
        plain.exists(".claude/settings.json"),
        "hooks must be registered"
    );
    let first_rules = rule_files(&plain);
    assert!(first_rules.contains_key(Path::new("standards.md")));
    assert!(first_rules.contains_key(Path::new("patterns/core.md")));
    assert!(
        first_rules.len() > 2,
        "all rule and pattern files must land"
    );
    for (path, contents) in &first_rules {
        let contents = std::str::from_utf8(contents).expect("rule template must be UTF-8");
        let frontmatter = contents
            .strip_prefix("---\n")
            .and_then(|contents| contents.split_once("\n---\n"))
            .map(|(frontmatter, _)| frontmatter)
            .expect("installed rule must have frontmatter");
        assert!(
            frontmatter
                .lines()
                .any(|line| line.starts_with("description: ")),
            "{} must have a loader-compatible description",
            path.display()
        );
    }
    let first_text = String::from_utf8_lossy(&first.stdout);
    assert!(first_text.contains("rule files: written"));
    assert!(first_text.contains(".claude/rules/standards.md"));
    assert!(first_text.contains(".claude/rules/patterns/core.md"));

    let second = run_init(&plain, &["init", "--accept-guesses"]);
    assert!(
        second.status.success(),
        "re-running plain init must succeed"
    );
    assert_eq!(
        first_rules,
        rule_files(&plain),
        "plain init must be byte-idempotent"
    );

    let rules_only = TempRepo::new();
    let rules_only_output = run_init(&rules_only, &["init", "--rules-only"]);
    assert!(
        rules_only_output.status.success(),
        "rules-only init must succeed"
    );
    assert!(!rules_only.exists(".claude/settings.json"));
    assert!(
        rule_files(&rules_only)
            .keys()
            .all(|path| first_rules.contains_key(path))
    );
}

#[test]
fn plain_init_dry_run_reports_rules_without_writing() {
    let repo = TempRepo::new();
    let output = run_init(&repo, &["init", "--dry-run"]);
    assert!(output.status.success(), "dry-run init must succeed");
    assert!(String::from_utf8_lossy(&output.stdout).contains("rule files: planned"));
    assert!(!repo.exists(".claude/rules"));
    assert!(!repo.exists(".claude/settings.json"));
}

#[test]
fn plain_init_dry_run_classifies_existing_rule_files() {
    let repo = TempRepo::new();
    let fresh = run_init(&repo, &["init", "--dry-run"]);
    let fresh_text = String::from_utf8_lossy(&fresh.stdout);
    assert!(fresh.status.success(), "fresh dry-run must succeed");
    assert!(fresh_text.contains("rule files: planned 34"));

    let installed = run_init(&repo, &["init", "--accept-guesses"]);
    assert!(installed.status.success(), "initial init must succeed");

    let unchanged = run_init(&repo, &["init", "--dry-run"]);
    let unchanged_text = String::from_utf8_lossy(&unchanged.stdout);
    assert!(unchanged.status.success(), "unchanged dry-run must succeed");
    assert!(unchanged_text.contains("rule files: planned 0"));
    assert!(unchanged_text.contains("rule files unchanged: 34"));
    assert!(!unchanged_text.contains("rule kept (locally edited):"));

    repo.write(".claude/rules/patterns/core.md", "locally edited\n");
    let edited = run_init(&repo, &["init", "--dry-run"]);
    let edited_text = String::from_utf8_lossy(&edited.stdout);
    assert!(edited.status.success(), "edited dry-run must succeed");
    assert!(edited_text.contains("rule files: planned 1"));
    assert!(edited_text.contains("rule files unchanged: 33"));
    assert!(!edited_text.contains("rule kept (locally edited):"));
    assert_eq!(
        repo.read(".claude/rules/patterns/core.md"),
        "locally edited\n"
    );
}

/// A symlinked rules directory must be rejected before init creates any file.
#[cfg(unix)]
#[test]
fn plain_init_rejects_a_symlinked_rules_directory_without_external_writes() {
    let repo = TempRepo::new();
    let outside = TempRepo::new();
    std::fs::create_dir_all(repo.path().join(".claude")).expect("Claude directory");
    std::os::unix::fs::symlink(outside.path(), repo.path().join(".claude/rules"))
        .expect("rules symlink");

    let output = run_init(&repo, &["init"]);
    assert!(!output.status.success(), "symlinked rules must fail init");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("symlink"),
        "failure must explain the symlink refusal"
    );
    assert!(!repo.exists(".lgtm/config.json"));
    assert!(!repo.exists(".claude/settings.json"));
    assert!(!outside.exists("standards.md"));
}

/// An unwritable rule destination must fail preflight before config or hooks commit.
#[test]
fn plain_init_rejects_a_non_file_rule_destination_without_partial_init() {
    let repo = TempRepo::new();
    std::fs::create_dir_all(repo.path().join(".claude/rules/standards.md"))
        .expect("rule destination directory");

    let output = run_init(&repo, &["init"]);
    assert!(
        !output.status.success(),
        "invalid rule destination must fail init"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not writable"),
        "failure must explain the destination type"
    );
    assert!(!repo.exists(".lgtm/config.json"));
    assert!(!repo.exists(".claude/settings.json"));
}

/// One `--rules-only` selection and the project guidance it owns.
struct RulesOnlyMode {
    agent: Option<&'static str>,
    has_catalog: bool,
    has_entry: bool,
    /// The top-directory manifest entry, when the mode writes a manifest.
    manifest_top: Option<fn() -> Value>,
}

const RULES_ONLY_MODES: [RulesOnlyMode; 5] = [
    RulesOnlyMode {
        agent: None,
        has_catalog: true,
        has_entry: true,
        manifest_top: Some(top_without_entry_rule),
    },
    RulesOnlyMode {
        agent: Some("claude"),
        has_catalog: true,
        has_entry: false,
        manifest_top: None,
    },
    RulesOnlyMode {
        agent: Some("pi"),
        has_catalog: true,
        has_entry: true,
        manifest_top: None,
    },
    RulesOnlyMode {
        agent: Some("antigravity"),
        has_catalog: true,
        has_entry: false,
        manifest_top: Some(top_with_entry_rule),
    },
    RulesOnlyMode {
        agent: Some("codex"),
        has_catalog: false,
        has_entry: true,
        manifest_top: None,
    },
];

fn top_with_entry_rule() -> Value {
    json!({"path": ".claude/rules"})
}

fn top_without_entry_rule() -> Value {
    json!({"path": ".claude/rules", "exclude": ["standards.md"]})
}

fn manifest(top: Value) -> Value {
    json!({"entries": [top, {"path": ".claude/rules/patterns"}]})
}

fn init_args(agent: Option<&'static str>, flags: &[&'static str]) -> Vec<&'static str> {
    let mut args = vec!["init"];
    if let Some(agent) = agent {
        args.extend(["--agent", agent]);
    }
    args.extend(flags);
    args
}

/// Run init with a HOME outside the project, so each can be checked alone.
fn run_isolated(repo: &TempRepo, home: &TempRepo, args: &[&str]) -> Output {
    bounded_output(
        Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(args)
            .env("HOME", home.path())
            .current_dir(repo.path()),
    )
}

fn succeed(repo: &TempRepo, home: &TempRepo, args: &[&str]) -> String {
    let output = run_isolated(repo, home, args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).expect("init report should be UTF-8")
}

/// Map each embedded rule to its path below `.claude/rules`.
fn embedded_catalog() -> BTreeMap<PathBuf, Vec<u8>> {
    RULE_DOCUMENT_SOURCES
        .iter()
        .map(|(source, contents)| {
            let relative = match *source {
                "templates/claude-rules/CLAUDE.md" => "standards.md",
                source => source
                    .strip_prefix("templates/claude-rules/rules/")
                    .expect("embedded rule should live in the rules template directory"),
            };
            (PathBuf::from(relative), contents.as_bytes().to_vec())
        })
        .collect()
}

/// Compare names before bytes, so a failure does not print the whole catalog.
fn assert_catalog_installed(repo: &TempRepo, context: &str) {
    let (installed, embedded) = (rule_files(repo), embedded_catalog());
    assert!(
        installed.keys().eq(embedded.keys()),
        "{context}: {:?}",
        installed.keys()
    );
    for (path, contents) in &embedded {
        assert!(
            installed[path] == *contents,
            "{context}: {} differs from its embedded source",
            path.display()
        );
    }
}

/// Everything below `root`: directories, link targets, file bytes and modes.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).expect("snapshot directory should be readable") {
            let path = entry.expect("snapshot entry should be readable").path();
            let metadata = path
                .symlink_metadata()
                .expect("snapshot metadata should be readable");
            let state = if metadata.is_symlink() {
                let target = std::fs::read_link(&path).expect("link should be readable");
                format!("link {}", target.display())
            } else if metadata.is_dir() {
                pending.push(path.clone());
                "directory".to_string()
            } else {
                let bytes = std::fs::read(&path).expect("snapshot file should be readable");
                format!("file {:x}", Sha256::digest(bytes))
            };
            found.insert(path, format!("{state} {:?}", metadata.permissions()));
        }
    }
    found
}

/// Project files by relative path, for exact inventory checks.
fn project_files(repo: &TempRepo) -> BTreeSet<PathBuf> {
    let mut files = BTreeMap::new();
    collect_files(repo.path(), Path::new(""), &mut files);
    files.into_keys().collect()
}

#[test]
fn installed_rules_match_the_embedded_catalog_below_the_size_limit() {
    let (repo, home) = (TempRepo::new(), TempRepo::new());
    succeed(&repo, &home, &["init"]);

    assert_catalog_installed(&repo, "bare init");
    let installed = rule_files(&repo);
    assert_eq!(installed.len(), RULE_COUNT);
    let patterns = installed.keys().filter(|path| path.starts_with("patterns"));
    assert_eq!(patterns.count(), 8);
    for (path, contents) in &installed {
        assert!(
            contents.len() < MAX_RULE_BYTES,
            "{} has {} bytes",
            path.display(),
            contents.len()
        );
    }
}

#[test]
fn preview_counts_only_the_catalog_and_labels_shared_guidance() {
    let (repo, home) = (TempRepo::new(), TempRepo::new());
    let fresh = succeed(&repo, &home, &["init", "--dry-run"]);
    assert_lines(
        &fresh,
        &[
            "rule files: planned 34",
            "AGENTS.md: planned (new)",
            ".agents/rules.json: planned (new)",
        ],
    );

    succeed(&repo, &home, &["init"]);
    let unchanged = succeed(&repo, &home, &["init", "--dry-run"]);
    assert_lines(
        &unchanged,
        &[
            "rule files: planned 0",
            "rule files unchanged: 34",
            "AGENTS.md: unchanged",
            ".agents/rules.json: unchanged",
        ],
    );
}

fn assert_lines(report: &str, expected: &[&str]) {
    for line in expected {
        assert!(
            report.lines().any(|actual| actual.trim() == *line),
            "missing {line:?} in:\n{report}"
        );
    }
}

#[test]
fn an_edited_rule_is_replaced_once_with_a_private_content_addressed_backup() {
    const EDITED: &str = "locally edited\n";
    let (repo, home) = (TempRepo::new(), TempRepo::new());
    let args = ["init", "--rules-only"];
    let fresh = succeed(&repo, &home, &args);
    assert_lines(
        &fresh,
        &[
            "written: 34",
            "AGENTS.md: written",
            ".agents/rules.json: written",
        ],
    );

    repo.write(".claude/rules/patterns/core.md", EDITED);
    let edited = succeed(&repo, &home, &args);
    assert_lines(
        &edited,
        &[
            "written: 0",
            "updated: 1",
            "unchanged: 33",
            "AGENTS.md: unchanged",
            ".agents/rules.json: unchanged",
        ],
    );
    let backup = format!(
        ".claude/rules/patterns/core.md.{:x}.bak",
        Sha256::digest(EDITED)
    );
    assert_eq!(repo.read(&backup), EDITED);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::metadata(repo.path().join(&backup)).expect("backup metadata");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }

    let repeated = succeed(&repo, &home, &args);
    assert_lines(&repeated, &["written: 0", "unchanged: 34"]);
    std::fs::remove_file(repo.path().join(&backup)).expect("backup should be removable");
    assert_catalog_installed(&repo, "after replacing the edit");
}

#[test]
fn every_rules_only_mode_writes_exactly_its_own_guidance() {
    for mode in RULES_ONLY_MODES {
        let (repo, home) = (TempRepo::new(), TempRepo::new());
        repo.write(".gitignore", "target/\n");
        let args = init_args(mode.agent, &["--rules-only"]);
        succeed(&repo, &home, &args);

        let mut expected = BTreeSet::from([PathBuf::from(".gitignore")]);
        if mode.has_catalog {
            let rules = Path::new(".claude/rules");
            expected.extend(embedded_catalog().keys().map(|path| rules.join(path)));
            assert_catalog_installed(&repo, &format!("{args:?}"));
        }
        if mode.has_entry {
            expected.insert(PathBuf::from("AGENTS.md"));
            assert_entry_document(&repo.read("AGENTS.md"), mode.agent);
        }
        if let Some(top) = mode.manifest_top {
            expected.insert(PathBuf::from(".agents/rules.json"));
            assert_eq!(repo.read_json(".agents/rules.json"), manifest(top()));
        }
        assert_eq!(project_files(&repo), expected, "{args:?}");
        assert_eq!(repo.read(".gitignore"), "target/\n", "{args:?}");
        for personal in [".claude", ".codex", ".gemini", ".pi/agent/settings.json"] {
            assert!(!home.exists(personal), "{args:?} wrote {personal}");
        }

        let before = snapshot(repo.path());
        succeed(&repo, &home, &args);
        assert_eq!(before, snapshot(repo.path()), "{args:?} must be idempotent");
    }
}

/// Codex gets every rule body inline; Pi gets one compact managed block.
fn assert_entry_document(document: &str, agent: Option<&str>) {
    let is_managed = document.contains("<!-- lgtm-pi-guidance:start -->");
    if agent != Some("codex") {
        assert!(is_managed, "{agent:?} must use the managed entry block");
        return;
    }
    assert!(!is_managed, "Codex must not use the Pi entry block");
    for (source, contents) in RULE_DOCUMENT_SOURCES {
        let body = body(contents).expect("embedded rule should have a body");
        assert!(document.contains(body.trim()), "{source} must be inlined");
    }
}

#[test]
fn antigravity_leaves_the_entry_rule_to_an_existing_managed_agents_md() {
    let args = init_args(Some("antigravity"), &["--rules-only"]);

    let (managed, home) = (TempRepo::new(), TempRepo::new());
    succeed(&managed, &home, &init_args(Some("pi"), &["--rules-only"]));
    let entry = managed.read("AGENTS.md");
    succeed(&managed, &home, &args);
    assert_eq!(managed.read("AGENTS.md"), entry);
    assert_eq!(
        managed.read_json(".agents/rules.json"),
        manifest(top_without_entry_rule())
    );

    let (owned, home) = (TempRepo::new(), TempRepo::new());
    owned.write("AGENTS.md", "# Owner guidance\n");
    succeed(&owned, &home, &args);
    assert_eq!(owned.read("AGENTS.md"), "# Owner guidance\n");
    assert_eq!(
        owned.read_json(".agents/rules.json"),
        manifest(top_with_entry_rule())
    );
}

/// `--rules-only` has no preview of its own: the combination is refused, and the
/// full preview of the same selection must not write either.
#[test]
fn previews_never_change_the_project_or_home() {
    for mode in RULES_ONLY_MODES {
        let (repo, home) = (TempRepo::new(), TempRepo::new());
        repo.write(".gitignore", "target/\n");
        assert_preview_is_read_only(&repo, &home, mode.agent);

        succeed(&repo, &home, &init_args(mode.agent, &["--rules-only"]));
        if mode.has_catalog {
            repo.write(".claude/rules/rust.md", "locally edited\n");
        }
        assert_preview_is_read_only(&repo, &home, mode.agent);
    }
}

fn assert_preview_is_read_only(repo: &TempRepo, home: &TempRepo, agent: Option<&'static str>) {
    let before = (snapshot(repo.path()), snapshot(home.path()));
    succeed(repo, home, &init_args(agent, &["--dry-run"]));
    let refused = run_isolated(
        repo,
        home,
        &init_args(agent, &["--rules-only", "--dry-run"]),
    );
    assert!(!refused.status.success(), "{agent:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("cannot be used with"),
        "{agent:?}: {refused:?}"
    );
    let after = (snapshot(repo.path()), snapshot(home.path()));
    assert_eq!(before, after, "{agent:?} preview must not write");
}

/// What occupies a selected guidance destination before init runs.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
enum Obstacle {
    MalformedJson,
    Symlink,
    Directory,
}

#[cfg(unix)]
impl Obstacle {
    fn place(self, repo: &TempRepo, relative: &str) {
        let target = repo.path().join(relative);
        let parent = target.parent().expect("destination should have a parent");
        std::fs::create_dir_all(parent).expect("destination parent should be creatable");
        match self {
            Self::MalformedJson => repo.write(relative, "{\"entries\": ["),
            Self::Symlink => {
                repo.write("owner-file", "{}\n");
                std::os::unix::fs::symlink(repo.path().join("owner-file"), &target)
                    .expect("destination symlink should be creatable");
            }
            Self::Directory => {
                std::fs::create_dir(&target).expect("destination directory should be creatable");
            }
        }
    }

    fn expected_error(self) -> &'static str {
        match self {
            Self::MalformedJson => "malformed",
            Self::Symlink => "symlink",
            Self::Directory => "not writable",
        }
    }
}

#[cfg(unix)]
#[test]
fn an_invalid_selected_destination_fails_without_any_write() {
    use Obstacle::{Directory, MalformedJson, Symlink};
    const RULE: &str = ".claude/rules/standards.md";
    const BRIDGE: &str = ".agents/rules.json";
    let cases: &[(Option<&str>, &str, &[Obstacle])] = &[
        (None, BRIDGE, &[MalformedJson, Symlink, Directory]),
        (None, "AGENTS.md", &[Symlink, Directory]),
        (None, RULE, &[Symlink, Directory]),
        (Some("claude"), RULE, &[Symlink, Directory]),
        (Some("pi"), RULE, &[Symlink, Directory]),
        (Some("pi"), "AGENTS.md", &[Symlink, Directory]),
        (Some("antigravity"), RULE, &[Symlink, Directory]),
        (
            Some("antigravity"),
            BRIDGE,
            &[MalformedJson, Symlink, Directory],
        ),
        (Some("codex"), "AGENTS.md", &[Symlink, Directory]),
    ];
    for (agent, relative, obstacles) in cases {
        for obstacle in *obstacles {
            let (repo, home) = (TempRepo::new(), TempRepo::new());
            obstacle.place(&repo, relative);
            let before = (snapshot(repo.path()), snapshot(home.path()));
            for flag in ["--rules-only", "--dry-run"] {
                let args = init_args(*agent, &[flag]);
                let context = format!("{args:?} with {obstacle:?} at {relative}");
                let output = run_isolated(&repo, &home, &args);
                assert!(!output.status.success(), "{context}");
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(stderr.contains(relative), "{context}: {stderr}");
                assert!(
                    stderr.contains(obstacle.expected_error()),
                    "{context}: {stderr}"
                );
                let after = (snapshot(repo.path()), snapshot(home.path()));
                assert_eq!(before, after, "{context}");
            }
        }
    }
}

const BRIDGE: &str = ".agents/rules.json";
const REGISTRY: &str = ".local/state/lgtm/pi-installations";

/// Every args vector must fail with `reason` and leave both trees unchanged.
#[track_caller]
fn assert_refused(repo: &TempRepo, home: &TempRepo, args: &[&str], reason: &str) {
    let before = (snapshot(repo.path()), snapshot(home.path()));
    let output = run_isolated(repo, home, args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
    assert!(stderr.contains(reason), "{args:?}: {stderr}");
    let after = (snapshot(repo.path()), snapshot(home.path()));
    assert!(before == after, "{args:?} must not write");
}

#[test]
fn an_ignore_file_that_grows_past_the_read_cap_is_refused_before_any_write() {
    const READ_CAP: usize = 262_144;
    const GROWTH: usize = "**/.lgtm/evidence/\n".len();
    let ignore = |length: usize| format!("{}\n", "x".repeat(length - 1));
    for agent in [None, Some("claude")] {
        let (repo, home) = (TempRepo::new(), TempRepo::new());
        repo.write(".gitignore", &ignore(READ_CAP - GROWTH + 1));
        for flag in ["--dry-run", "--accept-guesses"] {
            let reason = "file exceeds maximum size: path=./.gitignore max_bytes=262144";
            assert_refused(&repo, &home, &init_args(agent, &[flag]), reason);
        }

        repo.write(".gitignore", &ignore(READ_CAP - GROWTH));
        for _ in 0..2 {
            succeed(&repo, &home, &init_args(agent, &["--accept-guesses"]));
            assert_eq!(repo.read(".gitignore").len(), READ_CAP);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_project_path_that_a_record_cannot_hold_is_refused_before_any_write() {
    use std::os::unix::ffi::OsStrExt;
    let (parent, home) = (TempRepo::new(), TempRepo::new());
    let root = parent
        .path()
        .join(std::ffi::OsStr::from_bytes(b"project-\xff"));
    std::fs::create_dir(&root).expect("non-UTF-8 directory");
    let before = (snapshot(parent.path()), snapshot(home.path()));
    for flag in ["--accept-guesses", "--rules-only", "--dry-run"] {
        let output = bounded_output(
            Command::new(env!("CARGO_BIN_EXE_lgtm"))
                .args(init_args(Some("antigravity"), &[flag]))
                .env("HOME", home.path())
                .current_dir(&root),
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{flag}: {stderr}");
        assert!(stderr.contains("UTF-8"), "{flag}: {stderr}");
        let after = (snapshot(parent.path()), snapshot(home.path()));
        assert!(before == after, "{flag} must not write");
    }
}

#[test]
fn a_bad_same_key_record_stops_the_preview_and_the_install() {
    for agent in [None, Some("antigravity"), Some("claude")] {
        let (repo, home) = (TempRepo::new(), TempRepo::new());
        succeed(&repo, &home, &init_args(agent, &["--accept-guesses"]));
        let registry = home.path().join(REGISTRY);
        let entry = std::fs::read_dir(&registry).expect("registry").next();
        let record = entry.expect("record").expect("entry").path();
        let relative = record.strip_prefix(home.path()).expect("below HOME");
        let relative = relative.to_str().expect("UTF-8 record path");
        let mut mismatched = home.read_json(relative);
        mismatched["target"] = json!("/elsewhere/AGENTS.md");
        repo.write(".claude/rules/rust.md", "locally edited\n");
        for (contents, reason) in [
            ("{".to_string(), "invalid Pi installation"),
            (mismatched.to_string(), "describes a different installation"),
        ] {
            home.write(relative, &contents);
            for flag in ["--dry-run", "--accept-guesses"] {
                assert_refused(&repo, &home, &init_args(agent, &[flag]), reason);
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn a_linked_registry_stops_the_preview_and_the_install() {
    let (repo, home) = (TempRepo::new(), TempRepo::new());
    std::fs::create_dir_all(home.path().join(".local/state/lgtm")).expect("state");
    std::fs::create_dir(home.path().join("elsewhere")).expect("link target");
    std::os::unix::fs::symlink(home.path().join("elsewhere"), home.path().join(REGISTRY))
        .expect("link");
    for flag in ["--dry-run", "--accept-guesses", "--rules-only"] {
        assert_refused(&repo, &home, &init_args(None, &[flag]), "symlink");
    }
}

/// Whether this process is really refused a new entry in `directory`. Any probe
/// that it could create is removed again.
#[cfg(unix)]
fn is_creation_denied(directory: &Path) -> bool {
    let probe = directory.join(format!("probe-{}", std::process::id()));
    match std::fs::create_dir(&probe) {
        Ok(()) => {
            std::fs::remove_dir(&probe).expect("probe should be removable");
            false
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => true,
        Err(error) => panic!("probe {}: {error}", probe.display()),
    }
}

#[cfg(unix)]
#[test]
fn a_late_registration_failure_lists_the_installed_files_and_how_to_retry() {
    use std::os::unix::fs::PermissionsExt;
    for (agent, flag, config) in [
        (None, "--accept-guesses", true),
        (Some("antigravity"), "--accept-guesses", true),
        (Some("antigravity"), "--rules-only", false),
    ] {
        let (repo, home) = (TempRepo::new(), TempRepo::new());
        repo.write(".claude/rules/rust.md", "locally edited\n");
        let state = home.path().join(".local/state/lgtm");
        std::fs::create_dir_all(&state).expect("state directory");
        let set_mode = |mode| {
            std::fs::set_permissions(&state, std::fs::Permissions::from_mode(mode)).expect("chmod");
        };
        let before = project_files(&repo);
        let args = init_args(agent, &[flag]);

        set_mode(0o500);
        let is_denied = is_creation_denied(&state);
        let output = is_denied.then(|| run_isolated(&repo, &home, &args));
        set_mode(0o700);
        // A process that may write anyway cannot show this failure. The unit
        // tests of the registration cover it without relying on permissions.
        let Some(output) = output else {
            return;
        };

        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(REGISTRY), "{args:?}: {stderr}");
        assert!(
            stderr.contains("rerun") && stderr.contains("lgtm init"),
            "{stderr}"
        );
        let mut installed: BTreeSet<_> = project_files(&repo);
        installed.retain(|path| !before.contains(path));
        installed.insert(PathBuf::from(".claude/rules/rust.md"));
        assert_eq!(installed.contains(Path::new(".lgtm/config.json")), config);
        let (_, kept) = stderr.split_once("kept: ").expect("list of kept files");
        let (kept, _) = kept.split_once("; ").expect("end of the list");
        let kept: BTreeSet<_> = kept.split(", ").map(PathBuf::from).collect();
        assert_eq!(kept, installed, "{args:?}");
        succeed(&repo, &home, &args);
    }
}

#[test]
fn a_conflicting_owner_standards_route_is_reported_and_kept() {
    let direct = json!({"path": "./.claude/rules/standards.md"});
    let filtered = json!({"path": ".claude/rules", "include_only": ["standards.md", "rust.md"]});
    let runs: [&[&str]; 3] = [&["--accept-guesses"], &["--dry-run"], &["--rules-only"]];
    for (entry, reason) in [
        (direct, "routes directly to"),
        (filtered, "has an include_only filter that names"),
    ] {
        let expected = format!(
            "rules.json entries[0] {reason} standards.md; LGTM kept the entry. \
             LGTM excludes standards.md because the managed AGENTS.md block supplies it; \
             Antigravity may load standards.md twice."
        );
        for first in runs {
            let (repo, home) = (TempRepo::new(), TempRepo::new());
            repo.write(BRIDGE, &json!({"entries": [entry]}).to_string());
            // The second run finds a manifest that needs no change.
            let mut previous = None;
            for _ in 0..2 {
                let stdout = succeed(&repo, &home, &[&["init"], first].concat());
                let warning = stdout
                    .lines()
                    .find(|line| line.contains("standards.md twice"));
                let warning = warning.unwrap_or_else(|| panic!("{first:?}: {stdout}"));
                assert!(warning.contains("warning: "), "{first:?}: {warning}");
                assert!(warning.ends_with(&expected), "{first:?}: {warning}");
                let bytes = repo.read(BRIDGE);
                assert!(previous.is_none_or(|previous| previous == bytes));
                previous = Some(bytes);
            }
            let kept = repo.read_json(BRIDGE)["entries"][0].clone();
            for (field, value) in entry.as_object().expect("entry") {
                assert_eq!(&kept[field], value, "{first:?}");
            }
        }
    }
}

#[test]
fn an_owner_standards_route_is_not_reported_when_nothing_else_supplies_the_entry() {
    let (repo, home) = (TempRepo::new(), TempRepo::new());
    let direct = json!({"entries": [{"path": ".claude/rules/standards.md"}]});
    repo.write(BRIDGE, &direct.to_string());
    let args = init_args(Some("antigravity"), &["--rules-only"]);
    let stdout = succeed(&repo, &home, &args);
    assert!(!stdout.contains("standards.md twice"), "{stdout}");

    let (repo, home) = (TempRepo::new(), TempRepo::new());
    let omitted = json!({"entries": [{"path": ".claude/rules", "include_only": ["rust.md"]}]});
    repo.write(BRIDGE, &omitted.to_string());
    let stdout = succeed(&repo, &home, &init_args(None, &["--accept-guesses"]));
    assert!(!stdout.contains("standards.md twice"), "{stdout}");
}

/// Each `AGENTS.md` that only looks like it supplies the entry rule, and each
/// that does, by whether the bridge may exclude `standards.md`.
fn entry_documents() -> Vec<(&'static str, String, bool)> {
    const START: &str = "<!-- lgtm-pi-guidance:start -->";
    const END: &str = "<!-- lgtm-pi-guidance:end -->";
    const MARKER: &str = "<!-- lgtm-entry-document: standards-v1 -->";
    let (repo, home) = (TempRepo::new(), TempRepo::new());
    succeed(&repo, &home, &init_args(Some("pi"), &["--rules-only"]));
    let current = repo.read("AGENTS.md");
    let interior = current.trim().strip_prefix(START).expect("start marker");
    let interior = interior.strip_suffix(END).expect("end marker").trim();
    let (_, template) = RULE_DOCUMENT_SOURCES
        .iter()
        .find(|(source, _)| source.ends_with("claude-rules/CLAUDE.md"))
        .expect("entry template");
    // Releases through v0.16.0 wrote the template body without a new layout.
    let legacy = body(template).expect("template body").trim();
    assert_ne!(legacy, interior);
    let block = |text: &str| format!("{START}\n{text}\n{END}\n");
    let truncated = &interior[..interior.len() / 2];
    assert!(truncated.contains(MARKER));
    vec![
        ("empty file", String::new(), false),
        ("no block", interior.to_string(), false),
        ("touching markers", format!("{START}{END}\n"), false),
        ("blank block", block(" \n\t"), false),
        ("marker only", block(MARKER), false),
        ("comment only", block("<!-- owner note -->"), false),
        ("heading only", block("# Engineering Standards"), false),
        (
            "marker and prose",
            block(&format!("{MARKER}\nOwner text.")),
            false,
        ),
        ("truncated", block(truncated), false),
        (
            "extra line",
            block(&format!("{interior}\nOwner text.")),
            false,
        ),
        ("current", current.clone(), true),
        ("legacy", block(legacy), true),
        ("CRLF", current.replace('\n', "\r\n"), true),
        ("CRLF legacy", block(legacy).replace('\n', "\r\n"), true),
        (
            "owner text around",
            format!("Before.\n\n{current}\nAfter.\n"),
            true,
        ),
    ]
}

#[test]
fn antigravity_excludes_the_entry_rule_only_beside_its_whole_text() {
    let args = init_args(Some("antigravity"), &["--rules-only"]);
    for (case, document, is_supplied) in entry_documents() {
        let top = [top_with_entry_rule, top_without_entry_rule][usize::from(is_supplied)];
        let (repo, home) = (TempRepo::new(), TempRepo::new());
        repo.write("AGENTS.md", &document);
        for _ in 0..2 {
            succeed(&repo, &home, &args);
            assert_eq!(repo.read_json(BRIDGE), manifest(top()), "{case}");
            assert_eq!(repo.read("AGENTS.md"), document, "{case}");
        }

        // An exclusion that the owner already has always stays.
        let owner = manifest(top_without_entry_rule()).to_string();
        repo.write(BRIDGE, &owner);
        succeed(&repo, &home, &args);
        assert_eq!(repo.read(BRIDGE), owner, "{case}");
    }
}

#[test]
fn a_mistyped_root_filter_stops_a_rules_only_install() {
    for (manifest, field) in [
        (json!({"exclude": false}), "exclude"),
        (json!({"exclude": ["ok", 1]}), "exclude"),
        (json!({"include_only": null}), "include_only"),
        (json!({"include_only": "a.md"}), "include_only"),
    ] {
        let (repo, home) = (TempRepo::new(), TempRepo::new());
        repo.write(BRIDGE, &manifest.to_string());
        for agent in [None, Some("antigravity")] {
            let args = init_args(agent, &["--rules-only"]);
            assert_refused(&repo, &home, &args, &format!("field={field} "));
        }
    }

    let (repo, home) = (TempRepo::new(), TempRepo::new());
    let owner = json!({"exclude": ["a.md"], "include_only": [], "custom": {"exclude": false}});
    repo.write(BRIDGE, &owner.to_string());
    let mut expected = owner;
    expected["entries"] = manifest(top_without_entry_rule())["entries"].clone();
    for _ in 0..2 {
        succeed(&repo, &home, &init_args(None, &["--rules-only"]));
        assert_eq!(repo.read_json(BRIDGE), expected);
    }
}

#[cfg(unix)]
#[test]
fn a_project_reached_through_an_aliased_parent_has_one_resolved_record() {
    let (tree, home) = (TempRepo::new(), TempRepo::new());
    std::fs::create_dir_all(tree.path().join("real/project")).expect("project");
    std::os::unix::fs::symlink(tree.path().join("real"), tree.path().join("alias")).expect("alias");
    let resolved = std::fs::canonicalize(tree.path().join("real/project")).expect("project");
    for spelled in ["alias/project", "alias/project", "real/project"] {
        let directory = tree.path().join(spelled);
        let output = bounded_output(
            Command::new(env!("CARGO_BIN_EXE_lgtm"))
                .args(init_args(None, &["--accept-guesses"]))
                .env("HOME", home.path())
                .env("PWD", &directory)
                .current_dir(&directory),
        );
        assert!(output.status.success(), "{spelled}: {output:?}");
        assert_eq!(
            tree.read_json("real/project/.agents/rules.json"),
            manifest(top_without_entry_rule())
        );
        let records: Vec<_> = std::fs::read_dir(home.path().join(REGISTRY))
            .expect("registry")
            .map(|entry| entry.expect("entry").path())
            .collect();
        assert_eq!(records.len(), 1, "{spelled}");
        let text = std::fs::read_to_string(&records[0]).expect("record");
        let record: Value = serde_json::from_str(&text).expect("record JSON");
        assert_eq!(record["managed"]["root"], json!(resolved));
        assert_eq!(
            record["target"],
            json!(resolved.join(".pi/extensions/lgtm.ts"))
        );
    }
}

/// Flags of a full selection and of a guidance-only one.
const MODES: [&[&str]; 2] = [&[], &["--rules-only"]];

fn guidance_blocks(repo: &TempRepo) -> usize {
    repo.read("AGENTS.md")
        .matches("<!-- lgtm-pi-guidance:start -->")
        .count()
}

#[test]
fn pi_after_antigravity_is_refused_until_a_combined_init_removes_the_second_route() {
    const REASON: &str = "entries[0] can load standards.md alongside the managed AGENTS.md block; --agent pi cannot change this manifest. Run lgtm init for all project surfaces or lgtm init --rules-only for guidance only.";
    for first in MODES {
        for second in MODES {
            let context = format!("{first:?} then {second:?}");
            let (repo, home) = (TempRepo::new(), TempRepo::new());
            succeed(&repo, &home, &init_args(Some("antigravity"), first));
            assert_eq!(
                repo.read_json(".agents/rules.json"),
                manifest(top_with_entry_rule())
            );

            let pi = init_args(Some("pi"), second);
            assert_refused(&repo, &home, &pi, REASON);
            succeed(&repo, &home, &init_args(None, second));

            let repaired = repo.read(".agents/rules.json");
            assert_eq!(
                repo.read_json(".agents/rules.json"),
                manifest(top_without_entry_rule()),
                "{context}"
            );
            assert_eq!(guidance_blocks(&repo), 1, "{context}");
            let is_guidance_only = first == second && !second.is_empty();
            if is_guidance_only {
                for hooks in [".claude/settings.json", ".pi", ".lgtm"] {
                    assert!(!repo.exists(hooks), "{context}: {hooks}");
                }
            }
            succeed(&repo, &home, &pi);
            assert_eq!(repo.read(".agents/rules.json"), repaired, "{context}");
        }
    }
}

#[test]
fn antigravity_after_pi_leaves_the_standards_to_the_managed_entry() {
    for first in MODES {
        for second in MODES {
            let context = format!("{first:?} then {second:?}");
            let (repo, home) = (TempRepo::new(), TempRepo::new());
            succeed(&repo, &home, &init_args(Some("pi"), first));
            let entry = repo.read("AGENTS.md");

            succeed(&repo, &home, &init_args(Some("antigravity"), second));

            assert_eq!(repo.read("AGENTS.md"), entry, "{context}");
            assert_eq!(
                repo.read_json(".agents/rules.json"),
                manifest(top_without_entry_rule()),
                "{context}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn guidance_only_pi_reports_a_linked_manifest_without_following_it() {
    let args = init_args(Some("pi"), &["--rules-only"]);
    for link in [".agents/rules.json", ".agents"] {
        let (repo, home, owner) = (TempRepo::new(), TempRepo::new(), TempRepo::new());
        owner.write("rules.json", r#"{"entries":[{"path":".claude/rules"}]}"#);
        let (target, path) = match link {
            ".agents" => (owner.path().to_path_buf(), repo.path().join(link)),
            _ => (owner.path().join("rules.json"), repo.path().join(link)),
        };
        std::fs::create_dir_all(path.parent().expect("parent")).expect("link parent");
        std::os::unix::fs::symlink(&target, &path).expect("link");
        let before = snapshot(owner.path());

        let stdout = succeed(&repo, &home, &args);

        let note = "Could not check .agents/rules.json for duplicate standards; --agent pi left it unchanged.";
        assert_eq!(stdout.matches(note).count(), 1, "{link}: {stdout}");
        assert_eq!(std::fs::read_link(&path).expect("link stays"), target);
        assert!(before == snapshot(owner.path()), "{link}");
        assert_eq!(guidance_blocks(&repo), 1, "{link}");
    }
}
