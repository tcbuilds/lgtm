//! End-to-end coverage for home-scoped multi-harness initialization.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

mod common;
use common::TempRepo;

const MANIFEST: &str = ".gemini/config/rules.json";
const PI_EXTENSION: &str = ".pi/agent/extensions/lgtm.ts";
/// The largest existing file init reads, in bytes.
const READ_CAP: usize = 262_144;

fn run_with_home(cwd: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env_remove("LGTM_HOOK_BINARY")
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("PI_SUBAGENT_EXTRA_AGENT_DIRS")
        .output()
        .expect("global init should execute")
}

fn run_global_from(cwd: &TempRepo, home: &TempRepo, args: &[&str]) -> Output {
    run_with_home(cwd.path(), home.path(), args)
}

fn run_global(home: &TempRepo, args: &[&str]) -> Output {
    run_global_from(home, home, args)
}

#[test]
fn global_init_installs_every_supported_harness_under_home() {
    let home = TempRepo::new();

    let first = run_global(&home, &["init", "-g"]);
    assert!(
        first.status.success(),
        "global init failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(home.exists(".claude/settings.json"));
    assert!(home.exists(".claude/rules/standards.md"));
    assert!(home.exists(".claude/rules/patterns/core.md"));
    assert!(home.exists(".codex/hooks.json"));
    assert!(home.exists(".codex/AGENTS.md"));
    assert!(home.exists(".pi/agent/extensions/lgtm.ts"));
    assert!(!home.exists(".lgtm/config.json"));
    let pi_extension = home.read(".pi/agent/extensions/lgtm.ts");
    assert!(pi_extension.contains("// lgtm-pi-extension: v1"));
    assert!(pi_extension.contains("// lgtm-pi-scope: global"));
    assert!(pi_extension.contains("shell: false"));

    let claude = home.read_json(".claude/settings.json");
    assert!(claude["hooks"]["SessionStart"].is_array());
    assert!(claude["hooks"]["Stop"].is_array());
    let codex = home.read_json(".codex/hooks.json");
    assert!(codex["hooks"]["PermissionRequest"].is_array());
    assert!(codex["hooks"]["SubagentStop"].is_array());
    let agents = home.read(".codex/AGENTS.md");
    assert!(agents.contains("<!-- lgtm-global-guidance:start -->"));
    assert!(agents.contains("# Engineering Standards"));

    let settings_before = home.read(".claude/settings.json");
    let hooks_before = home.read(".codex/hooks.json");
    let agents_before = agents;
    let pi_before = pi_extension;
    let second = run_global(&home, &["init", "--global"]);
    assert!(second.status.success(), "global re-init must succeed");
    assert_eq!(settings_before, home.read(".claude/settings.json"));
    assert_eq!(hooks_before, home.read(".codex/hooks.json"));
    assert_eq!(agents_before, home.read(".codex/AGENTS.md"));
    assert_eq!(pi_before, home.read(".pi/agent/extensions/lgtm.ts"));
}

#[test]
fn global_init_uses_home_when_started_from_a_different_directory() {
    let home = TempRepo::new();
    let cwd = TempRepo::new();

    let output = run_global_from(&cwd, &home, &["init", "-g"]);

    assert!(output.status.success(), "global init should use HOME");
    assert!(home.exists(".claude/settings.json"));
    assert!(home.exists(".claude/rules/standards.md"));
    assert!(home.exists(".codex/hooks.json"));
    assert!(home.exists(".codex/AGENTS.md"));
    assert!(!cwd.exists(".claude"));
    assert!(!cwd.exists(".codex"));
    assert!(!cwd.exists(".lgtm"));
}

#[test]
fn global_init_preserves_existing_hooks_and_instruction_text() {
    let home = TempRepo::new();
    home.write(
        ".claude/settings.json",
        r#"{"permissions":{"allow":["Read"]}}"#,
    );
    home.write(
        ".codex/hooks.json",
        r#"{"description":"keep me","hooks":{"Stop":[{"hooks":[{"type":"command","command":"other"}]}]}}"#,
    );
    home.write(
        ".codex/AGENTS.md",
        "# Personal defaults\n\n- Keep this exact.\n",
    );
    let user_extension = "export default function userExtension() {}\n";
    home.write(".pi/agent/extensions/lgtm.ts", user_extension);

    let output = run_global(&home, &["init", "-g"]);
    assert!(output.status.success(), "global merge must succeed");
    assert_eq!(
        home.read_json(".claude/settings.json")["permissions"]["allow"],
        serde_json::json!(["Read"])
    );
    assert_eq!(
        home.read_json(".codex/hooks.json")["description"],
        "keep me"
    );
    let agents = home.read(".codex/AGENTS.md");
    assert!(agents.starts_with("# Personal defaults\n\n- Keep this exact.\n"));
    assert_eq!(agents.matches("lgtm-global-guidance:start").count(), 1);
    assert_eq!(home.read(".pi/agent/extensions/lgtm.ts"), user_extension);
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("preserved existing .pi/agent/extensions/lgtm.ts")
    );
}

