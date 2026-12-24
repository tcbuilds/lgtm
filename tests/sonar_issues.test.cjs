// The SonarQube exception check must fail closed on every uncertain state.
const assert = require("node:assert");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const { run } = require("../scripts/sonar-issues.cjs");

const repository = path.resolve(__dirname, "..");
const exceptionsText = fs.readFileSync(path.join(repository, ".github/sonar-exceptions.json"), "utf8");
const exceptions = JSON.parse(exceptionsText);
const SHA = "0123456789abcdef0123456789abcdef01234567";
const OTHER_SHA = "f".repeat(40);
const STATUSES = "OPEN,CONFIRMED,ACCEPTED,FALSE_POSITIVE,DEFERRED";
// Built from two parts so that this file does not match the search it tests.
const SUPPRESSION = ["NO", "SONAR"].join("");

// Locates each excepted pair of lines in the real source, as the scanner would report it.
function knownIssues() {
  return exceptions.map(({ rule, file, before, line }) => {
    const lines = fs.readFileSync(path.join(repository, file), "utf8").split("\n").map((text) => text.trim());
    const index = lines.findIndex((text, at) => text === line && lines[at - 1] === before);
    return { rule, component: `tcbuilds_lgtm:${file}`, line: index + 1, message: "known" };
  });
}

function page(list, items, total = items.length) {
  return { paging: { total }, [list]: items };
}

// The decoys carry another commit, so picking the wrong entry fails.
function responses(overrides = {}) {
  const decoy = { commit: { sha: OTHER_SHA } };
  return {
    "project_branches/list": { branches: [{ name: "old", ...decoy }, { name: "main", commit: { sha: SHA } }] },
    "project_pull_requests/list": { pullRequests: [{ key: "6", ...decoy }, { key: "7", commit: { sha: SHA } }] },
    "issues/search": page("issues", knownIssues()),
    "hotspots/search": page("hotspots", []),
    ...overrides,
  };
}

function noMatches() {
  throw Object.assign(new Error("no matches"), { status: 1 });
}

// A number stands for an HTTP status, an Error for a network failure and a function for a changing body.
async function check({ bodies = responses(), env = {}, root = repository, execFile = noMatches } = {}) {
  const output = [];
  const urls = [];
  const delays = [];
  const code = await run({
    env: { EXPECTED_SHA: SHA, ...env },
    root,
    execFile,
    fetch: async (url, options) => {
      assert.ok(options.signal instanceof AbortSignal);
      urls.push(url);
      let body = bodies[new URL(url).pathname.replace("/api/", "")];
      if (typeof body === "function") body = body();
      if (body instanceof Error) throw body;
      if (typeof body === "number") return { status: body, text: async () => "" };
      return { status: 200, text: async () => (typeof body === "string" ? body : JSON.stringify(body)) };
    },
    sleep: async (ms) => { delays.push(ms); },
    log: (line) => output.push(line),
  });
  return { code, output: output.join("\n"), urls, delays };
}

function withResults(issues, hotspots = [], total = issues.length) {
  return { bodies: responses({
    "issues/search": page("issues", issues, total),
    "hotspots/search": page("hotspots", hotspots),
  }) };
}

function asHotspot({ rule, ...issue }, extra = {}) {
  return { ...issue, ruleKey: rule, status: "TO_REVIEW", ...extra };
}

// Copies only what the check reads, so a test can alter the exceptions or the source.
function fixture(t, text) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "sonar-issues-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.mkdirSync(path.join(root, ".github"));
  fs.writeFileSync(path.join(root, ".github/sonar-exceptions.json"), text);
  for (const file of new Set(exceptions.map((entry) => entry.file))) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.copyFileSync(path.join(repository, file), path.join(root, file));
  }
  return root;
}

test("the checked-in exceptions cover the known issues in the real source tree", async () => {
  const result = await check({ execFile: execFileSync });
  assert.strictEqual(result.code, 0, result.output);
  assert.match(result.output, /: 7 finding/);
});

test("both searches send exactly the expected query", async () => {
  for (const [env, scope] of [[{}, { branch: "main" }], [{ SONAR_PULL_REQUEST: "7" }, { pullRequest: "7" }]]) {
    const result = await check({ env });
    assert.strictEqual(result.code, 0, result.output);
    const searches = result.urls.map((url) => new URL(url)).filter((url) => url.pathname.endsWith("/search"));
    assert.deepStrictEqual(searches.map((url) => Object.fromEntries(url.searchParams)), [
      { componentKeys: "tcbuilds_lgtm", issueStatuses: STATUSES, ps: "500", ...scope },
      { projectKey: "tcbuilds_lgtm", ps: "500", ...scope },
    ]);
  }
});

test("a new issue fails", async () => {
  const issue = { rule: "rust:S1", component: "tcbuilds_lgtm:src/lib.rs", line: 1, message: "new thing" };
  const result = await check(withResults([...knownIssues(), issue]));
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /^- rust:S1 src\/lib\.rs:1 new thing$/m);
});

