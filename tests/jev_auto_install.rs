//! CLI coverage for retiring the automatic JEV Auto router.
//!
//! Every test drives the built binary with a fresh scratch `HOME` and an empty
//! working directory. Children are bounded, reaped and their output captured.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};

mod common;
use common::TempRepo;

const ENTRYPOINT: &str = ".pi/agent/extensions/jev-auto/index.ts";
const HELPER: &str = ".pi/agent/extensions/jev-auto/jev-auto-gates.ts";
const FLAT_ENTRYPOINT: &str = ".pi/agent/extensions/jev-auto.ts";
const FLAT_HELPER: &str = ".pi/agent/extensions/jev-auto-gates.ts";
const DIRECTORY_PAIR: [&str; 2] = [ENTRYPOINT, HELPER];
const FLAT_PAIR: [&str; 2] = [FLAT_ENTRYPOINT, FLAT_HELPER];
const RECEIPT: &str = ".local/state/lgtm/jev-auto/receipt.json";
const BACKUPS: &str = ".local/state/lgtm/jev-auto/retired";

// The exact bytes every release with the router shipped.
const SHIPPED_ENTRYPOINT: &str = include_str!("fixtures/pi/retired-jev-auto-index.txt");
const SHIPPED_HELPER: &str = include_str!("fixtures/pi/retired-jev-auto-gates.txt");
const SHIPPED: [&str; 2] = [SHIPPED_ENTRYPOINT, SHIPPED_HELPER];
const EDITED: &str = "// owner edit; never removed\n";

const BUDGET: Duration = Duration::from_secs(60);

struct Scratch(TempRepo);

impl Scratch {
    fn new() -> Self {
        let root = TempRepo::new();
        fs::create_dir_all(root.path().join("home")).expect("home");
        fs::create_dir_all(root.path().join("work")).expect("work");
        Self(root)
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn home(&self) -> PathBuf {
        self.root().join("home")
    }

    fn work(&self) -> PathBuf {
        self.root().join("work")
    }

    fn write(&self, relative: &str, contents: &str) {
        let target = self.home().join(relative);
        fs::create_dir_all(target.parent().expect("parent")).expect("fixture parent");
        fs::write(target, contents).expect("fixture write");
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.home().join(relative))
            .unwrap_or_else(|error| panic!("{relative}: {error}"))
    }

    fn exists(&self, relative: &str) -> bool {
        fs::symlink_metadata(self.home().join(relative)).is_ok()
    }

    fn install(&self, pair: [&str; 2]) {
        for (relative, contents) in pair.into_iter().zip(SHIPPED) {
            self.write(relative, contents);
        }
    }

    fn command(&self, args: &[&str], home: &Path) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
        command
            .args(args)
            .current_dir(self.work())
            .env("HOME", home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        finish(spawn(&mut self.command(args, &self.home())))
    }

    fn succeed(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", text(&output));
        text(&output)
    }
}

fn spawn(command: &mut Command) -> Child {
    command.spawn().expect("lgtm spawns")
}

