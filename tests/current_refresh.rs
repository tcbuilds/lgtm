//! `lgtm refresh` adopts and refreshes the Pi installation of the current project.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

mod common;
use common::{TempRepo, update_current};

const REGISTRY: &str = ".local/state/lgtm/pi-installations";
const EXTENSION: &str = ".pi/extensions/lgtm.ts";
const SETTINGS: &str = ".pi/settings.json";
const LSP: &str = ".pi/pi-lsp.json";
const MANAGED: [&str; 3] = [SETTINGS, LSP, EXTENSION];
const NESTED: &str = "src/deep";

// Stand-ins for every shipped language server, so that the server file does not
// depend on what this machine has installed.
fn stand_ins() -> TempRepo {
    let shipped: Value =
        serde_json::from_str(include_str!("../templates/pi/pi-lsp.json")).expect("LSP template");
    let bin = TempRepo::new();
    for server in shipped["servers"].as_object().expect("servers").values() {
        install(&bin, server["command"][0].as_str().expect("program"));
    }
    bin
}

fn install(bin: &TempRepo, program: &str) {
    bin.write(program, "#!/bin/sh\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(bin.path().join(program), executable).expect("chmod");
    }
}

fn lgtm(args: &[&str], home: &Path, cwd: &Path) -> Output {
    let bin = stand_ins();
    let host = std::env::var_os("PATH").unwrap_or_default();
    let paths = std::iter::once(bin.path().to_path_buf()).chain(std::env::split_paths(&host));
    lgtm_on(std::env::join_paths(paths).expect("PATH"), args, home, cwd)
}

fn lgtm_on(path: std::ffi::OsString, args: &[&str], home: &Path, cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .env("PATH", path)
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("PI_SUBAGENT_EXTRA_AGENT_DIRS")
        .env_remove("LGTM_HOOK_BINARY")
        .output()
        .expect("lgtm runs")
}

fn succeed(args: &[&str], home: &Path, cwd: &Path) -> String {
    let output = lgtm(args, home, cwd);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).expect("UTF-8 output")
}

fn refresh(home: &TempRepo, cwd: &Path) -> String {
    succeed(&["refresh"], home.path(), cwd)
}

struct Fixture {
    home: TempRepo,
    repo: TempRepo,
}

/// A registered Pi project with a nested directory.
fn registered() -> Fixture {
    let fixture = Fixture {
        home: TempRepo::new(),
        repo: TempRepo::new(),
    };
    let args = ["init", "--agent", "pi", "--accept-guesses"];
    succeed(&args, fixture.home.path(), fixture.repo.path());
    fs::create_dir_all(fixture.repo.path().join(NESTED)).expect("nested directory");
    fixture
}

fn unregistered() -> Fixture {
    let fixture = registered();
    forget_registrations(&fixture.home);
    fixture
}

fn forget_registrations(home: &TempRepo) {
    fs::remove_dir_all(home.path().join(REGISTRY)).expect("forget registrations");
}

fn make_extension_stale(extension: &Path) {
    let stale: String = fs::read_to_string(extension)
        .expect("extension")
        .lines()
        .map(|line| {
            if line.starts_with("const BINARY_DIGEST = ") {
                format!("const BINARY_DIGEST = \"{}\";\n", "0".repeat(64))
            } else {
                format!("{line}\n")
            }
        })
        .collect();
    fs::write(extension, stale).expect("stale extension");
}

fn make_stale(repo: &TempRepo) {
    repo.write(
        SETTINGS,
        r#"{"theme":"dark","packages":["npm:pi-subagents@0.50.0"]}"#,
    );
    repo.write(
        LSP,
        r#"{"owner":{"command":["owner-lsp"],"extensions":[".own"]}}"#,
    );
    make_extension_stale(&repo.path().join(EXTENSION));
}

fn managed_bytes(repo: &TempRepo) -> [String; 3] {
    MANAGED.map(|relative| repo.read(relative))
}

/// Every file and link below `root`, without following links.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).expect("metadata");
        if metadata.is_dir() {
            let children = fs::read_dir(&path).expect("directory");
            pending.extend(children.map(|entry| entry.expect("entry").path()));
            entries.insert(path, Vec::new());
        } else if metadata.is_symlink() {
            let target = fs::read_link(&path).expect("link");
            entries.insert(path, target.into_os_string().into_encoded_bytes());
        } else {
            entries.insert(path.clone(), fs::read(&path).expect("bytes"));
        }
    }
    entries
}

