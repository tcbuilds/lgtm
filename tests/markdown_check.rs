//! The explicit full check also lints Markdown, as warnings only.
//!
//! Tests that need the real markdownlint CLI print a skip notice and return
//! when it is absent, as the gitleaks tests do. Failure modes use stand-ins.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

mod common;
use common::TempRepo;

#[path = "markdown_check/opt_out.rs"]
mod opt_out;

/// Trailing spaces on line 3 violate MD009 and nothing else.
const BAD: &str = "# Title\n\ntrailing   \n";
const GOOD: &str = "# Title\n\ntext\n";
const CLEAN: &str = ": > \"$3\"";

struct Fixture {
    repo: TempRepo,
    home: TempRepo,
    path: String,
}

impl Fixture {
    /// A Git repository checked with the caller's `PATH`.
    fn new() -> Self {
        let fixture = Self {
            repo: TempRepo::new(),
            home: TempRepo::new(),
            path: std::env::var("PATH").expect("PATH is set"),
        };
        fixture.git(&["init", "--quiet"]);
        fixture.repo.write("src/app.sh", "#!/bin/sh\nexit 0\n");
        fixture
    }

    /// A repository whose `PATH` holds only Git and an optional stand-in.
    fn with_stand_in(script: Option<&str>) -> Self {
        let mut fixture = Self::new();
        let bin = fixture.home.path().join("bin");
        std::fs::create_dir(&bin).expect("stand-in directory");
        let git = std::env::split_paths(&fixture.path)
            .map(|directory| directory.join("git"))
            .find(|candidate| candidate.is_file())
            .expect("git on PATH");
        std::os::unix::fs::symlink(git, bin.join("git")).expect("git link");
        if let Some(body) = script {
            let log = fixture.log_path();
            let script = format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 0.0.1; exit 0; fi\n\
                 echo run >> '{}'\n{body}\n",
                log.display()
            );
            fixture.home.write("bin/markdownlint", &script);
            let tool = bin.join("markdownlint");
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700))
                .expect("stand-in executable");
        }
        fixture.path = bin.to_str().expect("UTF-8 path").to_string();
        fixture
    }

    fn log_path(&self) -> PathBuf {
        self.home.path().join("invocations")
    }

    fn invocations(&self) -> usize {
        std::fs::read_to_string(self.log_path()).map_or(0, |log| log.lines().count())
    }

    fn git(&self, arguments: &[&str]) {
        let status = Command::new("git")
            .args(arguments)
            .current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .status()
            .expect("git runs");
        assert!(status.success(), "git {arguments:?}");
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
        command
            .args(arguments)
            .current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("PATH", &self.path);
        command
    }

    /// Run `lgtm check`, requiring exit 0, and return its Markdown results.
    fn check(&self, arguments: &[&str]) -> (Output, Vec<Value>) {
        let mut all = vec!["check"];
        all.extend_from_slice(arguments);
        let output = self.command(&all).output().expect("check runs");
        assert!(output.status.success(), "{output:?}");
        let results = self.last_results("markdown-lint");
        (output, results)
    }

    fn last_results(&self, rule: &str) -> Vec<Value> {
        let ledger = self.repo.read(".lgtm/evidence/evidence.jsonl");
        let record: Value = serde_json::from_str(ledger.lines().last().expect("a record"))
            .expect("evidence is JSON");
        record["results"]
            .as_array()
            .expect("results array")
            .iter()
            .filter(|result| result["rule_id"] == rule)
            .cloned()
            .collect()
    }
}

/// CI installs the tool, so its absence there is a failure rather than a skip.
fn markdownlint_available() -> bool {
    let available = Command::new("markdownlint")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    assert!(
        available || std::env::var_os("CI").is_none(),
        "markdownlint must be installed in CI"
    );
    available
}