// Wait for the child, killing and reaping it when the budget expires.
fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + BUDGET;
    while child.try_wait().expect("child observable").is_none() {
        if Instant::now() >= deadline {
            // Cleanup is best effort; the timeout fails the test either way.
            let _ = child.kill();
            let _ = child.wait();
            panic!("lgtm exceeded {BUDGET:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().expect("output")
}

fn text(output: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn digest(contents: &str) -> String {
    format!("{:x}", Sha256::digest(contents.as_bytes()))
}

fn receipt_for(entrypoint: &str, helper: &str) -> String {
    serde_json::json!({
        "version": 1,
        "index_sha256": digest(entrypoint),
        "gates_sha256": digest(helper)
    })
    .to_string()
}

fn backup(role: &str, contents: &str) -> String {
    format!("{BACKUPS}/{role}.{}.bak", digest(contents))
}

type Snapshot = Vec<(PathBuf, Vec<u8>, SystemTime)>;

// Names, bytes (or link targets) and modification times of everything below.
fn snapshot(directory: &Path) -> Snapshot {
    let mut entries = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path).expect("metadata");
        let bytes = if metadata.is_dir() {
            let children = fs::read_dir(&path).expect("directory");
            pending.extend(children.map(|entry| entry.expect("entry").path()));
            Vec::new()
        } else if metadata.is_symlink() {
            let target = fs::read_link(&path).expect("link");
            target.into_os_string().into_encoded_bytes()
        } else {
            fs::read(&path).expect("bytes")
        };
        entries.push((path, bytes, metadata.modified().expect("mtime")));
    }
    entries.sort();
    entries
}

fn assert_retired(scratch: &Scratch, pair: [&str; 2], context: &str) {
    for ((relative, contents), role) in pair.into_iter().zip(SHIPPED).zip(["index", "gates"]) {
        assert!(!scratch.exists(relative), "{context}: {relative} remains");
        assert_eq!(scratch.read(&backup(role, contents)), contents, "{context}");
    }
    assert!(
        !scratch.exists(".pi/agent/extensions/jev-auto"),
        "{context}"
    );
}

fn assert_no_router_state(scratch: &Scratch, context: &str) {
    for relative in [
        ENTRYPOINT,
        HELPER,
        FLAT_ENTRYPOINT,
        FLAT_HELPER,
        ".local/state/lgtm/jev-auto",
    ] {
        assert!(!scratch.exists(relative), "{context}: {relative} exists");
    }
}

fn assert_refresh_is_idle(scratch: &Scratch, context: &str) {
    let before = snapshot(&scratch.home());
    scratch.succeed(&["refresh"]);
    assert_eq!(
        snapshot(&scratch.home()),
        before,
        "{context}: refresh wrote"
    );
}

#[test]
fn nothing_installs_a_router_or_mentions_one() {
    let modes: [&[&str]; 8] = [
        &["init"],
        &["init", "--agent", "codex"],
        &["init", "--agent", "pi"],
        &["init", "--global"],
        &["init", "--rules-only"],
        &["init", "--dry-run"],
        &["init", "--global", "--dry-run"],
        &["refresh"],
    ];
    for args in modes {
        let scratch = Scratch::new();
        for _ in 0..2 {
            let output = scratch.succeed(args);
            assert!(
                !output.to_lowercase().contains("jev auto"),
                "{args:?}: {output}"
            );
            assert_no_router_state(&scratch, &format!("{args:?}"));
        }
        assert_refresh_is_idle(&scratch, &format!("{args:?}"));
    }
}

#[test]
fn shipped_installs_are_backed_up_and_removed_and_the_receipt_is_left_alone() {
    let valid = receipt_for(SHIPPED_ENTRYPOINT, SHIPPED_HELPER);
    let stale = receipt_for("// previous index\n", "// previous gates\n");
    let receipts = [
        Some(valid.as_str()),
        None,
        Some(stale.as_str()),
        Some("{ not json"),
    ];
    for pair in [DIRECTORY_PAIR, FLAT_PAIR] {
        for receipt in receipts {
            for args in [&["init"][..], &["refresh"]] {
                let context = format!("{pair:?} {receipt:?} {args:?}");
                let scratch = Scratch::new();
                scratch.install(pair);
                if let Some(receipt) = receipt {
                    scratch.write(RECEIPT, receipt);
                }
                let output = scratch.succeed(args);
                assert_retired(&scratch, pair, &context);
                assert!(output.contains(BACKUPS), "{context}: {output}");
                assert!(output.contains("/reload"), "{context}: {output}");
                // Older binaries read a surviving receipt as "do not reinstall".
                if let Some(receipt) = receipt {
                    assert_eq!(scratch.read(RECEIPT), receipt, "{context}");
                }
                assert!(!output.contains("receipt"), "{context}: {output}");
                assert!(!scratch.exists(&backup("receipt", &valid)), "{context}");
                assert_refresh_is_idle(&scratch, &context);
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn unproven_pairs_are_preserved_and_reported() {
    use std::os::unix::fs::symlink;

    type Arrange = fn(&Scratch, [&str; 2]);
    let cases: [(&str, Arrange); 6] = [
        ("edited index", |scratch, pair| {
            scratch.write(pair[0], EDITED)
        }),
        ("edited gates", |scratch, pair| {
            scratch.write(pair[1], EDITED)
        }),
        ("receipt matching edits", |scratch, pair| {
            scratch.write(pair[0], EDITED);
            scratch.write(pair[1], EDITED);
            scratch.write(RECEIPT, &receipt_for(EDITED, EDITED));
        }),
        ("linked file", |scratch, pair| {
            let outside = scratch.root().join("outside.ts");
            fs::write(&outside, SHIPPED_ENTRYPOINT).expect("outside");
            fs::remove_file(scratch.home().join(pair[0])).expect("remove");
            symlink(outside, scratch.home().join(pair[0])).expect("link");
        }),
        ("linked directory", |scratch, pair| {
            let directory = scratch.home().join(pair[0]);
            let directory = directory.parent().expect("parent");
            let outside = scratch.root().join("outside-extensions");
            fs::rename(directory, &outside).expect("move");
            symlink(outside, directory).expect("link");
        }),
        ("directory in place of the helper", |scratch, pair| {
            fs::remove_file(scratch.home().join(pair[1])).expect("remove");
            fs::create_dir(scratch.home().join(pair[1])).expect("directory");
        }),
    ];
    for pair in [DIRECTORY_PAIR, FLAT_PAIR] {
        for (label, arrange) in cases {
            for args in [&["init"][..], &["refresh"]] {
                // Flat files sit in `extensions` itself, and other installers refuse that link.
                if label == "linked directory" && pair == FLAT_PAIR {
                    continue;
                }
                let context = format!("{label} {pair:?} {args:?}");
                let scratch = Scratch::new();
                scratch.install(pair);
                arrange(&scratch, pair);
                // Router entries and every link target; `init` adds unrelated files nearby.
                let router = || -> Snapshot {
                    snapshot(scratch.root())
                        .into_iter()
                        .filter(|(path, ..)| {
                            let path = path.to_string_lossy();
                            path.contains("jev-auto") || path.contains("outside")
                        })
                        .collect()
                };
                let before = router();
                let output = scratch.succeed(args);
                for needle in [
                    "preserved",
                    "automatic provider requests",
                    "move it out",
                    "jev-auto",
                ] {
                    assert!(output.contains(needle), "{context}: {needle}: {output}");
                }
                assert_eq!(router(), before, "{context}");
                assert!(!scratch.exists(BACKUPS), "{context}: backed up");
                assert_refresh_is_idle(&scratch, &context);
            }
        }
    }
}

#[test]
fn a_preserved_pair_does_not_block_the_other_location() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    scratch.install(FLAT_PAIR);
    scratch.write(HELPER, EDITED);
    let receipt = receipt_for(SHIPPED_ENTRYPOINT, SHIPPED_HELPER);
    scratch.write(RECEIPT, &receipt);
    scratch.succeed(&["refresh"]);
    assert!(!scratch.exists(FLAT_ENTRYPOINT) && !scratch.exists(FLAT_HELPER));
    assert_eq!(scratch.read(ENTRYPOINT), SHIPPED_ENTRYPOINT);
    assert_eq!(scratch.read(HELPER), EDITED);
    assert_eq!(scratch.read(RECEIPT), receipt);
}

#[test]
fn extra_files_in_the_extension_directory_survive() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    let extra = ".pi/agent/extensions/jev-auto/notes.md";
    scratch.write(extra, EDITED);
    let output = scratch.succeed(&["refresh"]);
    assert!(output.contains("other files"), "{output}");
    assert_eq!(scratch.read(extra), EDITED);
    assert!(!scratch.exists(ENTRYPOINT) && !scratch.exists(HELPER));
    assert_refresh_is_idle(&scratch, "extra files");
}

const BROKEN_REGISTRATION: &str = ".local/state/lgtm/pi-installations/broken.json";

// `lgtm update` discards a failing refresh's output, so nothing may be retired
// until a refresh can report it.
#[test]
fn a_failed_registered_refresh_retires_nothing_until_the_next_good_one() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    scratch.write(BROKEN_REGISTRATION, "{ not json");
    let output = scratch.run(&["refresh"]);
    assert!(!output.status.success(), "{}", text(&output));
    let error = String::from_utf8_lossy(&output.stderr);
    for needle in ["invalid Pi installation", "retirement did not run"] {
        assert!(error.contains(needle), "{needle}: {error}");
    }
    assert_eq!(scratch.read(ENTRYPOINT), SHIPPED_ENTRYPOINT);
    assert_eq!(scratch.read(HELPER), SHIPPED_HELPER);
    assert!(!scratch.exists(BACKUPS));

    fs::remove_file(scratch.home().join(BROKEN_REGISTRATION)).expect("repair");
    let repaired = scratch.succeed(&["refresh"]);
    assert!(repaired.contains("retired JEV Auto files"), "{repaired}");
    assert_retired(&scratch, DIRECTORY_PAIR, "repaired refresh");
}

#[test]
fn a_failed_refresh_without_router_files_says_nothing_about_them() {
    let scratch = Scratch::new();
    scratch.write(BROKEN_REGISTRATION, "{ not json");
    let output = scratch.run(&["refresh"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(!text(&output).contains("JEV Auto"), "{}", text(&output));
}

#[cfg(all(target_arch = "x86_64", any(target_os = "linux", target_os = "macos")))]
#[test]
fn already_current_update_retires_only_after_a_good_refresh() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    scratch.write(BROKEN_REGISTRATION, "{ not json");
    let version = format!("v{}", env!("CARGO_PKG_VERSION"));
    let args = ["update", "--version", version.as_str()];
    let failed = scratch.run(&args);
    assert!(!failed.status.success(), "{}", text(&failed));
    assert_eq!(scratch.read(ENTRYPOINT), SHIPPED_ENTRYPOINT);

    fs::remove_file(scratch.home().join(BROKEN_REGISTRATION)).expect("repair");
    let output = scratch.succeed(&args);
    for needle in ["already current", "retired JEV Auto files", "/reload"] {
        assert!(output.contains(needle), "{needle}: {output}");
    }
    assert_retired(&scratch, DIRECTORY_PAIR, "repaired update");
}

// Restores the mode on drop so the scratch directory can always be removed.
#[cfg(unix)]
struct Mode(PathBuf, fs::Permissions);

#[cfg(unix)]
impl Mode {
    // `None` when the mode does not bind this user, as for root.
    fn set(path: PathBuf, mode: u32) -> Option<Self> {
        use std::os::unix::fs::PermissionsExt;
        let original = fs::metadata(&path).expect("metadata").permissions();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("restrict");
        let guard = Self(path, original);
        let unrestricted = match mode {
            0 => fs::File::open(&guard.0).is_ok(),
            _ => tempfile_in(&guard.0),
        };
        (!unrestricted).then_some(guard)
    }
}

#[cfg(unix)]
fn tempfile_in(directory: &Path) -> bool {
    let probe = directory.join("permission-probe");
    let written = fs::write(&probe, "").is_ok();
    if written {
        fs::remove_file(probe).expect("probe cleanup");
    }
    written
}

#[cfg(unix)]
impl Drop for Mode {
    fn drop(&mut self) {
        // Best effort: a failure only leaves a scratch directory behind.
        let _ = fs::set_permissions(&self.0, self.1.clone());
    }
}

#[cfg(unix)]
#[test]
fn an_unwritable_extensions_directory_leaves_a_note_about_the_empty_directory() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    let extensions = scratch.home().join(".pi/agent/extensions");
    let Some(_mode) = Mode::set(extensions, 0o500) else {
        return;
    };
    let output = scratch.succeed(&["refresh"]);
    for needle in ["retired JEV Auto files", "could not remove the empty"] {
        assert!(output.contains(needle), "{needle}: {output}");
    }
    assert!(!scratch.exists(ENTRYPOINT) && !scratch.exists(HELPER));
}

#[cfg(unix)]
#[test]
fn a_partial_failure_names_what_was_already_retired() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    scratch.install(FLAT_PAIR);
    let extensions = scratch.home().join(".pi/agent/extensions");
    let Some(_mode) = Mode::set(extensions, 0o500) else {
        return;
    };
    let output = scratch.run(&["refresh"]);
    assert!(!output.status.success(), "{}", text(&output));
    let error = String::from_utf8_lossy(&output.stderr);
    let [retired_index, retired_helper] =
        DIRECTORY_PAIR.map(|file| scratch.home().join(file).display().to_string());
    for needle in [
        "LGTM installations:",
        "already retired",
        &retired_index,
        &retired_helper,
        BACKUPS,
        "/reload",
        "may still make automatic provider requests",
    ] {
        assert!(error.contains(needle), "{needle}: {error}");
    }
    assert_eq!(scratch.read(FLAT_ENTRYPOINT), SHIPPED_ENTRYPOINT);
    assert_eq!(scratch.read(FLAT_HELPER), SHIPPED_HELPER);
}

#[test]
fn a_leftover_empty_directory_is_removed() {
    for flat in [false, true] {
        let scratch = Scratch::new();
        let directory = scratch.home().join(".pi/agent/extensions/jev-auto");
        fs::create_dir_all(&directory).expect("leftover");
        if flat {
            scratch.install(FLAT_PAIR);
        }
        let output = scratch.succeed(&["refresh"]);
        assert!(!directory.exists(), "flat={flat}: {output}");
        assert_eq!(output.contains("JEV Auto"), flat, "{output}");
        assert_refresh_is_idle(&scratch, "leftover directory");
    }
}

#[test]
fn a_lone_edited_helper_is_preserved_without_a_request_warning() {
    for helper in [HELPER, FLAT_HELPER] {
        let scratch = Scratch::new();
        scratch.write(helper, EDITED);
        let output = scratch.succeed(&["refresh"]);
        assert!(output.contains("preserved the JEV Auto pair"), "{output}");
        assert!(!output.contains("provider requests"), "{output}");
        assert_eq!(scratch.read(helper), EDITED);
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_preserves_its_pair() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    let Some(_mode) = Mode::set(scratch.home().join(ENTRYPOINT), 0) else {
        return;
    };
    let output = scratch.succeed(&["refresh"]);
    for needle in ["cannot be read", "automatic provider requests"] {
        assert!(output.contains(needle), "{needle}: {output}");
    }
    assert!(scratch.exists(ENTRYPOINT));
    assert_eq!(scratch.read(HELPER), SHIPPED_HELPER);
    assert!(!scratch.exists(BACKUPS));
}

#[cfg(unix)]
#[test]
fn a_backup_collision_stops_before_anything_changes() {
    let collisions = [("index", SHIPPED_ENTRYPOINT), ("gates", SHIPPED_HELPER)];
    for (role, contents) in collisions {
        for linked in [false, true] {
            for args in [&["init"][..], &["init", "--dry-run"], &["refresh"]] {
                let context = format!("{role} linked={linked} {args:?}");
                let scratch = Scratch::new();
                scratch.install(DIRECTORY_PAIR);
                let taken = backup(role, contents);
                if linked {
                    // Identical bytes behind a link are still not our backup.
                    let outside = scratch.root().join("outside.bak");
                    fs::write(&outside, contents).expect("outside");
                    fs::create_dir_all(scratch.home().join(BACKUPS)).expect("backups");
                    std::os::unix::fs::symlink(outside, scratch.home().join(&taken)).expect("link");
                } else {
                    scratch.write(&taken, EDITED);
                }
                let before = snapshot(&scratch.home());
                let output = scratch.run(args);
                let combined = text(&output);
                assert!(!output.status.success(), "{context}: {combined}");
                assert!(combined.contains(&taken), "{context}: {combined}");
                let source = if role == "index" { ENTRYPOINT } else { HELPER };
                assert!(combined.contains(source), "{context}: {combined}");
                // A failed refresh reports the pending retirement instead.
                if args[0] == "init" {
                    let warning = "may still make automatic provider requests";
                    assert!(combined.contains(warning), "{context}: {combined}");
                }
                assert_eq!(snapshot(&scratch.home()), before, "{context}");
                assert!(!scratch.work().join(".lgtm").exists(), "{context}");
            }
        }
    }
}

#[test]
fn identical_backups_are_reused_and_an_interrupted_retirement_converges() {
    let scratch = Scratch::new();
    // The state after an interruption: backups exist and the entry point is gone.
    scratch.write(HELPER, SHIPPED_HELPER);
    scratch.write(&backup("index", SHIPPED_ENTRYPOINT), SHIPPED_ENTRYPOINT);
    scratch.write(&backup("gates", SHIPPED_HELPER), SHIPPED_HELPER);
    let kept = snapshot(&scratch.home().join(BACKUPS));
    scratch.succeed(&["refresh"]);
    assert_retired(&scratch, DIRECTORY_PAIR, "interrupted");
    assert_eq!(snapshot(&scratch.home().join(BACKUPS)), kept);
    assert_refresh_is_idle(&scratch, "interrupted");
}

#[test]
fn saved_bytes_restore_the_original_install() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    scratch.succeed(&["refresh"]);
    for ((relative, contents), role) in DIRECTORY_PAIR
        .into_iter()
        .zip(SHIPPED)
        .zip(["index", "gates"])
    {
        let saved = scratch.read(&backup(role, contents));
        scratch.write(relative, &saved);
        assert_eq!(digest(&scratch.read(relative)), digest(contents));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for (relative, mode) in [
            (BACKUPS.to_string(), 0o700),
            (backup("index", SHIPPED_ENTRYPOINT), 0o600),
        ] {
            let metadata = fs::metadata(scratch.home().join(&relative)).expect("backup");
            assert_eq!(metadata.permissions().mode() & 0o777, mode, "{relative}");
        }
    }
    scratch.succeed(&["refresh"]);
    assert_retired(&scratch, DIRECTORY_PAIR, "restored");
}

#[test]
fn dry_run_describes_retirement_and_writes_nothing() {
    for args in [
        &["init", "--dry-run"][..],
        &["init", "--global", "--dry-run"],
    ] {
        let scratch = Scratch::new();
        scratch.install(DIRECTORY_PAIR);
        scratch.install(FLAT_PAIR);
        scratch.write(FLAT_HELPER, EDITED);
        scratch.write(RECEIPT, &receipt_for(SHIPPED_ENTRYPOINT, SHIPPED_HELPER));
        let before = snapshot(&scratch.home());
        let output = scratch.succeed(args);
        assert!(output.contains("would retire"), "{output}");
        assert!(output.contains("preserved"), "{output}");
        assert_eq!(snapshot(&scratch.home()), before, "{args:?}");
    }
}

#[cfg(all(target_arch = "x86_64", any(target_os = "linux", target_os = "macos")))]
#[test]
fn already_current_pinned_update_retires_the_router() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    let version = format!("v{}", env!("CARGO_PKG_VERSION"));
    let checked = scratch.succeed(&["update", "--check", "--version", &version]);
    assert!(scratch.exists(ENTRYPOINT), "check wrote: {checked}");
    let output = scratch.succeed(&["update", "--version", &version]);
    assert!(output.contains("already current"), "{output}");
    assert_retired(&scratch, DIRECTORY_PAIR, "pinned update");
}