#[test]
fn global_dry_run_reports_everything_without_writing() {
    let home = TempRepo::new();

    let output = run_global(&home, &["init", "-g", "--dry-run"]);
    assert!(output.status.success(), "global dry-run must succeed");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("lgtm global init complete"));
    assert!(stdout.contains("files planned:"));
    assert!(stdout.contains(".claude/settings.json"));
    assert!(stdout.contains(".codex/hooks.json"));
    assert!(stdout.contains(".codex/AGENTS.md"));
    assert!(stdout.contains(".pi/agent/extensions/lgtm.ts"));
    assert!(!home.exists(".claude"));
    assert!(!home.exists(".codex"));
    assert!(!home.exists(".pi"));
}

#[test]
fn global_init_rejects_agent_selection() {
    let home = TempRepo::new();
    let output = run_global(&home, &["init", "-g", "--agent", "codex"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be used with"));
    assert!(!home.exists(".codex"));
}

#[test]
fn global_init_requires_home() {
    let root = TempRepo::new();
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["init", "-g"])
        .current_dir(root.path())
        .env_remove("HOME")
        .output()
        .expect("global init should execute");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("HOME is missing or empty"));
}

/// Run a command that must succeed, and return its stdout.
fn succeed(cwd: &Path, home: &Path, args: &[&str]) -> String {
    let output = run_with_home(cwd, home, args);
    assert!(
        output.status.success(),
        "{args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("stdout is UTF-8")
}

/// A caller's repository, distinct from HOME, that global init must not touch.
fn caller_repository() -> TempRepo {
    let cwd = TempRepo::new();
    cwd.write(".git/HEAD", "ref: refs/heads/main\n");
    cwd.write("Cargo.toml", "[package]\nname = \"caller\"\n");
    cwd.write("AGENTS.md", "# Caller guidance\n");
    cwd
}

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Directory,
    Link(PathBuf),
    File(Vec<u8>),
}

/// Every path below a root with its permissions and content; links stay links.
type Snapshot = BTreeMap<PathBuf, (std::fs::Permissions, Node)>;

fn snapshot(root: &Path) -> Snapshot {
    let mut entries = Snapshot::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = std::fs::symlink_metadata(&path).expect("snapshot metadata");
        let node = if metadata.is_symlink() {
            Node::Link(std::fs::read_link(&path).expect("snapshot link"))
        } else if metadata.is_dir() {
            for entry in std::fs::read_dir(&path).expect("snapshot directory") {
                pending.push(entry.expect("snapshot entry").path());
            }
            Node::Directory
        } else {
            Node::File(std::fs::read(&path).expect("snapshot file"))
        };
        let relative = path.strip_prefix(root).expect("path below root");
        entries.insert(relative.to_path_buf(), (metadata.permissions(), node));
    }
    entries
}

/// Compare snapshots by path, so that a failure does not print file contents.
#[track_caller]
fn assert_untouched(root: &Path, before: &Snapshot, context: &str) {
    let after = snapshot(root);
    let paths: BTreeSet<&PathBuf> = before.keys().chain(after.keys()).collect();
    let changed: Vec<_> = paths
        .into_iter()
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(changed.is_empty(), "{context}: changed {changed:?}");
}

/// Files created or modified since `before`, relative to `home`.
fn changed_files(home: &Path, before: &Snapshot) -> BTreeSet<String> {
    snapshot(home)
        .into_iter()
        .filter(|(path, entry)| matches!(entry.1, Node::File(_)) && before.get(path) != Some(entry))
        .map(|(path, _)| path.to_str().expect("UTF-8 path").to_string())
        .collect()
}

