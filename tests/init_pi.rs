//! End-to-end project Pi extension installation tests.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use lgtm::pi_state::{PiEnforcementState, assess_at};

mod common;
use common::TempRepo;

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock is after epoch")
        .as_millis()
}

fn run_init(repo: &TempRepo, binary: Option<&str>, dry_run: bool) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lgtm"));
    command.args(["init", "--agent", "pi"]);
    if !dry_run {
        command.arg("--accept-guesses");
    } else {
        command.arg("--dry-run");
    }
    if let Some(binary) = binary {
        command.env("LGTM_HOOK_BINARY", binary);
    }
    command
        .env("HOME", repo.path())
        .current_dir(repo.path())
        .output()
        .expect("Pi init should execute")
}

#[test]
fn project_init_installs_versioned_extension_at_the_pi_path() {
    let repo = TempRepo::new();
    let binary = env!("CARGO_BIN_EXE_lgtm");

    let output = run_init(&repo, Some(binary), false);
    assert!(output.status.success(), "Pi init failed: {output:?}");
    let extension = repo.read(".pi/extensions/lgtm.ts");
    assert!(extension.contains("// lgtm-pi-extension: v1"));
    assert!(extension.contains("// lgtm-pi-scope: project"));
    assert!(extension.contains("// lgtm-pi-extension: end"));
    assert!(extension.contains("const PI_VERSION = \"0.84.3\""));
    assert!(extension.contains(&format!("const LGTM_BINARY = {binary:?}")));
    assert!(!repo.exists(".pi/extension/lgtm.ts"));
    assert!(!repo.exists(".pi/extensions/lgtm.ts.bak"));
    assert!(extension.contains("shell: false"));
    assert!(extension.contains("NORMAL_TIMEOUT_MS = 10_000"));
    // The observer extension has no pre-tool gate timeout.
    assert!(!extension.contains("PRE_TOOL_TIMEOUT_MS"));
    assert!(!extension.contains("event.input ="));
    assert!(extension.contains("getAllTools"));
    assert!(extension.contains("sourceInfo"));
    assert!(extension.contains("TOOL_CONTRACTS"));
    assert!(
        extension.contains("entry.data?.nonce === nonce")
            && !extension.contains("const sessionEntryId = ctx.sessionManager?.getLeafId?.()")
    );
    let supported_tool_check = extension
        .find("if (!supported) return undefined;")
        .expect("unsupported tools are ignored");
    let provenance_check = extension
        .find("if (!verifiedToolContract(pi, event))")
        .expect("supported tools require provenance");
    assert!(supported_tool_check < provenance_check);
    assert!(
        extension.contains("SCHEMA_ANNOTATIONS")
            && extension.contains("objectSchemaMatches(property.items, expected.itemRequired, expected.itemProperties)")
            && extension.contains("tool_provenance_unverified")
    );
    assert!(extension.contains("mergeToolResult"));
    assert!(extension.contains("if (toolName === \"read\")"));
    assert!(
        extension.contains("[\"read\", \"bash\", \"edit\", \"write\"].includes(event.toolName)")
    );
    assert!(!extension.contains("details: event.details"));
    assert!(!extension.contains("isError: event.isError"));
    assert!(!extension.contains("usage: cloneJson(event.usage)"));
    assert!(extension.contains("BINARY_DIGEST"));
    assert!(extension.contains("MAX_BINARY_BYTES = 128 * 1024 * 1024"));
    assert!(extension.contains("function trustedRuntimeVersion()"));
    // Commit authorization is gone; approval and revalidation state must stay deleted.
    assert!(!extension.contains("approvalContextIsCurrent"));
    assert!(!extension.contains("approvalState"));
    assert!(!extension.contains("revalidate"));
    assert!(extension.contains("pi.on(\"session_shutdown\""));
    assert!(extension.contains("lgtm-pi-heuristic-notices"));
    assert!(!extension.contains("ctx.ui.confirm("));
    assert!(extension.contains("child.unref()"));
    assert!(!extension.contains("console.log"));

    let first = extension;
    let second_output = run_init(&repo, Some(binary), false);
    assert!(second_output.status.success());
    assert_eq!(repo.read(".pi/extensions/lgtm.ts"), first);
}