#[test]
fn registered_and_unregistered_copies_converge_from_root_and_nested_directories() {
    for nested in ["", NESTED] {
        let [known, unknown] = [registered(), unregistered()];
        make_stale(&known.repo);
        make_stale(&unknown.repo);
        for fixture in [&known, &unknown] {
            let output = refresh(&fixture.home, &fixture.repo.path().join(nested));
            assert!(output.contains("1 refreshed"), "{output}");
            for relative in MANAGED {
                assert!(output.contains(&format!("{relative}: updated")), "{output}");
            }
        }
        assert_eq!(managed_bytes(&known.repo), managed_bytes(&unknown.repo));
        assert!(unknown.home.path().join(REGISTRY).is_dir());

        let before = [&unknown.repo, &unknown.home].map(|root| snapshot(root.path()));
        let output = refresh(&unknown.home, &unknown.repo.path().join(nested));
        assert!(output.contains("; 0 managed file writes"), "{output}");
        for relative in MANAGED {
            assert!(
                output.contains(&format!("{relative}: unchanged")),
                "{output}"
            );
        }
        let after = [&unknown.repo, &unknown.home].map(|root| snapshot(root.path()));
        assert_eq!(after, before);
    }
}

#[test]
fn absent_settings_are_created_without_restoring_anything_else() {
    let fixture = unregistered();
    let repo = &fixture.repo;
    let defaults = [repo.read_json(SETTINGS), repo.read_json(LSP)];
    for removed in [SETTINGS, LSP, "AGENTS.md", ".claude/rules/rust.md"] {
        fs::remove_file(repo.path().join(removed)).expect("remove");
    }
    let policy = [".lgtm/config.json", ".lgtm/execpolicy.json"].map(|file| repo.read(file));

    let output = refresh(&fixture.home, repo.path());

    for relative in [SETTINGS, LSP] {
        assert!(output.contains(&format!("{relative}: created")), "{output}");
    }
    assert_eq!([repo.read_json(SETTINGS), repo.read_json(LSP)], defaults);
    assert!(!repo.exists("AGENTS.md"));
    assert!(!repo.exists(".claude/rules/rust.md"));
    assert_eq!(
        [".lgtm/config.json", ".lgtm/execpolicy.json"].map(|file| repo.read(file)),
        policy
    );
    for root in [repo, &fixture.home] {
        let files = snapshot(root.path());
        assert!(
            !files
                .keys()
                .any(|path| path.to_string_lossy().contains("jev")),
            "{files:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn the_server_file_is_created_only_once_a_server_is_installed() {
    let fixture = unregistered();
    let repo = &fixture.repo;
    let bin = TempRepo::new();
    fs::remove_file(repo.path().join(LSP)).expect("remove");
    let refresh = || {
        let path = bin.path().as_os_str().to_owned();
        let output = lgtm_on(path, &["refresh"], fixture.home.path(), repo.path());
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("UTF-8 output")
    };

    let output = refresh();

    assert!(!repo.exists(LSP));
    assert!(output.contains(&format!("{LSP}: not created")), "{output}");
    assert!(!output.contains(&format!("{LSP}: created")), "{output}");

    install(&bin, "ruff");
    let output = refresh();

    assert!(output.contains(&format!("{LSP}: created")), "{output}");
    let servers = repo.read_json(LSP)["servers"].clone();
    assert_eq!(
        servers,
        json!({"ruff": servers["ruff"]}),
        "only the installed server"
    );
    assert_eq!(servers["ruff"]["command"], json!(["ruff", "server"]));
}

#[test]
fn stale_settings_keep_owner_choices() {
    let fixture = unregistered();
    let repo = &fixture.repo;
    let pin = json!("npm:@narumitw/pi-goal@9.9.9");
    let filter = json!({"source":"npm:pi-execution-time", "extensions":[]});
    repo.write(
        SETTINGS,
        &json!({"theme":"dark", "defaultTools":["-ls"], "packages":[pin, filter]}).to_string(),
    );
    let server = json!({"command":["owner-lsp"], "extensions":[".own"]});
    repo.write(LSP, &json!({"servers":{"owner":server}}).to_string());
    let hooks = r#"{"hooks":{}}"#;
    repo.write(".claude/settings.json", hooks);
    let policy = [".lgtm/config.json", ".lgtm/execpolicy.json"].map(|file| repo.read(file));

    refresh(&fixture.home, repo.path());

    let settings = repo.read_json(SETTINGS);
    assert_eq!(settings["theme"], "dark");
    assert_eq!(
        settings["defaultTools"],
        json!(["-ls", "+codemode", "+grep", "+find"])
    );
    let packages = settings["packages"].as_array().expect("packages");
    assert_eq!(packages[..2], [pin, filter]);
    let named = |name: &str| {
        packages
            .iter()
            .filter(|entry| entry.to_string().contains(name))
            .count()
    };
    assert_eq!([named("pi-goal"), named("pi-execution-time")], [1, 1]);
    assert_eq!(repo.read_json(LSP)["servers"]["owner"], server);
    assert_eq!(repo.read(".claude/settings.json"), hooks);
    assert_eq!(
        [".lgtm/config.json", ".lgtm/execpolicy.json"].map(|file| repo.read(file)),
        policy
    );
}

fn assert_not_adopted(fixture: &Fixture, reason: &str) {
    let before = snapshot(fixture.repo.path());
    let output = refresh(&fixture.home, &fixture.repo.path().join(NESTED));
    let line = output.lines().next().expect("current project line");
    assert!(line.starts_with("Current project"), "{output}");
    assert!(line.contains(reason), "{reason}: {output}");
    assert!(output.contains("0 refreshed"), "{output}");
    assert_eq!(snapshot(fixture.repo.path()), before, "{reason}");
    assert!(!fixture.home.path().join(REGISTRY).exists(), "{reason}");
}

/// An unregistered project that any write would visibly change.
fn unadoptable() -> Fixture {
    let fixture = unregistered();
    make_extension_stale(&fixture.repo.path().join(EXTENSION));
    fs::remove_file(fixture.repo.path().join(SETTINGS)).expect("remove settings");
    fixture
}

#[test]
fn a_project_that_is_not_proven_owned_is_left_alone_with_its_reason() {
    for (case, reason) in [
        ("no-config", "not an LGTM project"),
        ("disabled", "no Pi extension (missing or disabled)"),
        ("edited", "edited Pi extension"),
        ("repointed", "different executable"),
        ("invalid-config", "invalid config"),
    ] {
        let fixture = unadoptable();
        let repo = &fixture.repo;
        let extension = repo.read(EXTENSION);
        match case {
            "no-config" => fs::remove_file(repo.path().join(".lgtm/config.json")).expect("config"),
            "disabled" => fs::remove_file(repo.path().join(EXTENSION)).expect("disable"),
            "edited" => repo.write(EXTENSION, &format!("{extension}// owner\n")),
            "repointed" => repo.write(
                EXTENSION,
                &extension.replace(env!("CARGO_BIN_EXE_lgtm"), "/owner/lgtm"),
            ),
            _ => repo.write(".lgtm/config.json", "[]"),
        }
        assert_not_adopted(&fixture, reason);
    }
}

#[cfg(unix)]
#[test]
fn a_linked_path_below_the_root_is_never_adopted() {
    for linked in [EXTENSION, ".pi", ".lgtm", ".lgtm/config.json"] {
        let fixture = unadoptable();
        let path = fixture.repo.path().join(linked);
        let moved = fixture.repo.path().join("moved");
        fs::rename(&path, &moved).expect("move");
        std::os::unix::fs::symlink(&moved, &path).expect("link");
        assert_not_adopted(&fixture, "linked");
    }
}

#[test]
fn home_and_directories_without_a_project_are_not_projects() {
    let home = TempRepo::new();
    let args = ["init", "--agent", "pi", "--accept-guesses"];
    succeed(&args, home.path(), home.path());
    forget_registrations(&home);
    fs::remove_file(home.path().join(SETTINGS)).expect("remove settings");
    let before = snapshot(home.path());
    let output = refresh(&home, home.path());
    assert!(output.contains("HOME is not a project"), "{output}");
    assert_eq!(snapshot(home.path()), before);

    let elsewhere = TempRepo::new();
    let output = refresh(&home, elsewhere.path());
    assert!(output.contains("not an LGTM project"), "{output}");
    assert_eq!(snapshot(home.path()), before);
    assert!(snapshot(elsewhere.path()).len() == 1);
}

fn assert_refused(fixture: &Fixture, named: &str) {
    let before = snapshot(fixture.repo.path());
    let output = lgtm(&["refresh"], fixture.home.path(), fixture.repo.path());
    assert!(!output.status.success(), "{named}: {output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(named), "{named}: {stderr}");
    assert_eq!(snapshot(fixture.repo.path()), before, "{named}");
    assert!(!fixture.home.path().join(REGISTRY).exists(), "{named}");
}

#[test]
fn malformed_settings_leave_both_files_and_the_extension_untouched() {
    for broken in [SETTINGS, LSP] {
        let fixture = unregistered();
        make_stale(&fixture.repo);
        fixture.repo.write(broken, "{ not json");
        assert_refused(&fixture, broken);
    }
}

#[cfg(unix)]
#[test]
fn linked_settings_leave_the_link_target_and_the_other_files_untouched() {
    for linked in [SETTINGS, LSP] {
        let fixture = unregistered();
        make_stale(&fixture.repo);
        let target = TempRepo::new();
        target.write("shared.json", "{}");
        let path = fixture.repo.path().join(linked);
        fs::remove_file(&path).expect("remove");
        std::os::unix::fs::symlink(target.path().join("shared.json"), &path).expect("link");
        assert_refused(&fixture, linked);
        assert_eq!(target.read("shared.json"), "{}");
    }
}

#[test]
fn a_registered_current_project_is_processed_once_beside_the_others() {
    let current = registered();
    let other = TempRepo::new();
    let args = ["init", "--agent", "pi", "--accept-guesses"];
    succeed(&args, current.home.path(), other.path());
    for repo in [&current.repo, &other] {
        make_extension_stale(&repo.path().join(EXTENSION));
        fs::remove_file(repo.path().join(SETTINGS)).expect("remove settings");
    }

    let output = refresh(&current.home, current.repo.path());

    assert!(
        output.contains("2 refreshed, 0 unchanged or preserved"),
        "{output}"
    );
    assert!(current.repo.exists(SETTINGS));
    assert!(!other.exists(SETTINGS));
    let registry = current.home.path().join(REGISTRY);
    assert_eq!(fs::read_dir(registry).expect("registry").count(), 2);

    let output = refresh(&current.home, current.repo.path());
    assert!(
        output.contains("0 refreshed, 2 unchanged or preserved"),
        "{output}"
    );
}

#[test]
fn other_registrations_are_unaffected_by_a_confirmed_current_project() {
    for legacy_global in [false, true] {
        let current = unregistered();
        let home = &current.home;
        succeed(&["init", "--global"], home.path(), home.path());
        if legacy_global {
            forget_registrations(home);
        }
        let rules_only = TempRepo::new();
        let args = ["init", "--agent", "pi", "--rules-only"];
        succeed(&args, home.path(), rules_only.path());
        let claude = TempRepo::new();
        let args = ["init", "--agent", "claude", "--accept-guesses"];
        succeed(&args, home.path(), claude.path());
        let global = home.path().join(".pi/agent/extensions/lgtm.ts");
        make_extension_stale(&global);
        let stale = fs::read_to_string(&global).expect("global extension");
        rules_only.write(".claude/rules/standards.md", "old rule");
        claude.write(".claude/rules/standards.md", "old rule");

        let output = refresh(home, current.repo.path());

        assert!(output.contains("Current project"), "{output}");
        assert_ne!(fs::read_to_string(&global).expect("global"), stale);
        for repo in [&rules_only, &claude] {
            assert_ne!(repo.read(".claude/rules/standards.md"), "old rule");
            assert!(!repo.exists(SETTINGS));
        }
        assert!(!rules_only.exists(".lgtm/config.json"));
        for absent in [SETTINGS, LSP, EXTENSION, ".lgtm/config.json"] {
            assert!(!home.exists(absent), "{absent} appeared in HOME");
        }
    }
}

#[cfg(unix)]
#[test]
fn an_executable_path_that_is_not_stable_is_never_adopted_or_recorded() {
    for declared in ["../../../../../../../../proc/self/exe", "/proc/self/exe"] {
        let fixture = unadoptable();
        let extension = fixture.repo.read(EXTENSION);
        fixture.repo.write(
            EXTENSION,
            &extension.replace(env!("CARGO_BIN_EXE_lgtm"), declared),
        );
        assert_not_adopted(&fixture, "unusable executable path");
        refresh(&fixture.home, fixture.home.path());
    }
}

#[cfg(unix)]
#[test]
fn a_linked_config_below_the_resolved_root_is_not_passed_over() {
    let fixture = unadoptable();
    let inner = fixture.repo.path().join("src/.lgtm");
    fs::create_dir_all(&inner).expect("inner directory");
    std::os::unix::fs::symlink(
        fixture.repo.path().join(".lgtm/config.json"),
        inner.join("config.json"),
    )
    .expect("link");
    assert_not_adopted(&fixture, "linked path");
}

#[test]
fn a_foreign_extension_backup_leaves_the_project_untouched() {
    let fixture = unregistered();
    make_stale(&fixture.repo);
    fixture
        .repo
        .write(".pi/extensions/lgtm.ts.bak", "owner backup");
    assert_refused(&fixture, "not a canonical LGTM extension");
}

#[test]
fn a_full_registry_leaves_the_project_untouched() {
    let fixture = unregistered();
    make_stale(&fixture.repo);
    let missing = fixture.home.path().join("deleted");
    let record = json!({
        "version": 1,
        "target": missing.join(EXTENSION),
        "binary": "/other/lgtm",
        "global": false
    })
    .to_string();
    for index in 0..4096 {
        fixture
            .home
            .write(&format!("{REGISTRY}/record-{index}.json"), &record);
    }
    let before = snapshot(fixture.repo.path());
    let output = lgtm(&["refresh"], fixture.home.path(), fixture.repo.path());
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("installation registry limit reached"),
        "{stderr}"
    );
    assert_eq!(snapshot(fixture.repo.path()), before);
}

#[cfg(unix)]
#[test]
fn a_failed_record_write_lists_what_already_changed() {
    let fixture = unregistered();
    make_stale(&fixture.repo);
    let state = fixture.home.path().join(".local/state/lgtm");
    set_mode(&state, 0o500);
    let output = lgtm(&["refresh"], fixture.home.path(), fixture.repo.path());
    set_mode(&state, 0o700);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    for relative in MANAGED {
        assert!(stderr.contains(&format!("{relative}: updated")), "{stderr}");
    }
    assert!(stderr.contains("run lgtm refresh"), "{stderr}");
}

#[test]
fn a_failing_current_project_does_not_block_the_others() {
    for current_is_registered in [false, true] {
        let current = if current_is_registered {
            registered()
        } else {
            unregistered()
        };
        let other = TempRepo::new();
        let args = ["init", "--agent", "pi", "--accept-guesses"];
        succeed(&args, current.home.path(), other.path());
        make_extension_stale(&other.path().join(EXTENSION));
        let stale = other.read(EXTENSION);
        make_stale(&current.repo);
        current.repo.write(SETTINGS, "{ not json");
        let before = snapshot(current.repo.path());

        let output = lgtm(&["refresh"], current.home.path(), current.repo.path());

        assert!(!output.status.success(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(SETTINGS), "{stderr}");
        assert!(
            stderr.contains("1 refreshed, 0 unchanged or preserved"),
            "{stderr}"
        );
        assert_ne!(other.read(EXTENSION), stale);
        assert_eq!(snapshot(current.repo.path()), before);
    }
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

#[cfg(unix)]
#[test]
fn settings_get_the_init_mode_when_created_and_keep_theirs_when_replaced() {
    let fixture = unregistered();
    let repo = &fixture.repo;
    let paths = [SETTINGS, LSP].map(|relative| repo.path().join(relative));
    let initial = paths.each_ref().map(|path| mode(path));
    for path in &paths {
        fs::remove_file(path).expect("remove");
    }
    refresh(&fixture.home, repo.path());
    assert_eq!(paths.each_ref().map(|path| mode(path)), initial);

    make_stale(repo);
    for path in &paths {
        set_mode(path, 0o640);
    }
    refresh(&fixture.home, repo.path());
    assert_eq!(paths.each_ref().map(|path| mode(path)), [0o640; 2]);
    assert_eq!(mode(&repo.path().join(".pi/extensions/lgtm.ts.bak")), 0o600);
}

#[cfg(all(target_arch = "x86_64", any(target_os = "linux", target_os = "macos")))]
#[test]
fn already_current_update_gives_the_same_managed_files_as_refresh() {
    let [manual, updated] = [unregistered(), unregistered()];
    for fixture in [&manual, &updated] {
        make_stale(&fixture.repo);
    }
    // `update_current` keeps the host PATH, so the manual refresh does too.
    let host = std::env::var_os("PATH").unwrap_or_default();
    let nested = manual.repo.path().join(NESTED);
    let output = lgtm_on(host, &["refresh"], manual.home.path(), &nested);
    assert!(output.status.success(), "{output:?}");
    update_current(updated.home.path(), &updated.repo.path().join(NESTED));
    assert_eq!(managed_bytes(&manual.repo), managed_bytes(&updated.repo));
    assert_eq!(
        updated.repo.read_json(SETTINGS)["theme"],
        Value::from("dark")
    );
}
