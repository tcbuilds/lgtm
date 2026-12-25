use std::process::Command;

use serde_json::Value;

#[cfg(unix)]
mod common;

#[test]
fn policy_list_exposes_the_embedded_registry() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["policy", "list", "--json"])
        .output()
        .expect("policy list starts");
    assert!(output.status.success());
    let rules: Value = serde_json::from_slice(&output.stdout).expect("policy list is JSON");
    let embedded = lgtm::policy::load_embedded_registry().expect("embedded registry");
    assert_eq!(rules.as_array().expect("rule array").len(), embedded.len());
    assert_eq!(rules[0]["id"], "no-committed-secrets");
}

#[test]
fn policy_list_text_includes_capability_columns() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["policy", "list"])
        .output()
        .expect("policy list starts");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("MECHANISM\tCONFIDENCE\tSTAGE"));
    assert!(text.contains("no-committed-secrets\tmust\terror\tstatic\tnative\thigh"));
}

#[test]
fn policy_show_reports_unknown_rule_without_panicking() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["policy", "show", "not-a-rule"])
        .output()
        .expect("policy show starts");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown rule"));
}

#[test]
fn policy_drift_accepts_a_previous_release_export() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args([
            "policy",
            "drift",
            "--candidate",
            "tests/fixtures/legacy-export.json",
            "--json",
        ])
        .output()
        .expect("policy drift starts");
    assert!(
        output.status.success(),
        "legacy candidate must produce a drift report: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("drift report is JSON");
    assert!(
        report["added"]
            .as_array()
            .is_some_and(|ids| { ids.iter().any(|id| id == "legacy-drift-fixture") })
    );
}

#[test]
fn policy_show_text_exposes_examples_and_limitations() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["policy", "show", "external-call-timeout"])
        .output()
        .expect("policy show starts");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("mechanism: native"));
    assert!(
        text.contains("examples: good: satisfy External calls require timeouts; bad: bypass it")
    );
    assert!(!text.contains("provenance:"));
}

#[test]
fn policy_explain_is_read_only_and_reports_selection_reasons() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["policy", "explain", "--file", "src/main.rs", "--json"])
        .output()
        .expect("policy explain starts");
    assert!(output.status.success());
    let report: Value = serde_json::from_slice(&output.stdout).expect("explain is JSON");
    assert_eq!(report["file"], "src/main.rs");
    assert!(
        report["decisions"]
            .as_array()
            .expect("decisions")
            .iter()
            .all(|decision| {
                decision["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty())
            })
    );
    assert!(
        report["packet"]
            .as_str()
            .is_some_and(|packet| packet.contains("Verification required"))
    );
}

#[test]
fn policy_explain_selects_secrets_for_dotenv_files() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["policy", "explain", "--file", ".env"])
        .output()
        .expect("policy explain starts");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("  + no-committed-secrets (all scope and activation conditions matched)")
    );
    assert!(!text.contains("  - no-committed-secrets ("));
}

#[test]
fn policy_explain_selects_secrets_for_nested_dotenv_variants() {
    for file in [
        ".env.local",
        "config/.env.local",
        "services/api/.env.production",
        "deploy/staging/.env",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["policy", "explain", "--file", file])
            .output()
            .expect("policy explain starts");
        assert!(output.status.success(), "explain failed for {file}");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            text.contains("  + no-committed-secrets (all scope and activation conditions matched)"),
            "nested dotenv file {file} did not select no-committed-secrets:\n{text}"
        );
    }
}

#[test]
fn policy_explain_rejects_names_that_only_contain_dotenv_text() {
    for file in ["environment.rs", "dotenv_parser.py"] {
        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["policy", "explain", "--file", file])
            .output()
            .expect("policy explain starts");
        assert!(output.status.success(), "explain failed for {file}");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(
            !text.contains("  + no-committed-secrets ("),
            "non-dotenv file {file} selected no-committed-secrets:\n{text}"
        );
    }
}