#[cfg(unix)]
#[test]
fn generated_hook_accepts_compatible_pi_changes_without_hiding_failures() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    let fake = repo.path().join("compatible-lgtm.cjs");
    fs::write(
        &fake,
        "#!/usr/bin/env node\nconst fs = require('node:fs');\nprocess.stdin.resume();\nprocess.stdin.on('end', () => fs.appendFileSync('invocations', '1'));\n",
    )
    .expect("write hook executable");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("make hook executable");
    assert!(run_init(&repo, fake.to_str(), false).status.success());
    let harness = repo.path().join("compatible-runtime.cjs");
    fs::write(
        &harness,
        r#"const fs = require("node:fs");
const assert = require("node:assert/strict");
setTimeout(() => process.exit(124), 20_000).unref();
const source = fs.readFileSync(process.argv[2], "utf8");
const extension = source
  .replace('import { dirname, join, resolve } from "node:path";', 'const { dirname, join, resolve } = require("node:path");')
  .replace('import { existsSync, lstatSync, readFileSync, statSync } from "node:fs";', 'const { existsSync, lstatSync, readFileSync, statSync } = require("node:fs");')
  .replace('new URL(import.meta.url)', 'process.argv[2]')
  .replace('import { spawn } from "node:child_process";', 'const { spawn } = require("node:child_process");')
  .replace('import { createHash, randomUUID } from "node:crypto";', 'const { createHash, randomUUID } = require("node:crypto");')
  .replace('export default function lgtm', 'function lgtm');
const lgtm = new Function("require", "process", extension + "\nreturn lgtm;")(require, process);
const handlers = {};
const failures = [];
const notifications = [];
let currentSession = "compatibility-session";
let currentTools;
const pi = {
  on: (name, handler) => { handlers[name] = handler; },
  appendEntry: (type, data) => failures.push({ type, data }),
  getAllTools: () => currentTools,
};
const ctx = {
  cwd: process.cwd(),
  isProjectTrusted: () => true,
  sessionManager: { getSessionId: () => currentSession },
  ui: { notify: (message) => notifications.push(message) },
};
lgtm(pi);
const contracts = {
  bash: { required: ["command"], properties: { command: { type: "string" }, timeout: { type: "number" } } },
  edit: { required: ["path", "edits"], properties: { path: { type: "string" }, edits: {
    type: "array", items: { type: "object", required: ["oldText", "newText"], properties: {
      oldText: { type: "string" }, newText: { type: "string" },
    } },
  } } },
  write: { required: ["path", "content"], properties: { path: { type: "string" }, content: { type: "string" } } },
  read: { required: ["path"], properties: { path: { type: "string" }, offset: { type: "number" }, limit: { type: "number" } } },
};
const events = {
  bash: { toolName: "bash", input: { command: "printf safe" } },
  edit: { toolName: "edit", input: { path: "file", edits: [{ oldText: "old", newText: "new" }] } },
  write: { toolName: "write", input: { path: "file", content: "new" } },
  read: { toolName: "read", input: { path: "file" }, content: [], isError: false },
};
function tool(name, path = `builtin:${name}`) {
  return { name, sourceInfo: { source: "builtin", path }, parameters: { type: "object", ...structuredClone(contracts[name]) } };
}
function countInvocations() {
  return fs.existsSync("invocations") ? fs.readFileSync("invocations", "utf8").length : 0;
}
async function invokeCase(label, candidate, accepted) {
  currentTools = [candidate];
  const before = countInvocations();
  const beforeFailures = failures.length;
  await handlers[candidate.name === "read" ? "tool_result" : "tool_call"](events[candidate.name], ctx);
  assert.equal(countInvocations() - before, accepted ? 1 : 0, label);
  assert.equal(failures.length - beforeFailures, accepted ? 0 : 1, label);
}
(async () => {
  for (const name of Object.keys(contracts)) {
    await invokeCase(`${name}: current source path`, tool(name), true);
    await invokeCase(`${name}: legacy source path`, tool(name, `<builtin:${name}>`), true);
    const annotated = tool(name);
    annotated.parameters.title = "Builtin input";
    annotated.parameters.description = "New wording";
    annotated.parameters.required.reverse();
    for (const property of Object.values(annotated.parameters.properties)) {
      property.title = "Input";
      property.description = "New wording";
      property.examples = [];
    }
    annotated.parameters.properties.futureOption = { type: "boolean" };
    if (name === "edit") {
      annotated.parameters.properties.edits.items.title = "Replacement";
      annotated.parameters.properties.edits.items.required.reverse();
    }
    await invokeCase(`${name}: annotations and optional addition`, annotated, true);
    for (const origin of ["extension", "sdk", "mcp"]) {
      const replaced = tool(name);
      replaced.sourceInfo.source = origin;
      await invokeCase(`${name}: ${origin} override`, replaced, false);
    }
    await invokeCase(`${name}: forged path`, tool(name, `builtin:${name}-override`), false);
    const missingOrigin = tool(name);
    delete missingOrigin.sourceInfo;
    await invokeCase(`${name}: absent origin`, missingOrigin, false);
    const wrongType = tool(name);
    wrongType.parameters.properties[contracts[name].required[0]].type = "number";
    await invokeCase(`${name}: changed required type`, wrongType, false);
    const newRequired = tool(name);
    newRequired.parameters.required.push("futureOption");
    newRequired.parameters.properties.futureOption = { type: "boolean" };
    await invokeCase(`${name}: new required input`, newRequired, false);
    const missingRequired = tool(name);
    missingRequired.parameters.required.pop();
    await invokeCase(`${name}: missing required input`, missingRequired, false);
    const structuralChange = tool(name);
    structuralChange.parameters.anyOf = [{ type: "object" }];
    await invokeCase(`${name}: unknown structural change`, structuralChange, false);
  }
  const wrongItem = tool("edit");
  wrongItem.parameters.properties.edits.items.properties.newText.type = "number";
  await invokeCase("edit: changed replacement type", wrongItem, false);
  assert.equal(notifications.length, 1, "one warning for repeated provenance failures");
  assert.match(notifications[0], /tool_provenance_unverified/);
  assert.match(notifications[0], /reload/i);
  const persisted = failures.length;
  currentTools = [tool("bash")];
  ctx.isProjectTrusted = () => false;
  await handlers.tool_call(events.bash, ctx);
  await handlers.tool_call(events.bash, ctx);
  assert.equal(failures.length, persisted + 2, "every failure remains recorded");
  assert.equal(notifications.length, 2, "a different reason gets its own warning");
  currentSession = "next-session";
  await handlers.tool_call(events.bash, ctx);
  assert.equal(notifications.length, 3, "new sessions reset warning deduplication");
  ctx.isProjectTrusted = () => true;
  const oldSession = currentSession;
  const staleNotifications = [];
  const oldCtx = {
    ...ctx,
    sessionManager: { getSessionId: () => oldSession },
    ui: { notify: (message) => staleNotifications.push(message) },
  };
  const pending = handlers.tool_call(events.bash, oldCtx);
  currentSession = "race-next-session";
  await handlers.session_start({}, ctx);
  await pending;
  assert.equal(staleNotifications.length, 0, "late failures must not notify a stale context");
  const beforeNewFailure = notifications.length;
  ctx.signal = AbortSignal.abort();
  await handlers.tool_call(events.bash, ctx);
  assert.equal(notifications.length, beforeNewFailure + 1, "old failures cannot consume new-session warnings");
  assert.match(notifications.at(-1), /aborted/);
})().catch((error) => { console.error(error); process.exitCode = 1; });
"#,
    )
    .expect("write compatibility harness");
    let output = Command::new("node")
        .arg(&harness)
        .arg(repo.path().join(".pi/extensions/lgtm.ts"))
        .current_dir(repo.path())
        .output()
        .expect("execute compatibility harness");
    assert!(
        output.status.success(),
        "compatibility check failed: {output:?}"
    );
}