test("another rule, file or line is not covered", async () => {
  const [first] = knownIssues();
  const variants = [
    { rule: "rust:S1" },
    { component: "tcbuilds_lgtm:src/copy.rs" },
    { line: first.line + 1 },
    { line: undefined },
  ];
  for (const variant of variants) {
    const result = await check(withResults([{ ...first, ...variant }]));
    assert.strictEqual(result.code, 1, JSON.stringify(variant));
  }
});

test("an identical file elsewhere is not covered", async (t) => {
  const root = fixture(t, exceptionsText);
  fs.copyFileSync(path.join(root, "src/report.rs"), path.join(root, "src/copy.rs"));
  const [first] = knownIssues();
  const result = await check({ ...withResults([{ ...first, component: "tcbuilds_lgtm:src/copy.rs" }]), root });
  assert.strictEqual(result.code, 1, result.output);
});

test("the same line under another preceding line is not covered", async (t) => {
  const root = fixture(t, exceptionsText);
  const file = path.join(root, "src/report.rs");
  fs.appendFileSync(file, "struct Copy {\n    tool: Option<String>,\n}\n");
  const [first] = knownIssues();
  const line = fs.readFileSync(file, "utf8").split("\n").length - 2;
  const result = await check({ ...withResults([{ ...first, line }]), root });
  assert.strictEqual(result.code, 1, result.output);
  assert.match(result.output, /1 finding\(s\)/);
});

test("a copied pair of lines makes the exception ambiguous", async (t) => {
  const root = fixture(t, exceptionsText);
  const { before, line } = exceptions[0];
  fs.appendFileSync(path.join(root, "src/report.rs"), `${before}\n${line}\n`);
  const result = await check({ root });
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /ambiguous exception/);
});

test("one exception does not cover a second copy of an issue", async () => {
  const issues = knownIssues();
  const result = await check(withResults([...issues, issues[0]]));
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /1 finding\(s\)/);
});

test("every hotspot needs an exception, whatever its resolution", async () => {
  const [first] = knownIssues();
  const other = { ...first, rule: "rust:S2", message: "review me" };
  for (const state of [{}, { status: "REVIEWED", resolution: "SAFE" }, { status: "REVIEWED", resolution: "ACKNOWLEDGED" },
    { status: "REVIEWED", resolution: "FIXED" }]) {
    const result = await check(withResults([], [asHotspot(other, state)]));
    assert.strictEqual(result.code, 1, JSON.stringify(state));
    assert.match(result.output, /rust:S2 src\/report\.rs/);
  }
  assert.strictEqual((await check(withResults([], [asHotspot(first)]))).code, 0);
  assert.strictEqual((await check(withResults([first], [asHotspot(first)]))).code, 1);
});

test("a hotspot without a rule key fails", async () => {
  const [{ component, line }] = knownIssues();
  const result = await check(withResults([], [{ component, line, message: "review me" }]));
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /malformed/);
});

test("an unscanned pull request fails although its issue search is empty", async () => {
  const bodies = responses({
    "project_pull_requests/list": { pullRequests: [] },
    "issues/search": page("issues", []),
  });
  const result = await check({ bodies, env: { SONAR_PULL_REQUEST: "99999" } });
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /no SonarQube analysis/);
  assert.ok(!result.urls.some((url) => url.includes("issues/search")));
});

test("another commit's analysis fails after bounded retries", async () => {
  const result = await check({ env: { EXPECTED_SHA: "e".repeat(40) } });
  assert.strictEqual(result.code, 1);
  assert.strictEqual(result.urls.length, 5);
  assert.strictEqual(result.delays.length, 4);
});

test("an analysis replaced during the fetch fails", async () => {
  let proofs = 0;
  const branches = () => {
    proofs += 1;
    return { branches: [{ name: "main", commit: { sha: proofs === 1 ? SHA : OTHER_SHA } }] };
  };
  const result = await check({ bodies: responses({ "project_branches/list": branches }) });
  assert.strictEqual(result.code, 1, result.output);
  assert.match(result.output, /no SonarQube analysis/);
});

test("a pull request analysis without a commit fails", async () => {
  const bodies = responses({ "project_pull_requests/list": { pullRequests: [{ key: "7" }] } });
  const result = await check({ bodies, env: { SONAR_PULL_REQUEST: "7" } });
  assert.strictEqual(result.code, 1);
});

test("network and server errors retry a bounded number of times then fail", async () => {
  for (const failure of [new Error("offline"), 503]) {
    const result = await check({ bodies: responses({ "issues/search": failure }) });
    assert.strictEqual(result.code, 1, result.output);
    assert.strictEqual(result.delays.length, 4);
  }
});

test("a missing, non-200 or malformed response fails", async () => {
  for (const body of [404, "not json", {}, { issues: [] }, page("issues", [{}])]) {
    const result = await check({ bodies: responses({ "issues/search": body }) });
    assert.strictEqual(result.code, 1, JSON.stringify(body));
  }
  for (const route of ["project_branches/list", "hotspots/search"]) {
    const result = await check({ bodies: responses({ [route]: {} }) });
    assert.strictEqual(result.code, 1, route);
  }
  const result = await check(withResults([], [{}]));
  assert.strictEqual(result.code, 1);
});