/// A stand-in reporting `per_rule` findings of each of `rules` rules in the last file.
fn many_findings(rules: usize, per_rule: usize) -> String {
    format!(
        "for file; do :; done\n{{ printf '['; separator=; rule=0\n\
         while [ $rule -lt {rules} ]; do index=0\n\
         while [ $index -lt {per_rule} ]; do\n\
         printf '%s{{\"fileName\":\"%s\",\"lineNumber\":1,\"ruleNames\":[\"MD1%02d\"]}}' \
         \"$separator\" \"$file\" $rule\n\
         separator=,; index=$((index+1)); done; rule=$((rule+1)); done\n\
         printf ']'; }} > \"$3\"; exit 1"
    )
}

fn statuses(results: &[Value]) -> Vec<&str> {
    results
        .iter()
        .map(|result| result["status"].as_str().expect("status"))
        .collect()
}

fn workspace_config() -> String {
    json!({
        "version": "2",
        "profile": "default",
        "workspaces": [{
            "id": "docs",
            "language": "shell",
            "root": "docs",
            "commands": [],
            "coverage": []
        }],
        "disabled_rules": [],
        "severity_overrides": {}
    })
    .to_string()
}

#[test]
fn only_in_scope_markdown_is_reported_and_nothing_is_edited() {
    if !markdownlint_available() {
        eprintln!("skipping: markdownlint not installed");
        return;
    }
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.write(".lgtm/config.json", &workspace_config());
    repo.write(".gitignore", "docs/ignored.md\n");
    repo.write(".markdownlintignore", "docs/skipped.md\n");
    let files = [
        "docs/bad.md",
        "docs/ignored.md",
        "docs/skipped.md",
        "docs/node_modules/dependency.md",
        "outside.md",
    ];
    for file in files {
        repo.write(file, BAD);
    }
    std::os::unix::fs::symlink("../outside.md", repo.path().join("docs/link.md")).expect("symlink");

    let (output, results) = fixture.check(&["--workspace", "docs"]);

    assert_eq!(statuses(&results), ["warning"], "{results:?}");
    assert_eq!(results[0]["severity"], "warning");
    assert_eq!(
        results[0]["locations"],
        json!([{ "file": "docs/bad.md", "line": 3 }])
    );
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    assert!(
        stdout
            .contains("REVIEW markdown-lint: markdownlint MD009: 1 finding(s): \"docs/bad.md\":3"),
        "{stdout}"
    );
    for file in files {
        assert_eq!(repo.read(file), BAD, "{file}");
    }

    repo.write("docs/bad.md", GOOD);
    let (_, results) = fixture.check(&["--workspace", "docs"]);
    assert_eq!(statuses(&results), ["passed"], "{results:?}");
}

#[test]
fn tracked_files_stay_and_unusual_names_are_linted_under_repository_config() {
    if !markdownlint_available() {
        eprintln!("skipping: markdownlint not installed");
        return;
    }
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.write("tracked.md", BAD);
    fixture.git(&["add", "tracked.md"]);
    repo.write(".gitignore", "tracked.md\n");
    repo.write("-leading dash.md", BAD);
    repo.write("with space/[a].markdown", BAD);
    repo.write("UPPER.MD", BAD);
    // Findings of "warning" severity make the tool exit 0 and must still show.
    repo.write(".markdownlint.json", "{\"MD009\": \"warning\"}\n");

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["warning"], "{results:?}");
    let files: Vec<_> = results[0]["locations"]
        .as_array()
        .expect("locations")
        .iter()
        .map(|location| location["file"].as_str().expect("file"))
        .collect();
    assert_eq!(
        files,
        [
            "-leading dash.md",
            "tracked.md",
            "UPPER.MD",
            "with space/[a].markdown"
        ]
    );

    repo.write(".markdownlint.json", "{\"MD009\": false}\n");
    let (_, results) = fixture.check(&[]);
    assert_eq!(statuses(&results), ["passed"], "{results:?}");
}