#[test]
fn project_init_preserves_user_extension_and_dry_run_is_side_effect_free() {
    let repo = TempRepo::new();
    let user_extension = "export default function userExtension() {}\n";
    repo.write(".pi/extensions/lgtm.ts", user_extension);

    let output = run_init(&repo, None, false);
    assert!(output.status.success(), "user extension must be preserved");
    assert_eq!(repo.read(".pi/extensions/lgtm.ts"), user_extension);
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("preserved existing .pi/extensions/lgtm.ts")
    );
    assert!(!repo.exists(".pi/extensions/lgtm.ts.bak"));

    let dry_repo = TempRepo::new();
    let output = run_init(&dry_repo, None, true);
    assert!(output.status.success(), "Pi dry-run must succeed");
    assert!(!dry_repo.exists(".pi"));
    assert!(!dry_repo.exists(".lgtm"));
}

// Pi installs project packages under `.pi/npm`, which is not a workspace.
#[test]
fn reinit_with_installed_pi_packages_keeps_a_valid_unchanged_config() {
    let repo = TempRepo::new();
    repo.write(".pi/npm/package.json", r#"{"dependencies":{}}"#);

    assert!(run_init(&repo, None, false).status.success());
    let config = repo.read(".lgtm/config.json");
    let output = run_init(&repo, None, false);

    assert!(output.status.success(), "{output:?}");
    assert_eq!(repo.read(".lgtm/config.json"), config);
    assert!(!config.contains(".pi"), "{config}");
}

// The note and dry-run list name the server file only when it will exist. The
// PATH holds nothing, then only a stand-in server.
#[cfg(unix)]
#[test]
fn init_names_the_lsp_file_only_when_it_writes_or_finds_it() {
    use std::os::unix::fs::PermissionsExt;

    let (repo, bin) = (TempRepo::new(), TempRepo::new());
    let init = |dry_run: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(["init", "--agent", "pi", "--accept-guesses"])
            .args(dry_run.then_some("--dry-run"))
            .current_dir(repo.path())
            .env("HOME", repo.path())
            .env("PATH", bin.path())
            .output()
            .expect("init runs");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("UTF-8 output")
    };
    let assert_named = |named: bool| {
        for dry_run in [true, false] {
            let output = init(dry_run);
            assert_eq!(output.contains("pi-lsp.json"), named, "{dry_run}: {output}");
        }
    };

    assert_named(false);
    assert!(!repo.exists(".pi/pi-lsp.json"));
    bin.write("ruff", "#!/bin/sh\n");
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(bin.path().join("ruff"), executable).expect("chmod");
    assert_named(true);
    fs::remove_file(bin.path().join("ruff")).expect("uninstall");
    assert_named(true);
}

#[test]
fn known_project_extension_upgrade_makes_one_collision_safe_backup() {
    let repo = TempRepo::new();
    let first_binary = "/opt/lgtm/first";
    let second_binary = "/opt/lgtm/second";

    assert!(run_init(&repo, Some(first_binary), false).status.success());
    let first = repo.read(".pi/extensions/lgtm.ts");
    assert!(run_init(&repo, Some(second_binary), false).status.success());
    assert_eq!(repo.read(".pi/extensions/lgtm.ts.bak"), first);
    assert!(repo.read(".pi/extensions/lgtm.ts").contains(second_binary));

    let backup = repo.read(".pi/extensions/lgtm.ts.bak");
    assert!(
        run_init(&repo, Some("/opt/lgtm/third"), false)
            .status
            .success()
    );
    assert_eq!(repo.read(".pi/extensions/lgtm.ts.bak"), backup);
}

// Released and pre-release templates, stored as successive patches over the
// frozen v0.13.0 one.
fn patched_template(scratch: &TempRepo, patches: &[&str]) -> String {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let extension = include_str!("fixtures/pi-v0130-extension.txt");
    scratch.write("extension.ts", extension);
    // `-p1` strips the `a/` and `b/` directories the patch was generated between.
    for patch in patches {
        let patched = Command::new("git")
            .args(["apply", "-p1"])
            .arg(fixtures.join(patch))
            .current_dir(scratch.path())
            .status()
            .expect("git apply runs");
        assert!(patched.success(), "{patch} applies: {patched}");
    }
    scratch.read("extension.ts")
}

#[test]
fn earlier_project_and_global_extensions_are_upgraded() {
    let patches = [
        "pi-v0160-extension.patch",
        "pi-pre-attestation-extension.patch",
    ];
    for applied in 1..=patches.len() {
        assert_upgraded(&patched_template(&TempRepo::new(), &patches[..applied]));
    }
}

fn assert_upgraded(template: &str) {
    for (args, extension, scope) in [
        (
            &["init", "--agent", "pi", "--accept-guesses"][..],
            ".pi/extensions/lgtm.ts",
            "project",
        ),
        (
            &["init", "--global"],
            ".pi/agent/extensions/lgtm.ts",
            "global",
        ),
    ] {
        let repo = TempRepo::new();
        let old = template
            .replace("__LGTM_SCOPE__", scope)
            .replace("__LGTM_BINARY__", "\"/opt/lgtm/v0160\"");
        repo.write(extension, &old);
        let output = Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args(args)
            .env("HOME", repo.path())
            .current_dir(repo.path())
            .output()
            .expect("init runs");
        assert!(output.status.success(), "{scope}: {output:?}");
        assert_ne!(repo.read(extension), old, "{scope}: not upgraded");
        assert_eq!(repo.read(&format!("{extension}.bak")), old, "{scope}");
    }
}

#[test]
fn foreign_backup_aborts_owned_extension_upgrade_without_data_loss() {
    let repo = TempRepo::new();
    assert!(
        run_init(&repo, Some("/opt/lgtm/first"), false)
            .status
            .success()
    );
    let target_before = repo.read(".pi/extensions/lgtm.ts");
    let foreign_backup = "export default function foreign() {}\n";
    repo.write(".pi/extensions/lgtm.ts.bak", foreign_backup);
    let output = run_init(&repo, Some("/opt/lgtm/second"), false);
    assert!(!output.status.success());
    assert_eq!(repo.read(".pi/extensions/lgtm.ts"), target_before);
    assert_eq!(repo.read(".pi/extensions/lgtm.ts.bak"), foreign_backup);
}