/// The paths init reports on its `files planned` or `files written` line.
fn reported_files(stdout: &str, label: &str) -> BTreeSet<String> {
    let prefix = format!("  files {label}: ");
    stdout
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("no {label} files in {stdout}"))
        .split(", ")
        .map(str::to_string)
        .collect()
}

fn resolved_directory(home: &Path, relative: &str) -> String {
    let resolved = std::fs::canonicalize(home).expect("resolved home");
    let path = resolved.join(relative);
    path.to_str().expect("UTF-8 home").to_string()
}

fn top_entry(home: &Path) -> Value {
    json!({"path": resolved_directory(home, ".claude/rules"), "exclude": ["standards.md"]})
}

fn patterns_entry(home: &Path) -> Value {
    json!({"path": resolved_directory(home, ".claude/rules/patterns")})
}

#[test]
fn fresh_global_init_writes_a_private_manifest_with_absolute_directories() {
    let home = TempRepo::new();
    let cwd = caller_repository();
    let cwd_before = snapshot(cwd.path());

    let stdout = succeed(cwd.path(), home.path(), &["init", "-g"]);

    assert!(reported_files(&stdout, "written").contains(MANIFEST));
    assert_eq!(
        home.read_json(MANIFEST),
        json!({"entries": [top_entry(home.path()), patterns_entry(home.path())]})
    );
    assert!(!home.read(MANIFEST).contains('~'));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::metadata(home.path().join(MANIFEST)).expect("manifest");
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }
    assert_untouched(cwd.path(), &cwd_before, "caller repository");

    let home_before = snapshot(home.path());
    let second = succeed(cwd.path(), home.path(), &["init", "-g"]);
    assert!(second.contains("files: already up to date"), "{second}");
    assert_untouched(home.path(), &home_before, "second run in HOME");
    assert_untouched(cwd.path(), &cwd_before, "second run in the caller");
}

#[test]
fn global_init_appends_to_an_owner_manifest_without_reordering_it() {
    let home = TempRepo::new();
    let cwd = caller_repository();
    let cwd_before = snapshot(cwd.path());
    let mut expected = json!({
        "custom": {"keep": [3, 1, 2], "nested": {"on": true}},
        "inherits": [{"path": "~/shared/rules.json", "exclude": ["a.md"], "note": "kept"}],
        "entries": [
            {"path": "/owner/z", "exclude": ["b.md", "a.md"], "extra": null},
            {"path": "/owner/a", "include_only": ["only.md"]},
            {"path": "/owner/z", "exclude": ["b.md", "a.md"], "extra": null},
        ],
    });
    home.write(MANIFEST, &expected.to_string());

    succeed(cwd.path(), home.path(), &["init", "-g"]);

    let entries = expected["entries"].as_array_mut().expect("entries");
    entries.extend([top_entry(home.path()), patterns_entry(home.path())]);
    assert_eq!(home.read_json(MANIFEST), expected);

    let home_before = snapshot(home.path());
    succeed(cwd.path(), home.path(), &["init", "-g"]);
    assert_untouched(home.path(), &home_before, "second run in HOME");
    assert_untouched(cwd.path(), &cwd_before, "caller repository");
}

#[test]
fn global_init_adds_the_standards_exclusion_only_where_filters_allow_it() {
    // Owner filters on the top directory, and the exclusions expected after init.
    let cases = [
        (json!({}), Some(json!(["standards.md"]))),
        (
            json!({"exclude": ["z.md", "a.md"]}),
            Some(json!(["z.md", "a.md", "standards.md"])),
        ),
        (
            json!({"exclude": ["standards.md", "a.md"]}),
            Some(json!(["standards.md", "a.md"])),
        ),
        (
            json!({"exclude": ["standards"]}),
            Some(json!(["standards"])),
        ),
        (json!({"include_only": ["rust.md"]}), None),
        (
            json!({"include_only": ["rust.md"], "exclude": ["a.md"]}),
            Some(json!(["a.md"])),
        ),
        (
            json!({"include_only": ["standards.md", "rust.md"]}),
            Some(json!(["standards.md"])),
        ),
    ];
    for (filters, exclude) in cases {
        let home = TempRepo::new();
        let cwd = TempRepo::new();
        let mut top = filters.clone();
        top["path"] = top_entry(home.path())["path"].clone();
        let mut patterns = patterns_entry(home.path());
        patterns["include_only"] = json!(["rust.md"]);
        let owner = json!({"entries": [patterns, top]}).to_string();
        home.write(MANIFEST, &owner);

        succeed(cwd.path(), home.path(), &["init", "-g"]);

        if exclude.as_ref() == filters.get("exclude") {
            assert_eq!(
                home.read(MANIFEST),
                owner,
                "{filters}: must stay as written"
            );
        }
        if let Some(exclude) = exclude {
            top["exclude"] = exclude;
        }
        assert_eq!(
            home.read_json(MANIFEST),
            json!({"entries": [patterns, top]}),
            "{filters}"
        );
    }
}

