#!/usr/bin/env node
// Fail unless every SonarQube Cloud finding on the analysed commit has a recorded exception.
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");

const API = "https://sonarcloud.io/api";
const PROJECT = "tcbuilds_lgtm";
const EXCEPTIONS = ".github/sonar-exceptions.json";
const FIELDS = "before,file,line,reason,rule";
// Every status but FIXED: accepting a finding in the SonarQube UI must not bypass the repository record.
const ISSUE_STATUSES = "OPEN,CONFIRMED,ACCEPTED,FALSE_POSITIVE,DEFERRED";
// Built from two parts so that this file does not match its own search.
const SUPPRESSION = ["NO", "SONAR"].join("");
const ATTEMPTS = 5;
const RETRY_MS = 5_000;
const TIMEOUT_MS = 30_000;

// API text is untrusted: control characters and "##[" could forge GitHub workflow commands.
function clean(text) {
  return String(text).replaceAll(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, " ").replaceAll("##[", "## [");
}

function parseTarget(env) {
  const sha = env.EXPECTED_SHA ?? "";
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error("EXPECTED_SHA must be a full commit SHA");
  const pullRequest = env.SONAR_PULL_REQUEST ?? "";
  if (pullRequest !== "" && !/^[1-9]\d{0,9}$/.test(pullRequest)) {
    throw new Error("SONAR_PULL_REQUEST must be a pull request number");
  }
  return { sha, pullRequest };
}

function sourceLines(root, file) {
  const full = path.resolve(root, file);
  if (!full.startsWith(path.resolve(root) + path.sep)) throw new Error(`path leaves the repository: ${file}`);
  return fs.readFileSync(full, "utf8").split(/\r?\n/).map((line) => line.trim());
}

function isText(value) {
  return typeof value === "string" && value.trim() !== "";
}

function validException(entry) {
  if (entry === null || typeof entry !== "object") return false;
  const keys = Object.keys(entry).sort((a, b) => a.localeCompare(b)).join(",");
  // "before" is empty for a finding under a blank line or on line 1.
  return keys === FIELDS && [entry.rule, entry.file, entry.line, entry.reason].every(isText)
    && typeof entry.before === "string"
    && [entry.before, entry.line].every((text) => text === text.trim());
}

// The preceding line tells apart identical lines; a pair found twice could cover a copied finding.
function requireOnce(root, { rule, file, before, line }) {
  const lines = sourceLines(root, file);
  const count = lines.filter((text, index) => text === line && (lines[index - 1] ?? "") === before).length;
  if (count === 1) return;
  const problem = count === 0 ? "stale exception, remove it" : "ambiguous exception";
  throw new Error(`${problem}: ${rule} ${file}: ${before} / ${line}`);
}

// An exception for code that no longer exists could silently cover a later finding.
function loadExceptions(root, text) {
  const entries = JSON.parse(text);
  if (!Array.isArray(entries)) throw new Error("exceptions file must be an array");
  const seen = new Set();
  for (const [index, entry] of entries.entries()) {
    if (!validException(entry)) throw new Error(`exception ${index + 1} needs exactly ${FIELDS}, all non-blank except before`);
    const key = JSON.stringify([entry.rule, entry.file, entry.before, entry.line]);
    if (seen.has(key)) throw new Error(`exception ${index + 1} is a duplicate`);
    seen.add(key);
    requireOnce(root, entry);
  }
  return entries;
}

function transient(message) {
  return Object.assign(new Error(message), { retry: true });
}

async function getJson(io, route, query) {
  const url = `${API}/${route}?${new URLSearchParams(query)}`;
  let status;
  let body;
  try {
    const response = await io.fetch(url, { signal: AbortSignal.timeout(TIMEOUT_MS) });
    status = response.status;
    body = await response.text();
  } catch (error) {
    throw transient(`${route} request failed: ${error.message}`);
  }
  if (status >= 500) throw transient(`${route} returned HTTP ${status}`);
  if (status !== 200) throw new Error(`${route} returned HTTP ${status}`);
  return JSON.parse(body);
}

async function retry(io, operation) {
  for (let attempt = 1; ; attempt += 1) {
    try {
      return await operation();
    } catch (error) {
      if (!error.retry || attempt >= ATTEMPTS) throw error;
      await io.sleep(RETRY_MS);
    }
  }
}

// issues/search answers "0 issues" for an analysis that does not exist, so existence is proved first.
async function proveAnalysis(io, { sha, pullRequest }) {
  const [route, list] = pullRequest
    ? ["project_pull_requests/list", "pullRequests"]
    : ["project_branches/list", "branches"];
  const body = await getJson(io, route, { project: PROJECT });
  if (!Array.isArray(body?.[list])) throw new Error(`${route} response is malformed`);
  const found = body[list].find((item) =>
    pullRequest ? String(item?.key) === pullRequest : item?.name === "main");
  if (found?.commit?.sha !== sha) throw transient(`no SonarQube analysis of commit ${sha}`);
}

