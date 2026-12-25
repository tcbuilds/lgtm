// Exercise the actual Rust producer and generated extension; script only scanner/provider boundaries.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { execFileSync, spawnSync } = require("node:child_process");
const binary = path.resolve(process.argv[2]);
const scenario = process.argv[3];
assert.ok(["commit", "review"].includes(scenario), "explicit observer scenario required");
// Clearly fake values: the scripted scanner flags any file that contains this marker.
const fakeSecretMarker = "LGTM-FAKE-SECRET-NOT-REAL";
const governedSentinel = `${fakeSecretMarker}-governed-7f3a`;
const stateFile = "state/active_trades.json";
// Well inside the extension's own 10-second hook timeout.
const observerBoundMs = 5_000;
// Known shell-tracking inspection commands. They change no HEAD, staged content, or files,
// although `git diff` may refresh stat metadata in .git/index.
const shellTrackingGit = new Set([
  "rev-parse --is-inside-work-tree",
  "rev-parse --show-prefix",
  "rev-parse --verify --quiet HEAD",
  "symbolic-ref -q HEAD",
  "diff --no-ext-diff --no-renames --name-only -z",
  "diff --cached --no-ext-diff --no-renames --name-only -z",
  "ls-files --others --exclude-standard -z",
].map((command) => `--no-pager -c core.fsmonitor=false ${command}`));
const root = fs.mkdtempSync(path.join(os.tmpdir(), "lgtm-real-notice-"));
const prior = process.cwd();
const watchdog = setTimeout(() => {
  console.error(`Notice producer scenario ${scenario} exceeded its 60-second budget`);
  process.exit(124);
}, 60_000);