#[test]
fn global_init_recognizes_lexical_spellings_of_its_directories() {
    let home = TempRepo::new();
    let cwd = TempRepo::new();
    let root = resolved_directory(home.path(), "");
    let root = root.trim_end_matches('/');
    for (top, patterns) in [
        (".claude/rules/", ".claude/rules/patterns/"),
        ("./.claude/./rules", ".claude//rules/./patterns"),
    ] {
        let owner = json!({"entries": [
            {"path": format!("{root}/{top}"), "exclude": ["standards.md"]},
            {"path": format!("{root}/{patterns}")},
        ]})
        .to_string();
        home.write(MANIFEST, &owner);

        succeed(cwd.path(), home.path(), &["init", "-g"]);

        assert_eq!(home.read(MANIFEST), owner, "{top} and {patterns}");
    }
}

#[cfg(unix)]
#[test]
fn global_init_through_an_aliased_home_uses_and_recognizes_both_spellings() {
    let home = TempRepo::new();
    let cwd = TempRepo::new();
    let links = TempRepo::new();
    let alias = links.path().join("home");
    std::os::unix::fs::symlink(home.path(), &alias).expect("home alias");

    succeed(cwd.path(), &alias, &["init", "-g"]);
    assert_eq!(
        home.read_json(MANIFEST),
        json!({"entries": [top_entry(home.path()), patterns_entry(home.path())]}),
        "the resolved home is written"
    );

    let owner = json!({"entries": [
        {"path": alias.join(".claude/rules"), "include_only": ["rust.md"]},
        {"path": alias.join(".claude/rules/patterns"), "exclude": ["go.md"]},
    ]})
    .to_string();
    home.write(MANIFEST, &owner);
    succeed(cwd.path(), &alias, &["init", "-g"]);
    assert_eq!(home.read(MANIFEST), owner, "alias spellings are present");
}

#[test]
fn a_global_extension_collision_still_merges_the_manifest() {
    let home = TempRepo::new();
    let cwd = caller_repository();
    let cwd_before = snapshot(cwd.path());
    let extension = "export default function userExtension() {}\n";
    home.write(PI_EXTENSION, extension);
    let owner = json!({"path": "/owner/rules"});
    home.write(MANIFEST, &json!({"entries": [owner]}).to_string());

    let stdout = succeed(cwd.path(), home.path(), &["init", "-g"]);

    let note = "note: preserved existing .pi/agent/extensions/lgtm.ts; \
                Pi enforcement is not installed globally";
    assert_eq!(stdout.matches(note).count(), 1, "{stdout}");
    let written = reported_files(&stdout, "written");
    assert!(written.contains(MANIFEST));
    assert!(!written.contains(PI_EXTENSION));
    assert_eq!(home.read(PI_EXTENSION), extension);
    assert!(!home.exists(".pi/agent/extensions/lgtm.ts.bak"));
    assert_eq!(
        home.read_json(MANIFEST),
        json!({"entries": [owner, top_entry(home.path()), patterns_entry(home.path())]})
    );
    assert_untouched(cwd.path(), &cwd_before, "caller repository");
}