#[test]
fn policy_explain_covers_backend_frontend_rust_docs_and_unknown_files() {
    for file in [
        "tests/fixtures/context-fastapi/routes.py",
        "tests/fixtures/context-react/App.tsx",
        "tests/fixtures/context-rust/lib.rs",
        "templates/claude-rules/README.md",
        "tests/fixtures/unknown-file.txt",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["policy", "explain", "--file", file, "--json"])
            .output()
            .expect("policy explain starts");
        assert!(output.status.success(), "explain failed for {file}");
        let report: Value = serde_json::from_slice(&output.stdout).expect("explain JSON");
        assert_eq!(report["file"], file);
        assert!(report["decisions"].is_array());
    }
}

#[test]
fn policy_examples_keeps_full_guidance_out_of_default_context() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args([
            "policy",
            "examples",
            "typescript-no-any",
            "--language",
            "typescript",
        ])
        .output()
        .expect("policy examples starts");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("language: typescript"));
    assert!(text.contains("good: use the supported pattern"));
    assert!(text.contains("limitations:"));
}

#[test]
fn policy_coverage_reports_every_normative_section() {
    let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["policy", "coverage", "--json"])
        .output()
        .expect("policy coverage starts");
    assert!(output.status.success());
    let ledger: Value = serde_json::from_slice(&output.stdout).expect("coverage is JSON");
    let sections = ledger["sections"].as_array().expect("section array");
    assert_eq!(sections.len(), 34);
    assert!(sections.iter().any(|section| {
        section["heading"] == "Non-Negotiable Rules" && section["status"] == "partial"
    }));
}

/// Publication safety of `policy add`, `docs` and `export` through the binary.
#[cfg(unix)]
mod publication {
    use std::collections::BTreeMap;
    use std::fs::{self, Permissions};
    use std::io::Write;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::time::{Duration, Instant};

    use serde_json::Value;
    use sha2::{Digest, Sha256};

    use super::common::TempRepo;

    const LGTM: &str = env!("CARGO_BIN_EXE_lgtm");