#[test]
fn concurrent_refreshes_converge() {
    for _ in 0..5 {
        let scratch = Scratch::new();
        scratch.install(DIRECTORY_PAIR);
        scratch.install(FLAT_PAIR);
        scratch.write(RECEIPT, &receipt_for(SHIPPED_ENTRYPOINT, SHIPPED_HELPER));
        let children = [(); 2].map(|()| spawn(&mut scratch.command(&["refresh"], &scratch.home())));
        for output in children.map(finish) {
            assert!(output.status.success(), "{}", text(&output));
        }
        assert_retired(&scratch, DIRECTORY_PAIR, "concurrent");
        assert_retired(&scratch, FLAT_PAIR, "concurrent");
        assert!(scratch.exists(RECEIPT));
    }
}

#[test]
fn a_relative_home_is_rejected_without_writing() {
    let scratch = Scratch::new();
    let output = finish(spawn(
        &mut scratch.command(&["refresh"], Path::new("relative-home")),
    ));
    assert!(!output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("HOME"), "{}", text(&output));
    assert!(!scratch.work().join("relative-home").exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_home_root_is_accepted() {
    let scratch = Scratch::new();
    scratch.install(DIRECTORY_PAIR);
    let linked = scratch.root().join("linked-home");
    std::os::unix::fs::symlink(scratch.home(), &linked).expect("link");
    let output = finish(spawn(&mut scratch.command(&["refresh"], &linked)));
    assert!(output.status.success(), "{}", text(&output));
    assert_retired(&scratch, DIRECTORY_PAIR, "symlinked HOME");
}