#[test]
fn foreign_target_and_backup_are_both_preserved_without_installation() {
    let repo = TempRepo::new();
    let foreign_target = "export default function target() {}\n";
    let foreign_backup = "export default function backup() {}\n";
    repo.write(".pi/extensions/lgtm.ts", foreign_target);
    repo.write(".pi/extensions/lgtm.ts.bak", foreign_backup);

    let output = run_init(&repo, Some(env!("CARGO_BIN_EXE_lgtm")), false);
    assert!(
        output.status.success(),
        "foreign collision must be preserved"
    );
    assert_eq!(repo.read(".pi/extensions/lgtm.ts"), foreign_target);
    assert_eq!(repo.read(".pi/extensions/lgtm.ts.bak"), foreign_backup);
    assert!(String::from_utf8_lossy(&output.stdout).contains("not installed"));
}

#[test]
fn malformed_owned_project_extension_fails_before_scaffolding() {
    let repo = TempRepo::new();
    let malformed = "// lgtm-pi-extension: v1\n// lgtm-pi-scope: project\n";
    repo.write(".pi/extensions/lgtm.ts", malformed);

    let output = run_init(&repo, None, false);
    assert!(!output.status.success());
    assert_eq!(repo.read(".pi/extensions/lgtm.ts"), malformed);
    assert!(!repo.exists(".lgtm/config.json"));
}

#[test]
fn edited_owned_project_extension_is_not_upgraded_by_marker_alone() {
    let repo = TempRepo::new();
    assert!(
        run_init(&repo, Some(env!("CARGO_BIN_EXE_lgtm")), false)
            .status
            .success()
    );
    let edited = repo.read(".pi/extensions/lgtm.ts").replace(
        "findInitializedRoot(cwd)",
        "findInitializedRoot(cwd) /* edited */",
    );
    repo.write(".pi/extensions/lgtm.ts", &edited);

    let output = run_init(&repo, Some("/opt/lgtm/replacement"), false);
    assert!(!output.status.success());
    assert_eq!(repo.read(".pi/extensions/lgtm.ts"), edited);
    assert!(!repo.exists(".pi/extensions/lgtm.ts.bak"));
}

#[test]
fn generated_session_marker_produces_active_runtime_state() {
    let repo = TempRepo::new();
    assert!(
        run_init(&repo, Some(env!("CARGO_BIN_EXE_lgtm")), false)
            .status
            .success()
    );
    let registry = repo.path().join(".local/state/lgtm/pi-installations");
    fs::remove_dir_all(&registry)
        .expect("remove init registration to model an existing installation");
    let session = repo.path().join("pi-session.jsonl");
    fs::write(&session, "").expect("existing session file");
    let harness = repo.path().join("run-extension.cjs");
    fs::write(
        &harness,
        r#"const fs = require("node:fs");
const source = fs.readFileSync(process.argv[2], "utf8");
const drift = process.argv[4] === "drift";
const digest = source.match(/const TEMPLATE_DIGEST = "([^"]+)"/)[1];
const session = process.argv[3];
const handlers = {};
const entries = [];
const extension = source
  .replace('import { dirname, join, resolve } from "node:path";', 'const { dirname, join, resolve } = require("node:path");')
  .replace('import { existsSync, lstatSync, readFileSync, statSync } from "node:fs";', 'const { existsSync, lstatSync, readFileSync, statSync } = require("node:fs");')
  .replace('new URL(import.meta.url)', 'process.argv[2]')
  .replace('import { spawn } from "node:child_process";', 'const { spawn } = require("node:child_process");')
  .replace('import { createHash, randomUUID } from "node:crypto";', 'const { createHash, randomUUID } = require("node:crypto");')
  .replace('export default function lgtm', 'function lgtm') + "\nmodule.exports = lgtm;";
const lgtm = (() => { const module = { exports: {} }; eval(extension); return module.exports; })();
const pi = {
  on: (event, handler) => { handlers[event] = handler; },
  appendEntry: (customType, data) => {
    const entry = { type: "custom", id: "leaf", customType, data };
    entries.push(entry);
    fs.appendFileSync(session, JSON.stringify(entry) + "\n");
  },
  getAllTools: () => [
    { name: "read", sourceInfo: { source: "builtin", path: "<builtin:read>" }, parameters: { type: "object", required: ["path"], properties: { path: { type: "string", description: "Path to the file to read (relative or absolute)" }, offset: { type: "number", description: "Line number to start reading from (1-indexed)" }, limit: { type: "number", description: "Maximum number of lines to read" } } } },
    { name: "bash", sourceInfo: { source: "builtin", path: "<builtin:bash>" }, parameters: { type: "object", required: ["command"], properties: { command: { type: "string", description: "Bash command to execute" }, timeout: { type: "number", description: "Timeout in seconds (optional, no default timeout)" } } } },
    { name: "edit", sourceInfo: { source: "builtin", path: "<builtin:edit>" }, parameters: { type: "object", required: ["path", "edits"], properties: { path: { type: "string", description: "Path to the file to edit (relative or absolute)" }, edits: Object.assign({ type: "array", description: "One or more targeted replacements. Each edit is matched against the original file, not incrementally. Do not include overlapping or nested edits. If two changes touch the same block or nearby lines, merge them into one edit instead.", items: { type: "object", required: ["oldText", "newText"], properties: { oldText: { type: "string", description: "Exact text for one targeted replacement. It must be unique in the original file and must not overlap with any other edits[].oldText in the same call." }, newText: { type: "string", description: "Replacement text for this targeted edit." } } } }, drift ? { minItems: 0 } : {}) } } },
    { name: "write", sourceInfo: { source: "builtin", path: "<builtin:write>" }, parameters: { type: "object", required: ["path", "content"], properties: { path: { type: "string", description: "Path to the file to write (relative or absolute)" }, content: { type: "string", description: "Content to write to the file" } } } },
  ],
};
lgtm(pi);
handlers.session_start({}, {
  cwd: process.cwd(),
  isProjectTrusted: () => true,
  sessionManager: { getSessionId: () => "session", getSessionFile: () => session, getEntries: () => entries },
}).then(() => process.exit(0));
"#,
    )
    .expect("write runtime harness");
    let output = Command::new("node")
        .arg(&harness)
        .arg(repo.path().join(".pi/extensions/lgtm.ts"))
        .arg(&session)
        .env("HOME", repo.path())
        .current_dir(repo.path())
        .output()
        .expect("Node runtime harness executes");
    assert!(
        output.status.success(),
        "runtime harness failed: {output:?}"
    );
    let report = assess_at(repo.path(), None, now_ms());
    assert_eq!(report.state, PiEnforcementState::Active, "{report:?}");
    assert_eq!(
        fs::read_dir(&registry)
            .expect("verified session registers extension")
            .count(),
        1
    );

    let drift_session = repo.path().join("pi-drift-session.jsonl");
    fs::write(&drift_session, "").expect("existing session file");
    let output = Command::new("node")
        .arg(&harness)
        .arg(repo.path().join(".pi/extensions/lgtm.ts"))
        .arg(&drift_session)
        .arg("drift")
        .env("HOME", repo.path())
        .current_dir(repo.path())
        .output()
        .expect("Node schema-drift harness executes");
    assert!(
        output.status.success(),
        "schema-drift harness failed: {output:?}"
    );
    let report = assess_at(repo.path(), None, now_ms());
    assert_eq!(
        report.state,
        PiEnforcementState::ToolContractUnverified,
        "{report:?}"
    );
}