    /// Run to completion within a deadline. Each command here prints one line,
    /// so the pipes cannot fill while the child is polled.
    fn run_bounded(command: &mut Command) -> (u32, Output) {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("process starts");
        let pid = child.id();
        let deadline = Instant::now() + Duration::from_secs(30);
        while child.try_wait().expect("child state").is_none() {
            if Instant::now() >= deadline {
                // The panic reports the timeout; cleanup is best effort.
                let _ = child.kill();
                let _ = child.wait();
                panic!("command exceeded its deadline: {command:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        (pid, child.wait_with_output().expect("output captured"))
    }

    fn policy(args: &[&str], paths: &[(&str, &Path)]) -> Command {
        let mut command = Command::new(LGTM);
        command.arg("policy").args(args);
        for (flag, path) in paths {
            command.arg(flag).arg(path);
        }
        command
    }

    /// Run `plant` in a shell that then `exec`s `command`, so `$$` in `plant` is
    /// the PID lgtm runs under. `$1` and `$2` are `paths`.
    fn run_planted(plant: &str, paths: [&Path; 2], command: &Command) -> (u32, Output) {
        let mut shell = Command::new("sh");
        shell
            .arg("-c")
            .arg(format!("{plant} && shift 2 && exec \"$@\""))
            .arg("sh")
            .args(paths)
            .arg(command.get_program())
            .args(command.get_args());
        run_bounded(&mut shell)
    }

    #[track_caller]
    fn assert_exit(output: &Output, code: i32) {
        assert_eq!(
            output.status.code(),
            Some(code),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Sorted names in `directory`: an exact match proves there is no residue.
    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(directory)
            .expect("list directory")
            .map(|entry| {
                let name = entry.expect("directory entry").file_name();
                name.into_string().expect("UTF-8 name")
            })
            .collect();
        names.sort();
        names
    }

    /// Every entry under `root`, with file contents; directories map to `None`.
    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut entries = BTreeMap::new();
        for name in names(root) {
            let path = root.join(&name);
            if path.is_dir() {
                for (child, contents) in snapshot(&path) {
                    entries.insert(Path::new(&name).join(child), contents);
                }
                entries.insert(PathBuf::from(name), None);
            } else {
                let contents = fs::read(&path).expect("file contents");
                entries.insert(PathBuf::from(name), Some(contents));
            }
        }
        entries
    }

    /// Removes write permission until dropped, so the fixture can be cleaned up.
    struct ReadOnly(PathBuf);

    impl ReadOnly {
        /// `None`, with a notice, when this process can write regardless (root).
        fn new(directory: &Path) -> Option<Self> {
            fs::set_permissions(directory, Permissions::from_mode(0o500)).expect("read-only");
            let guard = Self(directory.to_path_buf());
            let probe = directory.join("probe");
            if fs::write(&probe, "").is_err() {
                return Some(guard);
            }
            fs::remove_file(probe).expect("remove probe");
            // Written to the stream directly: libtest captures `eprintln!`.
            writeln!(
                std::io::stderr(),
                "SKIPPED: permissions do not stop writes to {}",
                directory.display()
            )
            .expect("skip notice");
            None
        }
    }

    impl Drop for ReadOnly {
        fn drop(&mut self) {
            // Best effort: a failure only leaves a temporary fixture behind.
            let _ = fs::set_permissions(&self.0, Permissions::from_mode(0o700));
        }
    }

    /// A one-rule registry and a second rule to add, in separate directories.
    struct AddFixture {
        repo: TempRepo,
        registry: PathBuf,
        rule: PathBuf,
    }

    impl AddFixture {
        fn new() -> Self {
            let rules = lgtm::policy::load_embedded_registry().expect("embedded registry");
            let repo = TempRepo::new();
            let json = |value| serde_json::to_string(value).expect("serialize rule");
            repo.write("policy/rules.json", &format!("[{}]", json(&rules[0])));
            repo.write("rule.json", &json(&rules[1]));
            let registry = repo.path().join("policy/rules.json");
            fs::set_permissions(&registry, Permissions::from_mode(0o640)).expect("registry mode");
            let rule = repo.path().join("rule.json");
            Self {
                repo,
                registry,
                rule,
            }
        }

        fn command(&self) -> Command {
            policy(
                &["add"],
                &[("--registry", &self.registry), ("--rule", &self.rule)],
            )
        }

        fn rule_count(&self) -> usize {
            let registry = self.repo.read_json("policy/rules.json");
            registry.as_array().expect("registry array").len()
        }
    }

    #[test]
    fn policy_add_replaces_the_registry_keeping_its_mode() {
        let fixture = AddFixture::new();
        let (_, output) = run_bounded(&mut fixture.command());
        assert_exit(&output, 0);
        assert_eq!(fixture.rule_count(), 2);
        let metadata = fs::metadata(&fixture.registry).expect("registry metadata");
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o640);
        assert_eq!(names(&fixture.repo.path().join("policy")), ["rules.json"]);
    }

    #[test]
    fn policy_add_rejects_invalid_input_without_touching_the_registry() {
        let fixture = AddFixture::new();
        fixture.repo.write("rule.json", "{\"id\":\"incomplete\"}");
        let before = fs::read(&fixture.registry).expect("registry");
        let (_, output) = run_bounded(&mut fixture.command());
        assert_exit(&output, 1);
        assert_eq!(fs::read(&fixture.registry).expect("registry"), before);
        assert_eq!(names(&fixture.repo.path().join("policy")), ["rules.json"]);
    }

    #[test]
    fn policy_add_ignores_a_link_planted_at_the_former_staging_name() {
        let fixture = AddFixture::new();
        fixture.repo.write("sentinel", "sentinel");
        let sentinel = fixture.repo.path().join("sentinel");

        let (pid, output) = run_planted(
            "ln -s -- \"$1\" \"$2.tmp-$$\"",
            [&sentinel, &fixture.registry],
            &fixture.command(),
        );

        assert_exit(&output, 0);
        assert_eq!(fixture.repo.read("sentinel"), "sentinel");
        assert!(!fixture.registry.is_symlink() && fixture.registry.is_file());
        assert_eq!(fixture.rule_count(), 2);
        let planted = format!("rules.json.tmp-{pid}");
        let link = fixture.repo.path().join("policy").join(&planted);
        assert_eq!(fs::read_link(link).expect("planted link"), sentinel);
        assert_eq!(
            names(&fixture.repo.path().join("policy")),
            ["rules.json".to_string(), planted]
        );
    }

    #[test]
    fn policy_add_staging_failure_keeps_the_old_registry() {
        let fixture = AddFixture::new();
        let directory = fixture.repo.path().join("policy");
        let before = snapshot(&directory);
        let Some(_read_only) = ReadOnly::new(&directory) else {
            return;
        };
        let (_, output) = run_bounded(&mut fixture.command());
        assert_exit(&output, 1);
        assert_eq!(snapshot(&directory), before);
    }

    #[test]
    fn policy_docs_ignores_entries_planted_at_the_former_staging_name() {
        for kind in ["file", "directory", "symlink"] {
            let repo = TempRepo::new();
            repo.write("sentinel", "sentinel");
            let planted = repo.path().join("matrix.lgtm.tmp");
            match kind {
                "file" => repo.write("matrix.lgtm.tmp", "planted"),
                "directory" => repo.write("matrix.lgtm.tmp/sentinel", "planted"),
                _ => symlink("sentinel", &planted).expect("planted link"),
            }
            let matrix = repo.path().join("matrix.md");

            let (_, output) = run_bounded(&mut policy(&["docs"], &[("--output", &matrix)]));
            assert_exit(&output, 0);
            let mut check = policy(&["docs", "--check"], &[("--output", &matrix)]);
            assert_exit(&run_bounded(&mut check).1, 0);

            match kind {
                "file" => assert_eq!(repo.read("matrix.lgtm.tmp"), "planted"),
                "directory" => assert_eq!(repo.read("matrix.lgtm.tmp/sentinel"), "planted"),
                _ => assert_eq!(
                    fs::read_link(&planted).expect("link"),
                    Path::new("sentinel")
                ),
            }
            assert_eq!(repo.read("sentinel"), "sentinel", "{kind}");
            assert_eq!(
                names(repo.path()),
                ["matrix.lgtm.tmp", "matrix.md", "sentinel"],
                "{kind}"
            );
        }
    }

    #[test]
    fn policy_docs_publish_failure_keeps_the_existing_output() {
        let repo = TempRepo::new();
        repo.write("matrix.md/sentinel", "sentinel");
        let before = snapshot(repo.path());
        let matrix = repo.path().join("matrix.md");
        let (_, output) = run_bounded(&mut policy(&["docs"], &[("--output", &matrix)]));
        assert_exit(&output, 1);
        assert_eq!(snapshot(repo.path()), before);
    }

    fn export(output: &Path, force: bool) -> Command {
        let args: &[&str] = if force {
            &["export", "--force"]
        } else {
            &["export"]
        };
        policy(args, &[("--output", output)])
    }

    /// The manifest and the files on disk must describe exactly each other.
    #[track_caller]
    fn assert_complete_bundle(bundle: &Path) {
        let mut files = snapshot(bundle);
        files.retain(|_, contents| contents.is_some());
        let manifest = files
            .remove(Path::new("manifest.json"))
            .flatten()
            .expect("manifest");
        let manifest: Value = serde_json::from_slice(&manifest).expect("manifest JSON");
        let listed = manifest["files"].as_array().expect("manifest files");
        assert!(!listed.is_empty());
        for entry in listed {
            let path = entry["path"].as_str().expect("manifest path");
            let contents = files
                .remove(Path::new(path))
                .flatten()
                .unwrap_or_else(|| panic!("{path} is missing"));
            assert_eq!(entry["bytes"], contents.len(), "{path}");
            assert_eq!(
                entry["sha256"],
                format!("{:x}", Sha256::digest(&contents)),
                "{path}"
            );
        }
        assert!(files.is_empty(), "unlisted files: {:?}", files.keys());
    }

    #[test]
    fn policy_export_ignores_entries_planted_at_the_former_staging_name() {
        let plants = [
            ("file", "printf planted > \"$1/.lgtm-export-$$\""),
            (
                "directory",
                "mkdir \"$1/.lgtm-export-$$\" && printf planted > \"$1/.lgtm-export-$$/sentinel\"",
            ),
            ("symlink", "ln -s -- \"$2\" \"$1/.lgtm-export-$$\""),
        ];
        for (kind, plant) in plants {
            let repo = TempRepo::new();
            repo.write("outside/sentinel", "outside");
            let outside = repo.path().join("outside");
            let bundle = repo.path().join("bundle");

            let paths = [repo.path(), outside.as_path()];
            let (pid, output) = run_planted(plant, paths, &export(&bundle, false));

            assert_exit(&output, 0);
            assert_complete_bundle(&bundle);
            let name = format!(".lgtm-export-{pid}");
            match kind {
                "file" => assert_eq!(repo.read(&name), "planted"),
                "directory" => assert_eq!(repo.read(&format!("{name}/sentinel")), "planted"),
                _ => assert_eq!(
                    fs::read_link(repo.path().join(&name)).expect("link"),
                    outside
                ),
            }
            assert_eq!(repo.read("outside/sentinel"), "outside", "{kind}");
            assert_eq!(names(repo.path()), [&name, "bundle", "outside"], "{kind}");
        }
    }

    #[test]
    fn policy_export_replaces_an_existing_bundle_only_with_force() {
        let repo = TempRepo::new();
        repo.write("bundle/sentinel", "sentinel");
        let bundle = repo.path().join("bundle");
        let before = snapshot(repo.path());

        let (_, refused) = run_bounded(&mut export(&bundle, false));
        assert_exit(&refused, 1);
        assert_eq!(snapshot(repo.path()), before);

        let (_, forced) = run_bounded(&mut export(&bundle, true));
        assert_exit(&forced, 0);
        assert!(!bundle.join("sentinel").exists());
        assert_complete_bundle(&bundle);
        assert_eq!(names(repo.path()), ["bundle"]);
    }

    /// Make `locked` read-only, then require a forced export to fail cleanly.
    fn assert_failed_replacement_keeps_bundle(locked: &str, expected_error: &str) {
        let repo = TempRepo::new();
        repo.write("parent/bundle/sentinel", "sentinel");
        let before = snapshot(repo.path());
        let Some(_read_only) = ReadOnly::new(&repo.path().join(locked)) else {
            return;
        };
        let bundle = repo.path().join("parent/bundle");
        let (_, output) = run_bounded(&mut export(&bundle, true));
        assert_exit(&output, 1);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected_error), "{stderr}");
        assert_eq!(snapshot(repo.path()), before);
    }