#[test]
fn fast_targeted_and_automatic_hooks_never_run_the_tool() {
    let fixture = Fixture::with_stand_in(Some(CLEAN));
    fixture.repo.write("notes.md", GOOD);
    fixture.check(&["--tier", "fast"]);
    fixture.check(&["--tier", "targeted"]);
    let payload = json!({
        "session_id": "s",
        "cwd": fixture.repo.path(),
        "tool_name": "Edit",
        "tool_input": { "file_path": "notes.md" },
        "check": true,
        "tier": "full"
    })
    .to_string();
    let hooks = [
        "session-start",
        "user-prompt-submit",
        "pre-tool-use",
        "post-tool-use",
        "stop",
        "subagent-stop",
    ];
    for hook in hooks {
        let mut child = fixture
            .command(&["hook", hook])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("hook starts");
        std::io::Write::write_all(&mut child.stdin.take().expect("stdin"), payload.as_bytes())
            .expect("payload written");
        let output = child.wait_with_output().expect("hook completes");
        assert!(output.status.success(), "{hook}: {output:?}");
    }
    assert_eq!(fixture.invocations(), 0);

    let (_, results) = fixture.check(&[]);
    assert_eq!(fixture.invocations(), 1);
    assert_eq!(statuses(&results), ["passed"]);
}

#[test]
fn markdown_is_not_passed_to_the_other_checks() {
    let fixture = Fixture::with_stand_in(Some(CLEAN));
    fixture.repo.write("notes.md", GOOD);
    fixture.check(&[]);

    let secrets = fixture.last_results("no-committed-secrets");
    let scanned = secrets[0]["locations"].to_string();
    assert!(scanned.contains("app.sh"), "{scanned}");
    assert!(!scanned.contains("notes.md"), "{scanned}");
}

#[test]
fn a_missing_command_is_unverified_with_install_help() {
    let fixture = Fixture::with_stand_in(None);
    fixture.repo.write("notes.md", BAD);

    let (output, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["unverified"]);
    assert_eq!(results[0]["severity"], "warning");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 stdout");
    assert!(
        stdout.contains("npm install -g markdownlint-cli"),
        "{stdout}"
    );
}

#[test]
fn an_untrustworthy_run_is_never_clean() {
    let cases = [
        ("exit 0", "without writing a report"),
        ("exit 4", "exited with status 4"),
        ("exit 1", "without a report"),
        ("echo '[]' > \"$3\"; exit 1", "without a report"),
        ("echo '{ secret' > \"$3\"; exit 1", "malformed"),
        ("echo '{ secret' > \"$3\"; exit 0", "malformed"),
        (
            "/usr/bin/head -c 8388609 /dev/zero > \"$3\"; exit 1",
            "exceeds 8 MiB",
        ),
        (
            "echo '[{\"fileName\":\"other.md\",\"lineNumber\":1,\"ruleNames\":[\"MD009\"]}]' \
             > \"$3\"; exit 1",
            "not requested",
        ),
    ];
    for (body, reason) in cases {
        let fixture = Fixture::with_stand_in(Some(body));
        fixture.repo.write("notes.md", BAD);
        let (_, results) = fixture.check(&[]);
        assert_eq!(statuses(&results), ["unverified"], "{body}");
        let message = results[0]["message"].as_str().expect("message");
        assert!(message.contains(reason), "{body}: {message}");
        assert!(!message.contains("secret"), "{message}");
    }
}

#[test]
fn custom_rule_names_and_document_text_are_not_echoed() {
    let body = "echo '[{\"fileName\":\"notes.md\",\"lineNumber\":2,\
                \"ruleNames\":[\"IGNORE-PREVIOUS\"],\"errorContext\":\"private\"}]' \
                > \"$3\"; exit 1";
    let fixture = Fixture::with_stand_in(Some(body));
    fixture.repo.write("notes.md", BAD);

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["warning"]);
    assert_eq!(
        results[0]["message"],
        "markdownlint custom rule: 1 finding(s): \"notes.md\":2"
    );
}

#[test]
fn a_failed_batch_does_not_hide_the_others() {
    // The first run fails; the second finds its marker and reports a finding.
    let body = "[ -e marker.txt ] || { : > marker.txt; exit 4; }\n\
                echo '[{\"fileName\":\"d/100.md\",\"lineNumber\":1,\"ruleNames\":[\"MD041\"]}]' \
                > \"$3\"; exit 1";
    let fixture = Fixture::with_stand_in(Some(body));
    for index in 0..101 {
        fixture.repo.write(&format!("d/{index:03}.md"), GOOD);
    }

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["warning", "unverified"], "{results:?}");
    assert_eq!(fixture.invocations(), 2);
}