async function getAll(io, route, list, query) {
  const body = await retry(io, () => getJson(io, route, { ...query, ps: "500" }));
  const items = body?.[list];
  const total = body?.paging?.total;
  if (!Array.isArray(items) || !Number.isInteger(total)) throw new Error(`${route} response is malformed`);
  if (total > items.length) throw new Error(`${route} returned ${items.length} of ${total} results`);
  return items;
}

function fileOf(component) {
  const prefix = `${PROJECT}:`;
  return component.startsWith(prefix) ? component.slice(prefix.length) : component;
}

// A finding without a readable source line cannot match any exception.
function linesAt(root, file, line) {
  if (!Number.isInteger(line) || line < 1) return {};
  try {
    const lines = sourceLines(root, file);
    return { before: lines[line - 2] ?? "", line: lines[line - 1] };
  } catch {
    return {};
  }
}

function toFinding(route, rule, item) {
  if (![rule, item?.component, item?.message].every(isText)) {
    throw new Error(`${route} returned a malformed result`);
  }
  return { rule, component: item.component, line: item.line, message: item.message };
}

// Each exception is consumed by one finding, so a second copy of a finding is still reported.
function unexplained(root, results, exceptions) {
  const unused = [...exceptions];
  const findings = [];
  for (const { rule, component, line, message } of results) {
    const file = fileOf(component);
    const source = linesAt(root, file, line);
    const match = unused.findIndex((entry) => entry.rule === rule && entry.file === file
      && entry.before === source.before && entry.line === source.line);
    if (match === -1) findings.push(`${rule} ${file}:${line ?? "-"} ${message}`);
    else unused.splice(match, 1);
  }
  return findings;
}

// A suppression comment hides a finding from SonarQube, leaving no record at all.
function suppressions(io) {
  let output;
  try {
    output = io.execFile("git", ["grep", "-I", "-i", "-n", "-e", SUPPRESSION],
      { cwd: io.root, encoding: "utf8", timeout: TIMEOUT_MS });
  } catch (error) {
    // git grep exits 1 when nothing matches; every other failure leaves the question open.
    if (error.status === 1) return [];
    throw new Error(`git grep failed: ${error.message}`);
  }
  return output.split("\n").filter(Boolean)
    .map((match) => `suppression comment ${match.split(":", 2).join(":")}`);
}

// Both searches must describe the expected commit. Every hotspot counts: a reviewer choosing "Fixed"
// in the UI is not proof that the code changed.
async function fetchResults(io, target) {
  const scope = target.pullRequest ? { pullRequest: target.pullRequest } : { branch: "main" };
  await retry(io, () => proveAnalysis(io, target));
  const issues = await getAll(io, "issues/search", "issues",
    { componentKeys: PROJECT, issueStatuses: ISSUE_STATUSES, ...scope });
  const hotspots = await getAll(io, "hotspots/search", "hotspots", { projectKey: PROJECT, ...scope });
  // A newer analysis published during the fetch would make these results describe another commit.
  await retry(io, () => proveAnalysis(io, target));
  return [
    ...issues.map((issue) => toFinding("issues/search", issue?.rule, issue)),
    ...hotspots.map((hotspot) => toFinding("hotspots/search", hotspot?.ruleKey, hotspot)),
  ];
}

async function check(io) {
  const target = parseTarget(io.env);
  const text = fs.readFileSync(path.join(io.root, EXCEPTIONS), "utf8");
  const exceptions = loadExceptions(io.root, text);
  const suppressed = suppressions(io);
  const results = await fetchResults(io, target);
  const findings = [...suppressed, ...unexplained(io.root, results, exceptions)];
  return { findings, total: results.length };
}

// Every line carries a fixed prefix, so API text can never begin a "::" workflow command.
async function run(io) {
  try {
    const { findings, total } = await check(io);
    for (const finding of findings) io.log(`- ${clean(finding)}`);
    if (findings.length > 0) {
      io.log(`sonar: ${findings.length} finding(s) without an exception; fix them or justify them in ${EXCEPTIONS}`);
      return 1;
    }
    io.log(`sonar: ${total} finding(s), all with a recorded exception`);
    return 0;
  } catch (error) {
    io.log(`sonar: check failed: ${clean(error.message)}`);
    return 1;
  }
}

module.exports = { run };

if (require.main === module) {
  run({
    env: process.env,
    root: path.resolve(__dirname, ".."),
    execFile: execFileSync,
    fetch: globalThis.fetch,
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    log: console.log,
  }).then((code) => { process.exitCode = code; })
    .catch((error) => {
      console.log(`sonar: check failed: ${clean(error?.message)}`);
      process.exitCode = 1;
    });
}