#[cfg(unix)]
#[test]
fn generated_handlers_preserve_tool_results_and_record_bounded_failures() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    let fake = repo.path().join("fake-lgtm.cjs");
    fs::write(
        &fake,
        r##"#!/usr/bin/env node
const fs = require("node:fs");
const args = process.argv.slice(2);
let input = "";
process.stdin.on("data", (chunk) => { input += chunk; });
process.stdin.on("end", () => {
  fs.writeFileSync("captured.json", input);
  if (args.includes("pre-tool-use")) process.exit(7);
  if (process.env.DIAGNOSTIC) process.stderr.write("diagnostic\n");
  const response = JSON.stringify(process.env.WRONG_RESPONSE
    ? { content: [{ type: "text", text: "policy feedback" }], unexpected: true }
    : { content: [{ type: "text", text: process.env.SPLIT_UTF8 ? "héllo" : "policy feedback" }] });
  if (process.env.SPLIT_UTF8) {
    const bytes = Buffer.from(response);
    const marker = bytes.indexOf(Buffer.from("é"));
    process.stdout.write(bytes.subarray(0, marker + 1));
    setTimeout(() => process.stdout.write(bytes.subarray(marker + 1)), 10);
  } else {
    process.stdout.write(response);
  }
});
"##,
    )
    .expect("fake binary writes");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("fake executable");
    assert!(
        run_init(&repo, Some(fake.to_str().expect("fake path")), false)
            .status
            .success()
    );
    let harness = repo.path().join("invoke-extension.cjs");
    fs::write(
        &harness,
        r##"const fs = require("node:fs");
const source = fs.readFileSync(process.argv[2], "utf8");
const handlers = {};
const failures = [];
const extension = source
  .replace('import { dirname, join, resolve } from "node:path";', 'const { dirname, join, resolve } = require("node:path");')
  .replace('import { existsSync, lstatSync, readFileSync, statSync } from "node:fs";', 'const { existsSync, lstatSync, readFileSync, statSync } = require("node:fs");')
  .replace('new URL(import.meta.url)', 'process.argv[2]')
  .replace('import { spawn } from "node:child_process";', 'const { spawn } = require("node:child_process");')
  .replace('import { createHash, randomUUID } from "node:crypto";', 'const { createHash, randomUUID } = require("node:crypto");')
  .replace('export default function lgtm', 'function lgtm') + "\nmodule.exports = lgtm;";
const lgtm = (() => { const module = { exports: {} }; eval(extension); return module.exports; })();
const pi = {
  on: (event, handler) => { handlers[event] = handler; },
  appendEntry: (type, data) => failures.push({ type, data }),
  getAllTools: () => [
    { name: "read", sourceInfo: { source: "builtin", path: "<builtin:read>" }, parameters: { type: "object", required: ["path"], properties: { path: { type: "string", description: "Path to the file to read (relative or absolute)" }, offset: { type: "number", description: "Line number to start reading from (1-indexed)" }, limit: { type: "number", description: "Maximum number of lines to read" } } } },
    { name: "bash", sourceInfo: { source: "builtin", path: "<builtin:bash>" }, parameters: { type: "object", required: ["command"], properties: { command: { type: "string", description: "Bash command to execute" }, timeout: { type: "number", description: "Timeout in seconds (optional, no default timeout)" } } } },
    { name: "edit", sourceInfo: { source: "builtin", path: "<builtin:edit>" }, parameters: {
      type: "object",
      required: ["path", "edits"],
      properties: {
        path: { type: "string", description: "Path to the file to edit (relative or absolute)" },
        edits: {
          type: "array",
          items: {
            type: "object",
            required: ["oldText", "newText"],
            properties: {
              oldText: { type: "string", description: "Exact text for one targeted replacement. It must be unique in the original file and must not overlap with any other edits[].oldText in the same call." },
              newText: { type: "string", description: "Replacement text for this targeted edit." }
            }
          }
        }
      }
    } },
    { name: "write", sourceInfo: { source: "builtin", path: "<builtin:write>" }, parameters: { type: "object", required: ["path", "content"], properties: { path: { type: "string", description: "Path to the file to write (relative or absolute)" }, content: { type: "string", description: "Content to write to the file" } } } },
  ],
};
lgtm(pi);
const ctx = {
  cwd: process.cwd(),
  isProjectTrusted: () => true,
  sessionManager: { getSessionId: () => "tool-session" },
  ui: { notify: () => {} },
};
function deepFreeze(value) {
  if (!value || typeof value !== "object" || Object.isFrozen(value)) return value;
  for (const child of Object.values(value)) deepFreeze(child);
  return Object.freeze(value);
}
const toolCall = deepFreeze({ toolCallId: "bash-call", toolName: "bash", input: { command: "echo safe", nested: { values: [1, 2] } } });
const bashResult = deepFreeze({ toolCallId: "bash-call", toolName: "bash", input: { command: "echo safe" }, content: [{ type: "text", text: "shell output" }], isError: true });
const toolCallBefore = JSON.stringify(toolCall);
const toolResult = deepFreeze({ toolName: "edit", input: { path: "file", edits: [{ oldText: "old", newText: "new" }] }, content: [{ type: "text", text: "original" }], details: { source: "pi" }, isError: true, usage: { input: 3, output: 4 } });
const toolResultBefore = JSON.stringify(toolResult);
const readResult = deepFreeze({ toolName: "read", input: { path: "src/app.py", offset: 0, limit: 20 }, content: [{ type: "text", text: "file contents" }], structuredContent: "file contents", details: { source: "pi" }, isError: false, usage: { input: 2 } });
const readResultBefore = JSON.stringify(readResult);
Promise.resolve(handlers.tool_call(toolCall, ctx))
  .then((failureResult) => {
    if (failureResult !== undefined || failures.length !== 1 || failures[0].data.reason !== "nonzero") { console.error(JSON.stringify({failureResult, failures})); process.exit(2); }
    if (JSON.stringify(toolCall) !== toolCallBefore) process.exit(6);
    if (JSON.parse(fs.readFileSync("captured.json", "utf8")).toolCallId !== "bash-call") process.exit(15);
    return handlers.tool_result(bashResult, ctx);
  })
  .then((bashMerged) => {
    const captured = JSON.parse(fs.readFileSync("captured.json", "utf8"));
    if (!bashMerged || bashMerged.content[0].text !== "shell output"
        || bashMerged.content[1].text !== "policy feedback"
        || captured.toolCallId !== "bash-call" || captured.type !== "tool_result") process.exit(16);
    return handlers.tool_result(toolResult, ctx);
  })
  .then((merged) => {
    if (JSON.stringify(toolResult) !== toolResultBefore) process.exit(7);
    if (!merged || merged.content.length !== 2 || merged.content[0].text !== "original" || merged.content[1].text !== "policy feedback") process.exit(3);
    if (Object.keys(merged).join("\u0000") !== "content") process.exit(4);
    return handlers.tool_result(readResult, ctx);
  })
  .then((readMerged) => {
    if (JSON.stringify(readResult) !== readResultBefore) process.exit(10);
    if (!readMerged || readMerged.content.length !== 2
        || readMerged.content[0].text !== "file contents"
        || readMerged.content[1].text !== "policy feedback"
        || readMerged.structuredContent !== "file contents"
        || readMerged.details.source !== "pi"
        || readMerged.details.lgtmRead?.protocol !== "lgtm-pi-read-v1") process.exit(11);
    const hash = (value) => require("node:crypto").createHash("sha256").update(value).digest("hex");
    if (readMerged.details.lgtmRead.pathDigest !== hash(require("node:path").resolve(process.cwd(), "src/app.py"))
        || readMerged.details.lgtmRead.textDigest !== hash("file contents")) process.exit(17);
    return handlers.tool_result({ toolName: "read", input: { path: "src/app.py" }, content: "invalid", isError: false }, ctx);
  })
  .then((invalidResult) => {
    if (invalidResult !== undefined || failures.length !== 2
        || failures[1].data.reason !== "tool_result_unverified") process.exit(12);
    process.env.DIAGNOSTIC = "1";
    return handlers.tool_result(readResult, ctx);
  })
  .then((diagnosticResult) => {
    if (!diagnosticResult || diagnosticResult.content.length !== 2
        || failures.length !== 3 || failures[2].data.reason !== "child_diagnostics") process.exit(13);
    delete process.env.DIAGNOSTIC;
    process.env.SPLIT_UTF8 = "1";
    return handlers.tool_result(readResult, ctx);
  })
  .then((splitResult) => {
    if (!splitResult || splitResult.content.length !== 2
        || splitResult.content[1].text !== "héllo" || failures.length !== 3) process.exit(14);
    delete process.env.SPLIT_UTF8;
    process.env.WRONG_RESPONSE = "1";
    return handlers.tool_result(toolResult, ctx);
  })
  .then((wrongShape) => {
    if (wrongShape !== undefined || failures.length !== 4 || failures[3].data.reason !== "invalid_tool_result_response") process.exit(8);
    return handlers.tool_call({ toolName: "bash", input: { nested: { value: "x".repeat(300 * 1024) } } }, ctx);
  })
  .then((oversized) => {
    if (oversized !== undefined || failures.length !== 5 || failures[4].data.reason !== "handler") process.exit(5);
    ctx.isProjectTrusted = () => false;
    return handlers.tool_call(toolCall, ctx);
  })
  .then((untrusted) => {
    if (untrusted !== undefined || failures.length !== 6
        || failures[5].data.reason !== "project_untrusted") process.exit(9);
  })
  .catch(() => process.exit(6));
"##,
    )
    .expect("extension harness writes");
    let output = Command::new("node")
        .arg(&harness)
        .arg(repo.path().join(".pi/extensions/lgtm.ts"))
        .current_dir(repo.path())
        .output()
        .expect("extension harness executes");
    assert!(
        output.status.success(),
        "extension behavior failed: {output:?}"
    );
    let captured = repo.read("captured.json");
    assert!(!captured.contains("oldText"));
    assert!(!captured.contains("newText"));
    assert!(!captured.contains("original"));
    assert!(!captured.contains("source"));
    assert!(!captured.contains("usage"));
}