test("truncated paging fails", async () => {
  const result = await check(withResults(knownIssues(), [], 501));
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /7 of 501/);
});

test("a tracked suppression comment fails with its location", async (t) => {
  const root = fixture(t, exceptionsText);
  fs.writeFileSync(path.join(root, "a.js"), `ok();\nbad(); // ${SUPPRESSION.toLowerCase()}\n`);
  execFileSync("git", ["init", "-q"], { cwd: root, timeout: 30_000 });
  execFileSync("git", ["add", "-A"], { cwd: root, timeout: 30_000 });
  const result = await check({ root, execFile: execFileSync });
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /^- suppression comment a\.js:2$/m);
});

test("the suppression search is bounded and fails closed", async () => {
  const calls = [];
  const broken = (...call) => {
    calls.push(call);
    throw Object.assign(new Error("boom"), { status: 128 });
  };
  const result = await check({ execFile: broken });
  assert.strictEqual(result.code, 1);
  assert.match(result.output, /git grep failed/);
  const [[command, args, options]] = calls;
  assert.deepStrictEqual([command, ...args], ["git", "grep", "-I", "-i", "-n", "-e", SUPPRESSION]);
  assert.strictEqual(options.timeout, 30_000);
});

test("a stale exception fails", async (t) => {
  for (const change of [{ line: "removed: Option<String>," }, { before: "#[removed]" }]) {
    const stale = JSON.stringify([{ ...exceptions[0], ...change }]);
    const result = await check({ root: fixture(t, stale) });
    assert.strictEqual(result.code, 1);
    assert.match(result.output, /stale exception/);
  }
});

// Writes one source file and excepts each given line as having no text above it.
function blankBefore(t, source, texts) {
  const entries = texts.map((line) => ({ rule: "rust:S1", file: "src/x.rs", before: "", line, reason: "why" }));
  const root = fixture(t, JSON.stringify(entries));
  fs.writeFileSync(path.join(root, "src/x.rs"), source);
  return root;
}

test("an empty before covers line 1 and a line under a blank one", async (t) => {
  const root = blankBefore(t, "first();\n\nsecond();\n", ["first();", "second();"]);
  const issues = [1, 3].map((line) => ({ rule: "rust:S1", component: "tcbuilds_lgtm:src/x.rs", line, message: "m" }));
  const result = await check({ ...withResults(issues), root });
  assert.strictEqual(result.code, 0, result.output);
});

test("an empty before must still identify exactly one line", async (t) => {
  for (const [source, problem] of [["a();\n\na();\n", /ambiguous/], ["x();\na();\n", /stale/]]) {
    const result = await check({ root: blankBefore(t, source, ["a();"]) });
    assert.strictEqual(result.code, 1);
    assert.match(result.output, problem);
  }
});

// Each of these would fail later anyway, so the message proves validation rejected it.
test("a before that is not a trimmed string is rejected", async (t) => {
  const [good] = exceptions;
  const { before, ...missing } = good;
  const bad = [missing, ...[null, 1, ["x"], "  ", ` ${before}`].map((value) => ({ ...good, before: value }))];
  for (const entry of bad) {
    const result = await check({ root: fixture(t, JSON.stringify([entry])) });
    assert.strictEqual(result.code, 1);
    assert.match(result.output, /needs exactly/, JSON.stringify(entry));
  }
});

test("a bad exceptions file fails", async (t) => {
  const [good] = exceptions;
  const bad = [
    "not json",
    "{}",
    "[null]",
    JSON.stringify([{ ...good, extra: "x" }]),
    JSON.stringify([{ ...good, reason: " " }]),
    JSON.stringify([{ rule: good.rule, file: good.file, line: good.line, reason: good.reason }]),
    JSON.stringify([good, good]),
    JSON.stringify([{ ...good, file: "../outside.rs" }]),
  ];
  for (const text of bad) {
    const result = await check({ root: fixture(t, text) });
    assert.strictEqual(result.code, 1, text);
    assert.strictEqual(result.urls.length, 0, text);
  }
});

test("invalid inputs fail before any request", async () => {
  for (const env of [{ EXPECTED_SHA: "" }, { EXPECTED_SHA: "abc" }, { SONAR_PULL_REQUEST: "7&x=1" }]) {
    const result = await check({ env });
    assert.strictEqual(result.code, 1);
    assert.strictEqual(result.urls.length, 0);
  }
});

test("API text cannot start a workflow command", async () => {
  const issue = {
    rule: "::error::a",
    component: "tcbuilds_lgtm:src/x\n::warning::b",
    message: "c\r\n::add-mask::d\u2028::e ##[error]f",
  };
  const result = await check(withResults([issue]));
  assert.strictEqual(result.code, 1);
  const lines = result.output.split(/[\r\n\u2028\u2029]/);
  assert.strictEqual(lines.length, 2, result.output);
  assert.ok(!lines.some((line) => line.trimStart().startsWith("::") || line.includes("##[")));
});