/// Preview, check that nothing moved, then install and compare the two.
/// Returns the planned files.
fn assert_preview_matches_install(home: &TempRepo, context: &str) -> BTreeSet<String> {
    let cwd = caller_repository();
    let (home_before, cwd_before) = (snapshot(home.path()), snapshot(cwd.path()));

    let preview = succeed(cwd.path(), home.path(), &["init", "-g", "--dry-run"]);
    let planned = reported_files(&preview, "planned");
    assert!(preview.contains("note: dry-run: no files changed"));
    assert_untouched(home.path(), &home_before, context);
    assert_untouched(cwd.path(), &cwd_before, context);

    let install = succeed(cwd.path(), home.path(), &["init", "-g"]);
    assert_eq!(planned, reported_files(&install, "written"), "{context}");
    // The preview says that its list leaves out these two personal outputs.
    let mut changed = changed_files(home.path(), &home_before);
    changed.retain(|path| {
        !path.starts_with(".local/state/lgtm/pi-installations/")
            && path != ".pi/agent/extensions/lgtm-checkpoint.ts"
    });
    assert_eq!(planned, changed, "{context}");
    assert_untouched(cwd.path(), &cwd_before, context);
    planned
}

#[test]
fn global_preview_lists_exactly_what_an_install_writes() {
    let home = TempRepo::new();
    let fresh = assert_preview_matches_install(&home, "fresh HOME");
    for path in [
        MANIFEST,
        PI_EXTENSION,
        ".claude/settings.json",
        ".claude/rules/standards.md",
        ".claude/rules/patterns/core.md",
        ".codex/hooks.json",
        ".codex/AGENTS.md",
    ] {
        assert!(fresh.contains(path), "{path} is missing from {fresh:?}");
    }

    let home_before = snapshot(home.path());
    let preview = succeed(home.path(), home.path(), &["init", "-g", "--dry-run"]);
    assert!(preview.contains("files: already up to date"), "{preview}");
    assert_untouched(home.path(), &home_before, "up-to-date preview");

    home.write(MANIFEST, r#"{"entries":[{"path":"/owner"}]}"#);
    // An owned extension that an lgtm at another path installed is backed up.
    let current = home.read(PI_EXTENSION);
    let older = current.replace(env!("CARGO_BIN_EXE_lgtm"), "/older/lgtm");
    assert_ne!(older, current);
    home.write(PI_EXTENSION, &older);
    let backup = format!("{PI_EXTENSION}.bak");
    assert_eq!(
        assert_preview_matches_install(&home, "drifted HOME"),
        [MANIFEST, PI_EXTENSION, &backup].map(str::to_string).into()
    );
    assert_eq!(home.read(&backup), older);

    let collision = TempRepo::new();
    collision.write(PI_EXTENSION, "export default function user() {}\n");
    let planned = assert_preview_matches_install(&collision, "colliding HOME");
    assert!(planned.contains(MANIFEST) && !planned.contains(PI_EXTENSION));
}

/// Install and preview must both fail with `reason` for `culprit`, a path below
/// HOME, and leave HOME and the caller's repository exactly as they were.
#[track_caller]
fn assert_refused(home: &TempRepo, cwd: &TempRepo, culprit: &str, reason: &str) {
    let (home_before, cwd_before) = (snapshot(home.path()), snapshot(cwd.path()));
    let path = format!("path={} ", home.path().join(culprit).display());
    for args in [&["init", "-g"][..], &["init", "-g", "--dry-run"]] {
        let output = run_global_from(cwd, home, args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{reason}: {stderr}");
        assert!(
            stderr.starts_with("init failed: ") && stderr.contains(reason),
            "expected {reason}: {stderr}"
        );
        assert!(stderr.contains(&path), "expected {path}: {stderr}");
        assert_untouched(home.path(), &home_before, reason);
        assert_untouched(cwd.path(), &cwd_before, reason);
    }
}

/// A HOME with owner files that a partly applied install would change.
fn owner_home() -> TempRepo {
    let home = TempRepo::new();
    home.write(".claude/settings.json", r#"{"permissions":{}}"#);
    home.write(".codex/AGENTS.md", "# Personal defaults\n");
    home
}

#[test]
fn an_invalid_manifest_fails_without_touching_home_or_the_caller() {
    let malformed = "existing settings are malformed";
    let not_object = "existing settings are not a JSON object";
    let cases = [
        ("{\"entries\": [}", malformed),
        ("", malformed),
        (" \n\t", malformed),
        ("[]", not_object),
        ("\"text\"", not_object),
        ("7", not_object),
        ("null", not_object),
    ];
    for (contents, reason) in cases {
        let home = owner_home();
        home.write(MANIFEST, contents);
        assert_refused(&home, &caller_repository(), MANIFEST, reason);
    }
}

#[test]
fn a_mistyped_manifest_field_is_named_without_touching_home_or_the_caller() {
    let cases = [
        (json!({"entries": {}}), "entries"),
        (json!({"entries": null}), "entries"),
        (json!({"inherits": "a"}), "inherits"),
        (json!({"entries": ["a"]}), "entries[0]"),
        (json!({"entries": [{"path": "a"}, {}]}), "entries[1].path"),
        (json!({"entries": [{"path": 1}]}), "entries[0].path"),
        (json!({"entries": [{"path": " "}]}), "entries[0].path"),
        (json!({"inherits": [null]}), "inherits[0]"),
        (json!({"inherits": [{"path": []}]}), "inherits[0].path"),
        (
            json!({"entries": [{"path": "a", "exclude": "b"}]}),
            "entries[0].exclude",
        ),
        (
            json!({"entries": [{"path": "a", "include_only": [1]}]}),
            "entries[0].include_only",
        ),
        (
            json!({"inherits": [{"path": "a", "exclude": [null]}]}),
            "inherits[0].exclude",
        ),
    ];
    for (manifest, field) in cases {
        let home = owner_home();
        home.write(MANIFEST, &manifest.to_string());
        let reason = format!("field={field} ");
        assert_refused(&home, &caller_repository(), MANIFEST, &reason);
    }
}

/// Serialize `manifest` with a filler field that brings it to `length` bytes.
fn padded(mut manifest: Value, length: usize) -> String {
    manifest["pad"] = json!("");
    let filler = length - manifest.to_string().len();
    manifest["pad"] = json!("x".repeat(filler));
    let text = manifest.to_string();
    assert_eq!(text.len(), length);
    text
}

#[test]
fn the_manifest_size_cap_applies_to_input_and_to_merged_output() {
    let home = owner_home();
    let cwd = caller_repository();
    let complete = json!({"entries": [top_entry(home.path()), patterns_entry(home.path())]});
    let too_large = format!(
        "file exceeds maximum size: path={} max_bytes={READ_CAP} ",
        home.path().join(MANIFEST).display()
    );

    home.write(MANIFEST, &padded(complete.clone(), READ_CAP + 1));
    assert_refused(&home, &cwd, MANIFEST, &too_large);

    // Readable at exactly the cap, but the missing entries no longer fit.
    home.write(MANIFEST, &padded(json!({"entries": []}), READ_CAP));
    assert_refused(&home, &cwd, MANIFEST, &too_large);

    let at_cap = padded(complete, READ_CAP);
    home.write(MANIFEST, &at_cap);
    succeed(cwd.path(), home.path(), &["init", "-g"]);
    assert!(home.read(MANIFEST) == at_cap, "a full-size manifest stays");
}

#[cfg(unix)]
#[test]
fn a_symlinked_manifest_or_ancestor_is_refused_without_following_it() {
    // Each link, and the file it would redirect the manifest to.
    let cases = [
        (MANIFEST, "elsewhere"),
        (".gemini/config", "elsewhere/rules.json"),
        (".gemini", "elsewhere/config/rules.json"),
    ];
    for (link, redirected) in cases {
        let home = owner_home();
        // Links lead into the caller, whose snapshot then shows any write.
        let cwd = caller_repository();
        cwd.write(redirected, r#"{"entries":[]}"#);
        let link_path = home.path().join(link);
        std::fs::create_dir_all(link_path.parent().expect("link parent")).expect("link parent");
        std::os::unix::fs::symlink(cwd.path().join("elsewhere"), &link_path).expect("link");
        assert_refused(&home, &cwd, link, "refusing to write through a symlink");
    }
}

/// Text of exactly `length` bytes that LGTM's guidance block is not yet in.
fn owner_text(length: usize) -> String {
    let mut text = "# Owner\n".to_string();
    text.push_str(&"x".repeat(length - text.len() - 1));
    text.push('\n');
    text
}

#[test]
fn guidance_that_grows_past_the_read_cap_is_refused_and_a_full_size_result_is_not() {
    const AGENTS: &str = ".codex/AGENTS.md";
    let cwd = caller_repository();
    let probe = TempRepo::new();
    probe.write(AGENTS, &owner_text(100));
    succeed(cwd.path(), probe.path(), &["init", "-g"]);
    let growth = probe.read(AGENTS).len() - 100;

    let home = owner_home();
    home.write(AGENTS, &owner_text(READ_CAP - growth + 1));
    assert_refused(&home, &cwd, AGENTS, "file exceeds maximum size");

    home.write(AGENTS, &owner_text(READ_CAP - growth));
    succeed(cwd.path(), home.path(), &["init", "-g"]);
    assert_eq!(home.read(AGENTS).len(), READ_CAP);
    succeed(cwd.path(), home.path(), &["init", "-g"]);
}

const REGISTRY: &str = ".local/state/lgtm/pi-installations";

/// The path of the only installation record, relative to HOME.
fn only_record(home: &TempRepo) -> String {
    let mut records = std::fs::read_dir(home.path().join(REGISTRY)).expect("registry");
    let record = records.next().expect("record").expect("entry");
    assert!(records.next().is_none(), "one record expected");
    format!("{REGISTRY}/{}", record.file_name().display())
}

#[test]
fn a_bad_global_record_stops_the_preview_and_the_install() {
    let cwd = caller_repository();
    let home = owner_home();
    succeed(cwd.path(), home.path(), &["init", "-g"]);
    let record = only_record(&home);
    let mut mismatched = home.read_json(&record);
    mismatched["target"] = json!("/elsewhere/.pi/agent/extensions/lgtm.ts");
    home.write(".claude/rules/rust.md", "locally edited\n");
    for (contents, reason) in [
        ("{".to_string(), "invalid Pi installation"),
        (mismatched.to_string(), "describes a different installation"),
    ] {
        home.write(&record, &contents);
        // The registry path is reported through the resolved HOME.
        assert_refused(&home, &cwd, &record, reason);
    }
}

#[cfg(unix)]
#[test]
fn a_late_global_registration_failure_lists_the_installed_files() {
    use std::os::unix::fs::PermissionsExt;
    let cwd = caller_repository();
    let home = owner_home();
    let state = home.path().join(".local/state/lgtm");
    std::fs::create_dir_all(&state).expect("state directory");
    let set_mode = |mode| {
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(mode)).expect("chmod");
    };

    set_mode(0o500);
    let output = run_global_from(&cwd, &home, &["init", "-g"]);
    set_mode(0o700);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    for expected in [REGISTRY, MANIFEST, ".codex/AGENTS.md", "rerun", "lgtm init"] {
        assert!(stderr.contains(expected), "expected {expected}: {stderr}");
    }
    assert!(home.path().join(MANIFEST).is_file());
    succeed(cwd.path(), home.path(), &["init", "-g"]);
    only_record(&home);
}

#[test]
fn a_conflicting_owner_standards_route_is_reported_by_every_global_command() {
    let cwd = caller_repository();
    for (entry, named) in [
        (json!({"path": ".claude/rules/standards.md"}), "entries[0]"),
        (
            json!({"path": ".claude/rules", "include_only": ["standards.md"]}),
            "include_only",
        ),
    ] {
        let home = owner_home();
        home.write(MANIFEST, &json!({"entries": [entry]}).to_string());
        for args in [
            &["init", "-g", "--dry-run"][..],
            &["init", "-g"],
            &["init", "-g"],
            &["init", "-g", "--dry-run"],
            &["refresh"],
            &["refresh"],
        ] {
            let stdout = succeed(cwd.path(), home.path(), args);
            let warning = stdout
                .lines()
                .find(|line| line.contains("standards.md twice"));
            let warning = warning.unwrap_or_else(|| panic!("{args:?}: {stdout}"));
            assert!(warning.contains(named), "{args:?}: {warning}");
        }
        let kept = home.read_json(MANIFEST)["entries"][0].clone();
        for (field, value) in entry.as_object().expect("entry") {
            assert_eq!(&kept[field], value);
        }
    }

    let home = owner_home();
    let stdout = succeed(cwd.path(), home.path(), &["init", "-g"]);
    assert!(!stdout.contains("standards.md twice"), "{stdout}");
}