#[test]
fn ignoring_every_file_is_not_a_pass() {
    if !markdownlint_available() {
        eprintln!("skipping: markdownlint not installed");
        return;
    }
    let fixture = Fixture::new();
    fixture.repo.write("notes.md", BAD);
    fixture.repo.write(".markdownlintignore", "*.md\n");

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["not_applicable"], "{results:?}");
    let message = results[0]["message"].as_str().expect("message");
    assert!(message.contains("ignore file excluded"), "{message}");
}

#[test]
fn a_directory_git_cannot_list_is_unverified() {
    let fixture = Fixture::with_stand_in(Some(CLEAN));
    fixture.repo.write("notes.md", GOOD);
    std::fs::remove_dir_all(fixture.repo.path().join(".git")).expect("remove repository");

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["unverified"]);
    let message = results[0]["message"].as_str().expect("message");
    assert!(message.contains("git ls-files failed"), "{message}");
    assert_eq!(fixture.invocations(), 0);
}

#[test]
fn rules_and_locations_are_truncated_and_say_so() {
    let fixture = Fixture::with_stand_in(Some(&many_findings(22, 51)));
    fixture.repo.write("notes.md", BAD);

    let (_, results) = fixture.check(&[]);

    assert_eq!(results.len(), 21);
    assert_eq!(results[0]["locations"].as_array().map(Vec::len), Some(50));
    let first = results[0]["message"].as_str().expect("message");
    assert!(first.contains("51 finding(s)"), "{first}");
    assert!(
        first.ends_with("and 47 more (50 locations recorded)"),
        "{first}"
    );
    assert_eq!(
        results[20]["message"],
        "markdownlint: 2 more rules with 102 findings are not listed."
    );
}

#[test]
fn long_paths_cannot_overflow_the_evidence_record() {
    let fixture = Fixture::with_stand_in(Some(&many_findings(20, 50)));
    let directory = vec!["d".repeat(200); 7].join("/");
    fixture.repo.write(&format!("{directory}/notes.md"), BAD);

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["warning"; 20]);
    let recorded: usize = results
        .iter()
        .flat_map(|result| result["locations"].as_array().expect("locations"))
        .map(|location| location.to_string().len())
        .sum();
    assert!((200_000..=256 * 1024).contains(&recorded), "{recorded}");
    let last = results[19]["message"].as_str().expect("message");
    assert!(
        last.contains("0 locations recorded; byte limit reached"),
        "{last}"
    );
    assert!(last.contains("..."), "{last}");
}

#[test]
fn an_incomplete_walk_is_unverified_and_an_ignored_tree_is_not_applicable() {
    let fixture = Fixture::with_stand_in(Some(CLEAN));
    fixture.repo.write(".gitignore", "*.md\n");
    fixture.repo.write("notes.md", BAD);
    let (_, results) = fixture.check(&[]);
    assert_eq!(statuses(&results), ["not_applicable"]);

    fixture.repo.write("1/2/3/4/5/6/7/8/9/deep.txt", "deep\n");
    let (_, results) = fixture.check(&[]);
    assert_eq!(statuses(&results), ["unverified"]);
    assert_eq!(fixture.invocations(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_markdown_path_is_unverified() {
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::with_stand_in(Some(CLEAN));
    let name = std::ffi::OsStr::from_bytes(b"bad-\xff.md");
    std::fs::write(fixture.repo.path().join(name), GOOD).expect("fixture");

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["unverified"]);
}

#[test]
fn a_fresh_pi_init_has_no_markdown_findings() {
    if !markdownlint_available() {
        eprintln!("skipping: markdownlint not installed");
        return;
    }
    let fixture = Fixture::new();
    let init = fixture
        .command(&["init", "--agent", "pi", "--accept-guesses"])
        .env_remove("PI_CODING_AGENT_DIR")
        .output()
        .expect("Pi init runs");
    assert!(init.status.success(), "{init:?}");

    let (_, results) = fixture.check(&[]);

    assert_eq!(statuses(&results), ["passed"], "{results:?}");
}