    #[test]
    fn policy_export_staging_failure_keeps_the_old_bundle() {
        assert_failed_replacement_keeps_bundle("parent", "create export staging");
    }

    /// Moving a directory to a new parent needs write access to it, so a
    /// read-only bundle makes the exchange itself fail after staging.
    #[cfg(target_os = "linux")]
    #[test]
    fn policy_export_exchange_failure_keeps_the_old_bundle() {
        assert_failed_replacement_keeps_bundle(
            "parent/bundle",
            "the existing bundle was left unchanged",
        );
    }

    #[test]
    fn policy_export_replaces_the_bundle_holding_the_working_directory() {
        for (bundle, cwd, output) in [
            ("bundle", "bundle", "../bundle"),
            ("dd", "dd/in", "../../dd"),
        ] {
            let repo = TempRepo::new();
            repo.write(&format!("{cwd}/sentinel"), "sentinel");
            let mut command = export(Path::new(output), true);
            command.current_dir(repo.path().join(cwd));

            let (_, forced) = run_bounded(&mut command);

            assert_exit(&forced, 0);
            assert_complete_bundle(&repo.path().join(bundle));
            assert_eq!(names(repo.path()), [bundle], "{output}");
        }
    }

    /// Gives every directory under the root write access again on drop.
    struct RestoreModes(PathBuf);