#[cfg(unix)]
#[test]
fn generated_bash_timeout_and_cancellation_kill_child_without_vetoing_tools() {
    use std::os::unix::fs::PermissionsExt;

    let repo = TempRepo::new();
    let fake = repo.path().join("slow-lgtm.cjs");
    // The child can be killed at any instant, so publish its pid by rename: a
    // plain write can leave an empty file, which reads as pid 0.
    fs::write(&fake, "#!/usr/bin/env node\nconst fs = require('node:fs');\nfs.writeFileSync('hook.pid.tmp', String(process.pid));\nfs.renameSync('hook.pid.tmp', 'hook.pid');\nsetTimeout(() => {}, 60_000);\n")
        .expect("slow binary writes");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("slow binary mode");
    assert!(
        run_init(&repo, Some(fake.to_str().expect("fake path")), false)
            .status
            .success()
    );
    let harness = repo.path().join("timeout-extension.cjs");
    fs::write(
        &harness,
        r#"const fs = require("node:fs");
const assert = require("node:assert/strict");
const mode = process.env.CANCEL_CASE;
const deadline = setTimeout(() => process.exit(20), 5_000);
fs.rmSync("hook.pid", { force: true });
// A short timeout can kill the child before it writes hook.pid, so take the pid
// from the spawn call itself.
const spawnedPids = [];
const recordingSpawn = (...args) => {
  const child = require("node:child_process").spawn(...args);
  spawnedPids.push(child.pid);
  return child;
};
// SIGKILL is delivered asynchronously and the pid stays visible until reaped.
async function assertExited(pid) {
  assert.ok(Number.isInteger(pid) && pid > 0, "invalid child pid: " + pid);
  const giveUpAt = Date.now() + 1_000;
  for (;;) {
    try { process.kill(pid, 0); } catch (error) {
      assert.equal(error.code, "ESRCH");
      return;
    }
    assert.ok(Date.now() < giveUpAt, mode + ": child " + pid + " survived cancellation");
    await new Promise(resolve => setTimeout(resolve, 10));
  }
}
const source = fs.readFileSync(process.argv[2], "utf8")
  .replace('import { dirname, join, resolve } from "node:path";', 'const { dirname, join, resolve } = require("node:path");')
  .replace('import { existsSync, lstatSync, readFileSync, statSync } from "node:fs";', 'const { existsSync, lstatSync, readFileSync, statSync } = require("node:fs");')
  .replace('import { spawn } from "node:child_process";', 'const spawn = recordingSpawn;')
  .replace('import { createHash, randomUUID } from "node:crypto";', 'const { createHash, randomUUID } = require("node:crypto");')
  .replace('new URL(import.meta.url)', 'process.argv[2]')
  .replace('const NORMAL_TIMEOUT_MS = 10_000;', `const NORMAL_TIMEOUT_MS = ${mode === "timeout" ? 25 : 4_000};`)
  .replace('export default function lgtm', 'function lgtm') + "\nglobalThis.__lgtm = lgtm;";
eval(source);
const handlers = {};
const failures = [];
const pi = {
  on: (event, handler) => { handlers[event] = handler; },
  appendEntry: (type, data) => failures.push({ type, data }),
  getAllTools: () => [{ name: "bash", sourceInfo: { source: "builtin", path: "<builtin:bash>" }, parameters: { type: "object", required: ["command"], properties: { command: { type: "string" }, timeout: { type: "number" } } } }],
};
const controller = new AbortController();
const ctx = { signal: controller.signal, cwd: process.cwd(), isProjectTrusted: () => true, sessionManager: { getSessionId: () => "timeout-session" }, ui: { notify: () => {} } };
globalThis.__lgtm(pi);
(async () => {
  const originalExitListeners = process.listenerCount("exit");
  if (mode === "pre-aborted") controller.abort();
  const pending = handlers.tool_call({ toolName: "bash", input: { command: "echo safe" } }, ctx);
  if (mode === "abort" || mode === "shutdown") {
    while (!fs.existsSync("hook.pid")) await new Promise(resolve => setTimeout(resolve, 10));
    if (mode === "abort") controller.abort();
    else handlers.session_shutdown();
  }
  const result = await pending;
  assert.equal(failures.length, 1);
  assert.equal(failures[0].data.reason, mode === "timeout" ? "timeout" : "aborted");
  assert.equal(result, undefined, mode + ": cancellation must not veto the tool");
  assert.equal(process.listenerCount("exit"), originalExitListeners);
  assert.equal(spawnedPids.length, mode === "pre-aborted" ? 0 : 1);
  if (mode === "pre-aborted") assert.equal(fs.existsSync("hook.pid"), false);
  for (const pid of spawnedPids) await assertExited(pid);
  clearTimeout(deadline);
})().catch(error => { console.error(error); process.exit(3); });
"#,
    )
    .expect("timeout harness writes");
    for mode in ["timeout", "abort", "pre-aborted", "shutdown"] {
        let output = Command::new("node")
            .arg(&harness)
            .arg(repo.path().join(".pi/extensions/lgtm.ts"))
            .env("CANCEL_CASE", mode)
            .current_dir(repo.path())
            .output()
            .expect("cancellation harness executes");
        assert!(
            output.status.success(),
            "{mode} behavior failed: {output:?}"
        );
    }
}