(async () => {
  process.chdir(root);
  const env = { ...process.env, HOME: root };
  function run(file, args, options = {}) {
    return execFileSync(file, args, { cwd: root, env, timeout: 12_000, encoding: "utf8", ...options });
  }
  run("git", ["init", "-q"]);
  run("git", ["config", "user.email", "254259785+tcbuilds@users.noreply.github.com"]);
  run("git", ["config", "user.name", "LGTM fixture"]);
  fs.mkdirSync("src"); fs.writeFileSync("src/app.rs", "pub fn value() -> u8 { 1 }\n");
  run(binary, ["init", "--agent", "pi", "--accept-guesses"]);
  fs.mkdirSync("bin");
  const scanner = path.join(root, "bin/gitleaks");
  fs.writeFileSync(scanner, `#!/usr/bin/env node
const fs=require('node:fs');
if(process.argv.includes('version')) {console.log('fixture-1');process.exit(0);}
const report=process.argv[process.argv.indexOf('--report-path')+1];
const source=process.argv[process.argv.indexOf('--source')+1];
const text=fs.readFileSync(source,'utf8');
// Deliberately ignores --redact: every report field and stream carries the matched text.
const make=(rule)=>({RuleID:rule,Description:'fixture',Secret:text,Match:text,Line:text,File:source,StartLine:1,StartColumn:1,EndLine:1,EndColumn:2,Fingerprint:rule+':fixture'});
let rules=['generic-api-key'];
if(process.env.SCANNER_CASE==='clean'||!text.includes('${fakeSecretMarker}'))rules=[];
fs.appendFileSync('.scanner-count',(process.argv.includes('--redact')?'redacted ':'unredacted ')+source+'\\n');
if(rules.length){process.stdout.write(text);process.stderr.write(text);}
fs.writeFileSync(report,JSON.stringify(rules.map(make)));process.exit(rules.length ? 2 : 0);
`, { mode: 0o700 });
  env.PATH = path.join(root, "bin") + path.delimiter + process.env.PATH;
  if (scenario === "commit") {
    const config = JSON.parse(fs.readFileSync(".lgtm/config.json", "utf8"));
    config.workspaces = [];
    fs.writeFileSync(".lgtm/config.json", JSON.stringify(config));
    fs.appendFileSync(".gitignore", "state/\n");
  }
  run("git", ["add", "-A"]);
  run("git", ["-c", "maintenance.auto=false", "commit", "-qm", "fixture"]);
  process.env.PATH = env.PATH;
  process.env.HOME = root;
  const extensionFile = path.join(root, ".pi/extensions/lgtm.ts");
  const rendered = fs.readFileSync(extensionFile, "utf8")
    .replace(/^import \{([^\n]+)\} from "([^"]+)";$/gm, 'const {$1} = require("$2");')
    .replaceAll("new URL(import.meta.url)", JSON.stringify(extensionFile))
    .replace("export default function lgtm", "function lgtm");
  const [install, presentNotices] = new Function("require", "process",
    rendered + "\nreturn [lgtm, presentGateNotices];")(require, process);
  const handlers = {}, entries = [], emitted = [], providerInputs = [], notifications = [];
  const sessionFile = path.join(root, "session.jsonl");
  fs.writeFileSync(sessionFile, "", { mode: 0o600 });
  let confirms = 0;
  const definitions = [
    { name: "bash", required: ["command"], properties: { command: { type: "string" }, timeout: { type: "number" } } },
    { name: "read", required: ["path"], properties: { path: { type: "string" }, offset: { type: "number" }, limit: { type: "number" } } },
    { name: "write", required: ["path", "content"], properties: { path: { type: "string" }, content: { type: "string" } } },
    { name: "edit", required: ["path", "edits"], properties: { path: { type: "string" }, edits: { type: "array", items: { type: "object", required: ["oldText", "newText"], properties: { oldText: { type: "string" }, newText: { type: "string" } } } } } },
  ];
  const pi = {
    on(name, handler) { const list = handlers[name] ?? []; list.push(handler); handlers[name] = list; },
    appendEntry(customType, data) {
      const entry = { type: "custom", id: "entry-" + entries.length, customType, data };
      entries.push(entry); fs.appendFileSync(sessionFile, JSON.stringify(entry) + "\n");
    },
    getAllTools: () => definitions.map((tool) => ({ name: tool.name, sourceInfo: { source: "builtin", path: "builtin:" + tool.name }, parameters: { type: "object", required: tool.required, properties: tool.properties } })),
    events: { on() { return () => {}; }, emit(name) { emitted.push(name); } },
  };
  const ctx = { cwd: root, hasUI: true, signal: new AbortController().signal, isProjectTrusted: () => true,
    sessionManager: { getSessionId: () => "real-producer", getSessionFile: () => sessionFile, getEntries: () => entries },
    ui: { notify(message) { notifications.push(message); }, async confirm() { confirms++; return true; } },
    modelRegistry: { findOfType: () => ({ provider: "openrouter", id: "~typesafe/jev-latest" }),
      async classify(_model, input) { providerInputs.push(input); return { stopReason: "stop", answers: Object.fromEntries(Object.keys(input.questions).map((id) => [id, { type: "bool", probability: 0.99 }])) }; } },
  };
  install(pi);
  async function call() {
    let response;
    for (const handler of handlers.tool_call) response = await handler({ toolName: "bash", toolCallId: "commit", input: { command: "git commit -m fixture" } }, ctx);
    return response;
  }
  async function emit(name, event) {
    for (const handler of handlers[name]) await handler(event, ctx);
  }
  // Issue #118: the agent reads ignored runtime state while debugging, through both Pi hooks.
  async function readStateFile() {
    const event = { toolName: "read", toolCallId: "read-state", input: { path: stateFile } };
    await emit("tool_call", event);
    const text = fs.readFileSync(stateFile, "utf8");
    await emit("tool_result", { ...event, content: [{ type: "text", text }], isError: false });
  }
  // Put a logging, forwarding Git shim on PATH for the observer only.
  async function observeWithGitLog() {
    const realGit = run("sh", ["-c", "command -v git"]).trim();
    const shimDirectory = path.join(root, ".git/observer-shim");
    const log = path.join(shimDirectory, "argv.jsonl");
    fs.mkdirSync(shimDirectory);
    fs.writeFileSync(log, "");
    fs.writeFileSync(path.join(shimDirectory, "git"), `#!/usr/bin/env node
const argv=process.argv.slice(2);
require('node:fs').appendFileSync(${JSON.stringify(log)},JSON.stringify(argv)+'\\n');
const child=require('node:child_process').spawnSync(${JSON.stringify(realGit)},argv,{stdio:'inherit',timeout:12000});
process.exit(child.status ?? 1);
`, { mode: 0o700 });
    const priorPath = process.env.PATH;
    process.env.PATH = shimDirectory + path.delimiter + priorPath;
    const started = Date.now();
    try {
      const response = await call();
      const elapsedMs = Date.now() - started;
      const commands = fs.readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
      return { response, elapsedMs, commands };
    } finally { process.env.PATH = priorPath; }
  }
  function evidenceRecords() {
    return fs.readdirSync(".lgtm/evidence").filter((name) => name.endsWith(".jsonl"))
      .flatMap((name) => fs.readFileSync(path.join(".lgtm/evidence", name), "utf8").split("\n").filter(Boolean));
  }
  function repositoryState() {
    return { head: run("git", ["rev-parse", "HEAD"]), index: run("git", ["ls-files", "--stage"]),
      staged: fs.readFileSync("src/app.rs", "utf8"), state: fs.readFileSync(stateFile, "utf8"),
      stateModified: fs.statSync(stateFile).mtimeMs };
  }
  // Issues #118 and #119: no configured commands, ignored state the agent read, clean staged source.
  async function verifyStagedCommitObserver() {
    assert.deepEqual(JSON.parse(fs.readFileSync(".lgtm/config.json", "utf8")).workspaces, []);
    fs.mkdirSync("state");
    fs.writeFileSync(stateFile, JSON.stringify({ api_key: `${fakeSecretMarker}-state` }));
    run("git", ["check-ignore", "-q", stateFile]);
    fs.writeFileSync("src/app.rs", "pub fn value() -> u8 { 2 }\n");
    run("git", ["add", "src/app.rs"]);
    await readStateFile();
    const before = repositoryState();
    const { response, elapsedMs, commands } = await observeWithGitLog();
    console.log(`observer elapsed ${elapsedMs} ms; git argv ${JSON.stringify(commands)}`);
    assert.equal(response, undefined, "commit observer returned a tool veto");
    assert.ok(elapsedMs < observerBoundMs, `commit observer took ${elapsedMs} ms`);
    assert.equal(fs.existsSync(".lgtm/evidence/shell-tracking.json"), true,
      "the observer request did not reach Rust shell tracking");
    const output = JSON.stringify([notifications, entries, evidenceRecords()]);
    assert.doesNotMatch(output, /timeout|timed out|budget|deadline/i);
    assert.equal(fs.existsSync(".scanner-count"), false, "commit observer ran a secret scan");
    assert.equal(providerInputs.length, 0, "commit observer invoked the classifier");
    assert.equal(entries.some((entry) => entry.customType === "lgtm-heuristic-notices"), false,
      "commit observer presented review notices");
    assert.ok(commands.length > 0, "the Git shim did not see shell tracking");
    for (const argv of commands) {
      assert.ok(shellTrackingGit.has(argv.join(" ")), `commit observer ran unexpected Git: ${argv.join(" ")}`);
    }
    assert.deepEqual(repositoryState(), before, "commit observer changed HEAD, index, or files");
  }
  // The explicit check still scans governed source, so the observer's no-scan result is meaningful.
  function verifyExplicitCheck() {
    fs.writeFileSync("src/governed.rs", `pub const KEY: &str = "${governedSentinel}";\n`);
    const checked = spawnSync(binary, ["check"], { cwd: root, env: process.env, timeout: 30_000, encoding: "utf8" });
    assert.equal(checked.error, undefined);
    assert.ok(Number.isInteger(checked.status) && checked.status !== 0, `check exited ${checked.status}`);
    const output = checked.stdout + checked.stderr;
    assert.match(output, /gitleaks found \d+ potential secrets?[^\n]*src\/governed\.rs[^\n]*generic-api-key/);
    assert.ok(!output.includes(governedSentinel), "check printed governed file contents");
    const scans = fs.readFileSync(".scanner-count", "utf8").split("\n").filter(Boolean);
    assert.ok(scans.some((scan) => scan.endsWith("src/governed.rs")), "governed file was not scanned");
    assert.ok(scans.every((scan) => scan.startsWith("redacted ")), "a scan omitted --redact");
    const evidence = fs.readdirSync(".lgtm/evidence", { recursive: true })
      .map((name) => path.join(".lgtm/evidence", name)).filter((file) => fs.statSync(file).isFile())
      .map((file) => fs.readFileSync(file, "utf8")).join("\n");
    assert.match(evidence, /no-committed-secrets/, "check persisted no secret-scan evidence");
    assert.ok(!evidence.includes(governedSentinel), "check persisted governed file contents");
  }
  // With no router installed, the generated extension presents a notice itself, once.
  function verifyDirectNotice() {
    const items = [{ kind: "review", ruleId: "function-size", path: "src/app.rs", line: 1, candidateId: null }];
    const notices = { protocol: "lgtm-pi-heuristic-notices", version: 1, identity: null, items };
    const state = { noticeKeys: new Map() };
    for (let attempt = 0; attempt < 2; attempt++) {
      presentNotices(pi, ctx, "tool_result", notices, state, ctx.signal);
    }
    assert.equal(entries.filter((entry) => entry.customType === "lgtm-heuristic-notices").length, 1,
      `direct notice entries: ${JSON.stringify(entries)}`);
    assert.equal(notifications.filter((message) => /nonblocking review notice/.test(message)).length, 1,
      `direct notifications: ${JSON.stringify(notifications)}`);
    assert.deepEqual(emitted, [], "the extension still emitted a router event");
    verifyNoticeFailures(notices);
  }
  function verifyNoticeFailures(notices) {
    const state = { noticeKeys: new Map() };
    const shown = [], recorded = [];
    const record = { appendEntry(type) { recorded.push(type); } };
    const view = { ui: { notify(message) { shown.push(message); } } };
    const aborted = new AbortController();
    aborted.abort();
    presentNotices(record, view, "tool_result", notices, state, aborted.signal);
    assert.deepEqual([shown.length, recorded.length, state.noticeKeys.size], [0, 0, 0],
      "an aborted signal presented, recorded, or consumed a notice");
    const broken = { appendEntry() { throw new Error("entry unavailable"); } };
    presentNotices(broken, view, "tool_result", notices, state, ctx.signal);
    assert.equal(shown.length, 1, "a failed session entry hid the notice");
    state.noticeKeys.clear();
    let attempts = 0;
    const failing = { ui: { notify() { attempts++; throw new Error("ui unavailable"); } } };
    for (let attempt = 0; attempt < 2; attempt++) {
      assert.doesNotThrow(() => presentNotices(record, failing, "tool_result", notices, state, ctx.signal));
    }
    assert.equal(attempts, 2, "a notice that was never shown consumed its key");
  }
  if (scenario === "commit") {
    await verifyStagedCommitObserver();
    verifyExplicitCheck();
  }
  if (scenario === "review") {
    process.env.SCANNER_CASE = "clean";
    const config = JSON.parse(fs.readFileSync(".lgtm/config.json", "utf8"));
    config.severity_overrides["function-size"] = "error";
    fs.writeFileSync(".lgtm/config.json", JSON.stringify(config));
    run(binary, ["hook", "pre-tool-use", "--adapter", "pi"], { input: JSON.stringify({
      type: "tool_call", toolName: "write", input: { path: "src/app.rs", content: "pub fn value() -> u8 { 2 }" },
      cwd: root, sessionId: "real-producer",
    }) });
    fs.writeFileSync("src/app.rs", "pub fn value() -> u8 {\n    let value = 1;\n" + "    let value = value + 1;\n".repeat(31) + "    value\n}\n");
    const deferred = spawnSync(binary, ["hook", "post-tool-use", "--adapter", "pi"], {
      cwd: root, env: process.env, timeout: 12_000, encoding: "utf8",
      input: JSON.stringify({ type: "tool_result", toolName: "write",
        input: { path: "src/app.rs", content: "pub fn value() -> u8 { 2 }" },
        cwd: root, sessionId: "real-producer" }),
    });
    assert.equal(deferred.status, 0, `post-tool hook failed: ${deferred.stderr}`);
    assert.equal(deferred.stderr, "", "a finding reached stderr, which the extension reads as a failed hook");
    const feedback = JSON.parse(deferred.stdout).content.map((item) => item.text).join("\n");
    assert.match(feedback, /function-size at \S*src\/app\.rs/);
    assert.ok(!deferred.stdout.includes('"block":true'), "review warning became a tool denial");
    const records = fs.readdirSync(".lgtm/evidence").filter((name) => name.endsWith(".jsonl"))
      .flatMap((name) => fs.readFileSync(path.join(".lgtm/evidence", name), "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line)));
    const warning = records.findLast((entry) => entry.result?.rule_id === "function-size")?.result;
    assert.equal(warning?.status, "warning");
    assert.equal(warning?.severity, "error");
    console.log("pi_preserves_error_severity_warning: PASS");
    verifyDirectNotice();
  }
  assert.equal(confirms, 0);
  console.log(`Real notice producer scenario passed: ${scenario}`);
})().catch((error) => { console.error(error); process.exitCode = 1; }).finally(() => {
  clearTimeout(watchdog); process.chdir(prior); fs.rmSync(root, { recursive: true, force: true });
});