    impl Drop for RestoreModes {
        fn drop(&mut self) {
            let mut pending = vec![self.0.clone()];
            while let Some(directory) = pending.pop() {
                // Best effort: a failure only leaves a temporary fixture behind.
                let _ = fs::set_permissions(&directory, Permissions::from_mode(0o700));
                let Ok(entries) = fs::read_dir(directory) else {
                    continue;
                };
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        pending.push(entry.path());
                    }
                }
            }
        }
    }

    #[test]
    fn policy_export_reports_a_replaced_bundle_it_cannot_remove() {
        let repo = TempRepo::new();
        repo.write("bundle/locked/file", "kept");
        let bundle = repo.path().join("bundle");
        let locked = bundle.join("locked");
        let _restore = RestoreModes(repo.path().to_path_buf());
        // Only the root skip is wanted from this guard; the mode is then 0555.
        let Some(_read_only) = ReadOnly::new(&locked) else {
            return;
        };
        fs::set_permissions(&locked, Permissions::from_mode(0o555)).expect("locked mode");

        let (_, forced) = run_bounded(&mut export(&bundle, true));

        assert_exit(&forced, 0);
        assert_complete_bundle(&bundle);
        let stdout = String::from_utf8_lossy(&forced.stdout);
        assert!(stdout.contains("could not be fully removed"), "{stdout}");
        let (_, leftover) = stdout
            .trim_end()
            .split_once("left at ")
            .expect("leftover path");
        let leftover = Path::new(leftover);
        assert!(leftover.is_absolute(), "{stdout}");
        assert_eq!(
            fs::read_to_string(leftover.join("locked/file")).expect("leftover file"),
            "kept"
        );
    }

    #[test]
    fn policy_export_refuses_an_output_ending_in_a_parent_component() {
        let repo = TempRepo::new();
        repo.write("work/sentinel", "sentinel");
        let before = snapshot(repo.path());

        for output in ["..", "new/..", "new/deeper/.."] {
            for force in [false, true] {
                let mut command = export(Path::new(output), force);
                command.current_dir(repo.path().join("work"));

                let (_, refused) = run_bounded(&mut command);

                assert_exit(&refused, 1);
                let stderr = String::from_utf8_lossy(&refused.stderr);
                assert!(
                    stderr.contains("must be a dedicated directory"),
                    "{output}: {stderr}"
                );
                assert_eq!(snapshot(repo.path()), before, "{output}");
            }
        }
    }

    #[test]
    fn policy_export_accepts_a_trailing_slash() {
        let repo = TempRepo::new();
        let bundle = repo.path().join("bundle/");

        let (_, created) = run_bounded(&mut export(&bundle, false));
        assert_exit(&created, 0);
        assert_complete_bundle(&bundle);

        repo.write("bundle/sentinel", "sentinel");
        let (_, forced) = run_bounded(&mut export(&bundle, true));
        assert_exit(&forced, 0);
        assert_complete_bundle(&bundle);
        assert_eq!(names(repo.path()), ["bundle"]);
    }
}