#[test]
fn agent_settled_without_runtime_attestation_fails_closed_without_evidence() {
    let repo = TempRepo::new();
    assert!(
        run_init(&repo, Some(env!("CARGO_BIN_EXE_lgtm")), false)
            .status
            .success()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args(["hook", "agent-settled", "--adapter", "pi"])
        .current_dir(repo.path())
        .env("HOME", repo.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("agent_settled hook starts");
    child
        .stdin
        .take()
        .expect("settled stdin")
        .write_all(br#"{"type":"agent_settled","sessionId":"settled-session"}"#)
        .expect("settled payload");
    let output = child.wait_with_output().expect("agent_settled hook runs");
    assert!(
        !output.status.success(),
        "unattested settlement must fail: {output:?}"
    );
    assert!(!repo.exists(".lgtm/evidence/evidence.jsonl"));
}

#[test]
fn generated_scope_guard_covers_root_nested_and_unrelated_projects() {
    let repo = TempRepo::new();
    assert!(
        run_init(&repo, Some(env!("CARGO_BIN_EXE_lgtm")), false)
            .status
            .success()
    );
    let extension = repo.read(".pi/extensions/lgtm.ts");
    for required in [
        "findInitializedRoot",
        "projectScopeLoaded",
        "PROJECT_SCOPE_LOADED",
        "SCOPE === \"project\"",
        "resolve(cwd) !== root",
        "appendFailure",
        "appendEntry(FAILURE_ENTRY",
        "canonicalTemplateDigest",
        "PROJECT_TEMPLATE_DIGEST",
        "TOOL_INPUT_BYTES = 256 * 1024",
        "itemType: \"object\"",
        "itemProperties: { oldText: \"string\", newText: \"string\" }",
        "offset: \"number\"",
        "timeout: \"number\"",
    ] {
        assert!(
            extension.contains(required),
            "missing guard behavior: {required}"
        );
    }
    assert!(!extension.contains("shell: true"));
    assert!(!extension.contains("console.log"));
}

#[cfg(unix)]
#[test]
fn generated_notices_never_prompt_or_revalidate_automatic_tools() {
    use std::os::unix::fs::PermissionsExt;
    for case in [
        "notice",
        "hard",
        "malformed",
        "legacy",
        "rpc",
        "no-ui",
        "no-signal",
        "refresh-failed",
        "capacity",
        "cancel-after-delivery",
    ] {
        let repo = TempRepo::new();
        let fake = repo.path().join("notice-lgtm.cjs");
        fs::write(&fake, r##"#!/usr/bin/env node
const fs = require("node:fs");
const which = process.env.NOTICE_CASE;
if (process.argv.includes("session-start")) process.exit(which === "refresh-failed" ? 7 : 0);
process.stdin.resume();
process.stdin.on("end", () => {
  const count = Number(fs.existsSync(".count") ? fs.readFileSync(".count", "utf8") : "0") + 1;
  fs.writeFileSync(".count", String(count));
  if (which === "hard") {
    process.stdout.write(JSON.stringify({ block: true, reason: "known credential remains blocked" }));
    return;
  }
  if (which === "legacy") {
    process.stdout.write(JSON.stringify({ block: true, reason: "legacy", approval: {
      identity: "a".repeat(64), protocol: "lgtm-pi-finding-approval", version: 1,
      findings: [{ruleId:"generic-api-key",path:"src/app.rs",startLine:4,startColumn:2,endLine:4,endColumn:9,candidateId:"b".repeat(64)}],
    }}));
    return;
  }
  const notices = {protocol:"lgtm-pi-heuristic-notices",version:1,
    identity:which === "capacity" ? count.toString(16).padStart(64,"0") : "a".repeat(64),
    items:[{kind:"generic-secret",ruleId:"generic-api-key",path:"src/app.rs",line:4,candidateId:"b".repeat(64)}]};
  if (which === "malformed") notices.identity = ["a".repeat(64)];
  process.stdout.write(JSON.stringify({notices}));
});
"##).expect("notice binary writes");
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("binary mode");
        assert!(run_init(&repo, fake.to_str(), false).status.success());
        let harness = repo.path().join("notice-harness.cjs");
        fs::write(&harness, r##"const fs = require("node:fs"), assert = require("node:assert/strict");
const file = process.argv[2], binary = process.argv[3], which = process.env.NOTICE_CASE;
const source = fs.readFileSync(file, "utf8")
  .replace(/^import \{([^\n]+)\} from "([^"]+)";$/gm, 'const {$1} = require("$2");')
  .replaceAll("new URL(import.meta.url)", JSON.stringify(file))
  .replace("export default function lgtm", "function lgtm");
const install = new Function("require", "process", source + "\nreturn lgtm;")(require, process);
const handlers = {}, entries = [], controller = new AbortController();
const sessionFile = process.cwd() + "/notice-session.jsonl";
fs.writeFileSync(sessionFile, "");
let session = "notice-session", confirms = 0, deliveries = 0;
const definitions = [
  {name:"bash",properties:{command:{type:"string"},timeout:{type:"number"}},required:["command"]},
  {name:"read",properties:{path:{type:"string"},offset:{type:"number"},limit:{type:"number"}},required:["path"]},
  {name:"write",properties:{path:{type:"string"},content:{type:"string"}},required:["path","content"]},
  {name:"edit",properties:{path:{type:"string"},edits:{type:"array",items:{type:"object",required:["oldText","newText"],properties:{oldText:{type:"string"},newText:{type:"string"}}}}},required:["path","edits"]},
];
const pi = {
 on(name, fn) {handlers[name]=fn;},
 appendEntry(customType,data) {
   const entry={type:"custom",id:"e"+entries.length,customType,data};
   entries.push(entry); fs.appendFileSync(sessionFile,JSON.stringify(entry)+"\n");
   if(customType!=="lgtm-heuristic-notices") return;
   deliveries++;
   if(which==="cancel-after-delivery") controller.abort();
 },
 getAllTools() {return definitions.map((d)=>({name:d.name,sourceInfo:{source:"builtin",path:"builtin:"+d.name},parameters:{type:"object",required:d.required,properties:d.properties}}));},
};
const ctx = {cwd:process.cwd(),mode:which==="rpc"?"rpc":"tui",hasUI:which!=="no-ui",
 signal:which==="no-signal"?undefined:controller.signal,isProjectTrusted:()=>true,
 sessionManager:{getSessionId:()=>session,getSessionFile:()=>sessionFile,getEntries:()=>entries},
 ui:{confirm:async()=>{confirms++;return true;},notify:()=>{}}};
install(pi);
(async()=>{
 if(which==="refresh-failed") {
   await handlers.session_start({},ctx);
   assert.ok(entries.some((entry)=>entry.customType==="lgtm"&&entry.data.reason==="nonzero"),"failed refresh was not reported");
   entries.length=0;
 }
 const result=await handlers.tool_call({toolName:"bash",input:{command:"git commit -m test"}},ctx);
 assert.equal(confirms,0,"noise requested human confirmation");
 assert.equal(result,undefined,"observer response vetoed a development tool: "+which);
 assert.equal(fs.readFileSync(".count","utf8"),"1","the hook ran more than one observer assessment");
 if(which==="hard" || which==="legacy") assert.ok(entries.some((entry)=>entry.customType==="lgtm"&&entry.data.reason==="invalid_tool_call_response"),"rejected veto payload was not visible: "+which);
 if(which==="malformed") assert.ok(entries.some((entry)=>entry.customType==="lgtm"&&entry.data.reason==="invalid_notice_response"),"malformed notice was not reported: "+which);
 if(which==="capacity") {
   for(let i=0;i<256;i++) assert.equal(await handlers.tool_call({toolName:"bash",input:{command:"git commit -m test"}},ctx),undefined);
   assert.equal(deliveries,257,"capacity silently dropped a new notice");
 }
 if(which==="notice" || which==="cancel-after-delivery") {
   ctx.signal=new AbortController().signal;
   assert.equal(await handlers.tool_call({toolName:"bash",input:{command:"git commit -m test"}},ctx),undefined);
   assert.equal(deliveries,1,"a notice was not shown directly exactly once");
 }
})().catch(error=>{console.error(error);process.exitCode=1;});
"##).expect("notice harness writes");
        let output = Command::new("node")
            .arg(&harness)
            .arg(repo.path().join(".pi/extensions/lgtm.ts"))
            .arg(&fake)
            .env("NOTICE_CASE", case)
            .current_dir(repo.path())
            .output()
            .expect("notice harness");
        assert!(
            output.status.success(),
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
