# Feature specification: One rule catalog for Claude Code, Pi and Google Antigravity

**Feature:** [tcbuilds/lgtm #161](https://github.com/tcbuilds/lgtm/issues/161) · **Branch:** `feat/antigravity-init` · **Baseline:** `cfa56f0a7d3b58524f7500ec84976def64cc4335` (`origin/main`, `v0.17.0`) · **Date:** 2026-12-31 UTC · **Target:** next release after v0.17.0.

**Status:** Specification for implementation, not a claim about a shipped binary. The delegated planning review is recorded in D-009. No product question remains open. Live compatibility and release checks remain open.

## Outcome

A developer runs `lgtm init` once. Claude Code and Pi get their existing project setup. Antigravity discovers the same rules without another copy or an LGTM hook. The developer can still select just one harness, preview changes or install guidance only. Upgrades keep owner settings and respect removals.

Today, an omitted agent selects Claude alone. Pi needs another invocation. There is no Antigravity manifest. Moving the rule files would break the existing loaders. Keep **one installed catalog** in `.claude/rules/`: `standards.md`, 25 other top-level files and eight files under `patterns/`. Only the copies embedded in the binary can drive enforcement. Installed text is editable guidance.

## User scenarios and independent checks

### US1 · P1 · Initialize a repository once

A developer in a clean Git repository runs `lgtm init` without `--agent`. One batch creates the shared project files and all three supported project surfaces. The developer repeats the command; no files change. In a separate repository, a malformed manifest, invalid settings, broken guidance markers or linked target causes a named error and no writes. This is the primary workflow. **Check:** AC-01, AC-02, AC-03.

### US2 · P1 · Load the right rules at the right time

A developer opens Rust, TypeScript or Python files. Each native loader sees the corresponding rule and pattern, not raw machine metadata or a second copy of the entry document from the project bridge. Invalid or oversized shipped metadata must fail validation before release. Without this behavior a successful installer can silently deliver no useful guidance. **Check:** AC-04 and AC-05, separately.

### US3 · P2 · Limit or inspect the installation

A developer selects guidance only, one explicit harness, or a read-only preview. Commands affect only their listed project scope. In particular, Codex must not gain the other three project directories. An invalid selected destination also fails in preview. **Check:** AC-06, AC-07.

### US4 · P2 · Set up a home directory and keep installations current

A developer installs globally, then upgrades a tracked project or invokes `lgtm refresh`. Legacy installations keep their scope. Edits to shipped files have recoverable backups. Deleting the bridge or removing the managed root block opts out of that output. **Check:** AC-08, AC-09. AC-10 applies to all four stories.

## Required behavior

| ID | Story | Contract |
|---|---|---|
| FR-001 | US1 | With no agent, initialize shared project state, Claude, Pi, the managed root entry and Antigravity in **one** preflight, stage and commit batch. Never run independent agent installers in sequence. |
| FR-002 | US1 | Write both workspace-relative directory entries shown below. One directory scan covers one level, so the second entry is required. No extra rule tree. |
| FR-003 | US1 | Validate an existing manifest under the read cap. Preserve owner fields, inherited manifests, entry order and filters. Merge only missing LGTM contributions. Repetition adds nothing. |
| FR-004 | US1 | Before any write, fail nonzero with a typed, path-specific error for unsafe targets or ancestors, oversized files, malformed JSON, non-object JSON, wrong field types, malformed entries or broken owned markers. Apply each file's own format contract. Never overwrite the bad input. |
| FR-005 | US1 | Preserve unrelated Claude settings, hooks and permissions, Pi packages, filters, settings, LSP routes and worker overrides. Preserve a foreign Pi extension with a note and finish other writes. Retain override warnings, trust checks and backup collision checks. |
| FR-006 | US2 | Add only optional `trigger` and `globs` to the closed frontmatter contract. Support the four trigger values below; `glob` requires `globs`. Reject unknown keys and wrong types in both input forms. |
| FR-007 | US2 | All 34 templates use polyglot YAML. Keep native `paths`, descriptions, policy records and bodies. Use one brace-free glob string per scoped file, the bounded state rule below, and an always-on entry. Every emitted rule must be **less than 24,000 bytes**. |
| FR-008 | US2 | When the root LGTM entry is present, prevent a second Antigravity entry from `standards.md`. Verify the exclusion and single effective instance in a live session. |
| FR-009 | US3 | Bare `--rules-only` installs just the shared catalog, managed root entry and workspace bridge in the project. No project config, ignore change, hook, extension, package settings or LSP file. |
| FR-010 | US3 | Explicit `--agent claude`, `pi`, `antigravity` or `codex` selects that harness only, both normally and with `--rules-only`. Keep Codex opt-in and its existing document and hook behavior. |
| FR-011 | US3 | Project, explicit-agent and global `--dry-run` list actual planned destinations and preservation notes without changing the repository or HOME. No writes, staging, registration, permission changes, checkpoint installation or retirement. |
| FR-012 | US4 | `-g` / `--global` keeps existing global Claude, Codex and Pi setup and adds a safe, live-verified personal Antigravity bridge as specified below. Never initialize the caller's repository. |
| FR-013 | US4 | Track combined and explicit scopes without breaking v1 reads. Refresh installed output, including an existing tracked bridge, through both refresh and update. Maintain digest and backup safety. Never restore a deleted bridge or removed root block implicitly. |

## Installation contract

In the table, **shared** means `.lgtm/config.json`, `.lgtm/execpolicy.json`, private `.lgtm/evidence/` and the `**/.lgtm/evidence/` ignore rule in `.gitignore`. **Catalog** means the 34 files under `.claude/rules/`. **Entry** means only the managed region of root `AGENTS.md`. **Bridge** means `.agents/rules.json`. **Pi project** means `.pi/extensions/lgtm.ts`, `.pi/settings.json` and `.pi/pi-lsp.json` with applicable routes.

| Project selection | Full init, in addition to shared | With `--rules-only`, no shared files |
|---|---|---|
| No `--agent` | Catalog, `.claude/settings.json`, Pi project, entry, bridge | Catalog, entry, bridge |
| `--agent claude` | Catalog, `.claude/settings.json` | Catalog only |
| `--agent pi` | Catalog, Pi project, entry | Catalog and entry |
| `--agent antigravity` | Catalog and bridge; no Claude settings, Pi project or root document write | Catalog and bridge only |
| `--agent codex` | `.codex/hooks.json` and the existing concatenated `AGENTS.md` behavior; retire only previously owned command bans | Concatenated `AGENTS.md` behavior only |

- A clean AC-01 fixture **must** have a shipped language server available on `PATH` and must produce `.pi/pi-lsp.json`. Also test the no-server case: preserve Pi's rule not to create an empty file that hides global routes. Never install an executable. Preserve owner routes and timeouts. Do not list a nonexistent file as written.
- Scope in this table is the project, not the pre-existing personal facilities. Every successful CLI init still handles the separate personal checkpoint at `$HOME/.pi/agent/extensions/lgtm-checkpoint.ts` and owned Jev Auto retirement as before. Use a distinct test HOME. Registration remains private. Existing `--accept-guesses`, migration-only, flag conflicts (including `--rules-only` with `--dry-run`), and global restrictions are unchanged.
- Preserve valid existing project policy, hooks and user settings. Warn about `AGENTS.override.md` where the entry is installed. Preserve bytes outside `<!-- lgtm-pi-guidance:start -->` and `<!-- lgtm-pi-guidance:end -->`. On init append once when neither marker exists, including after owner or concatenated Codex text. Replace a single ordered pair only. Reject orphaned, reversed or repeated markers. Never rewrite a whole owner document to deduplicate it.
- A valid foreign `.pi/extensions/lgtm.ts` stays byte-identical with a clear collision note; do not claim Pi is active. An ambiguous owned extension or unsafe required backup fails preflight. `.agents/rules.json` is not a custom Pi worker. Keep the existing bounded `.md` scan, uncertainty and opt-outs.
- The first default init over a Claude-only or Pi-only repository adds missing surfaces. Do not replace custom filenames. Back up different shipped files under `<filename>.<sha256>.bak` using the previous exact bytes and existing private permissions. Reuse identical backups, reject differing collisions. Preserve the existing current-template CRLF equivalence.
- Preflight every selected file, its in-root ancestors and discovered backups. Use the existing **256 KiB (262,144-byte)** bounded reads, including for JSON. No changes anywhere on a rejected input. Stage all changed project files before publishing any. Roll back earlier replacements on a commit failure and report any failed restoration. File rollback is not crash-proof multi-directory transactional storage. Personal checkpoint/retirement and registry persistence are separate existing effects: precheck them, perform them only after a successful install, and disclose any late failure accurately.

## Antigravity manifest contract

### Local, default and bare rules-only

```json
{
  "entries": [
    { "path": ".claude/rules", "exclude": ["standards.md"] },
    { "path": ".claude/rules/patterns" }
  ]
}
```

The exclusion applies to the **first entry only**, not the whole manifest. The compact root entry supplies the standards. This suppresses a distinct file path; resolved-path deduplication alone cannot equate two different documents.

### Local, explicit Antigravity on a fresh project

```json
{
  "entries": [
    { "path": ".claude/rules" },
    { "path": ".claude/rules/patterns" }
  ]
}
```

There is no managed root entry on this path. Do not exclude the only copy of the entry by default. If a valid equivalent LGTM block already exists, preserve it read-only and use the first contract. Do not infer equivalence from an arbitrary `AGENTS.md` filename. Never remove an owner's existing exclusion to force a rule on.

### Global, subject to runtime proof

Keep `$HOME/.claude/settings.json`, the home catalog, `$HOME/.codex/hooks.json`, `$HOME/.codex/AGENTS.md`, `$HOME/.pi/agent/AGENTS.md`, `$HOME/.pi/agent/settings.json` and `$HOME/.pi/agent/extensions/lgtm.ts` as today. For an example resolved home `/home/dev`, `$HOME/.gemini/config/rules.json` is:

```json
{
  "entries": [
    { "path": "/home/dev/.claude/rules", "exclude": ["standards.md"] },
    { "path": "/home/dev/.claude/rules/patterns" }
  ]
}
```

Substitute the real resolved absolute home, never a literal example, environment variable or tilde. This personal bridge supplies **path-scoped guidance only**. It does not inject a second always-on document into initialized projects. A global-only project has no LGTM always-on Antigravity entry from this bridge. Run project init to get that entry. Do not assume Pi or Codex home documents are Antigravity entry points. Test global alone and with the project configuration. If live evidence proves global manifests unsupported, do not ship an inert file. Record a superseding decision and document the limitation per #161. A login failure is not proof of no support.

### Safe merge in both locations

1. Missing file means an empty object for init only. An existing file must be a regular UTF-8 file within the cap and contain a JSON object. Reject a symlink at the file or an in-root ancestor. Empty/blank content is invalid. If present, `entries` and `inherits` are arrays of objects, each with a nonblank string `path`. Known filters `exclude` and `include_only` must be arrays of strings. Keep unknown fields and nested owner data. Reject nulls and wrong shapes for known fields, with the path and field/index, not the contents.
2. Compare only `entries` paths, not `inherits`. Match the two requested directories lexically, including harmless `./`, repeated separators and trailing separators and the corresponding absolute workspace spelling. Keep owner spelling/order. Do not traverse or load arbitrary locations, resolve links, collapse `..` across unknown directories or edit inherited manifests. Append missing entries in the order shown. Never add a second route around a restrictive owner filter. Do not delete pre-existing duplicates.
3. For each matching top directory in an exclusion scope, keep all existing filters and values. If an `include_only` already omits standards, leave it alone. Otherwise append `standards.md` to the entry's `exclude` once unless `standards` or `standards.md` is already excluded. Do not alter unrelated entries or apply a blanket exclusion. Preserve explicit owner references elsewhere; flag a directly conflicting custom route rather than claiming it cannot reintroduce guidance. Check filter precedence live. Owner customizations can limit discovery; do not silently override them.
4. If nothing changes, do not serialize or rewrite. On change, retain semantic fields and array order; JSON whitespace may change. Reject an output that would exceed the next read's cap. On refresh, never create a missing manifest, including under an older record. Only a new explicit init may restore it.

## Polyglot rule contract

The closed frontmatter object keeps required nonempty `description`, optional unique nonempty-string arrays `paths` and `headings`, and the existing nonempty `rules` array of validated records when supplied. Add optional `trigger` with values `always_on`, `glob`, `model_decision`, `manual`, and optional string `globs`. `trigger: glob` requires `globs`. If supplied it is one nonempty, single-line **decoded** string, with no `{` or `}`, no empty or whitespace-only comma-separated elements, and no list or null. Retain strict unknown-key rejection. Existing valid documents without the new keys still work. Acceptance of an enum value does not imply host support for every mode.

Example of the new fields on a scoped document, before `headings` or the terminal `rules` block:

```yaml
description: LGTM Rust engineering rules.
paths:
  - "**/*.rs"
trigger: glob
globs: >-
  **/*.rs
```

- Use YAML `>-` with two-space indentation. Break at comma-space boundaries only; the comma ends the preceding line. Fold into one space with no trailing newline. Keep physical lines at or below 400 characters. Quoted single-line string input remains valid. Do not emit `glob` as a key.
- `templates/claude-rules/CLAUDE.md` becomes `standards.md` with `trigger: always_on`, no `paths` or `globs`. Preserve `<!-- lgtm-entry-document: standards-v1 -->`, body-only exports, headings and the existing under-200-line entry body. Do not add always-on content to the 20,000-token aggregate budget.
- All 33 scoped files retain their exact `paths` lists, used by Claude, Pi and LGTM. For 32, expand each brace group in source order, preserving every alternative, and join with comma-space. For `state-and-concurrency.md` only, replace just the terminal 20-extension group in each of seven source patterns with `.*` **for Antigravity only**, then expand remaining groups. Expect 94 distinct patterns. This may also match `state/README.md`; the body limits application to code that owns state or coordinates work. `src/worker.rs` should match; `src/lib.rs` should not match this rule. Keep all seven native paths precise.
- R01 measured 1,880 exact state alternatives, 47,835 bytes folded, versus 16,117 bytes for the bounded candidate at width 100. Verify final bytes, not estimates. No include expansion, splitting, generated copies or additional enforcement source.

## Tracking, recovery and opt-out

Use the existing `$HOME/.local/state/lgtm/pi-installations/` version 1 records. Track the selected outputs, not the mere presence of owner files. A verified Pi session start and current-project refresh must retain a recorded combined selection. Legacy Claude-only, Pi-only, extension-only, Codex, rules-only and global installs remain readable. Do not opt old projects into a bridge by scanning directories. Refresh and both update paths use the same managed refresh behavior. Retain binary identity, root containment, scan bounds, stale-root handling and existing extension backup rules. Refresh an existing managed entry, but skip a missing file or wholly removed block. Never infer permission to create a bridge from an empty guidance list. Refresh may repair a missing required directory entry **inside** an existing tracked manifest, not reverse an owner's filters. Running init again is the opt-in path.

## Verification and release evidence

**All checks below are pending implementation.** Use disposable Git repositories and a separate isolated HOME. Record revision, host/tool version, command or user action, exit status, observed paths and sanitized evidence. Keep credentials, raw sessions and generated evidence out of Git.

| ID | Coverage | Observable pass condition |
|---|---|---|
| AC-01 | US1 · FR-001, FR-002 · offline | `tests/init.rs`: clean bare init, with a routable server, produces every full-default path above including `.pi/pi-lsp.json`, exactly 34 rule files and both bridge entries. No `.pi/rules/`, `.agents/rules/` or `.codex/` output. |
| AC-02 | US1 · FR-003, FR-004 · offline | Valid owner JSON survives two passes, including filters and inherits. Invalid JSON, non-object, wrong types, malformed elements, oversized or linked files/ancestors fail nonzero. Compare complete before/after project and HOME snapshots: zero writes. Test the exact cap and over-cap. |
| AC-03 | US1 · FR-001, FR-005 · offline | Repeat produces zero changed files or duplicates. Preserve a foreign Pi extension with a note and complete other targets. Check override, worker, settings and backup behavior. |
| AC-04 | US2 · FR-006, FR-007 · offline | Compile validation and frontmatter tests pass. All 34 emitted files validate; unknown keys, invalid triggers, braces and bad scalars fail. Check all byte lengths, pattern equivalence, 94 state globs, markers and stripped bodies. |
| AC-05 | US2 · FR-007, FR-008 · **live only** | In clean sessions opening a Rust file loads `rust.md` and `patterns/rust.md`: Claude Code shows body only, Pi with `@the-forge-flow/pi-rules` shows no parse or deprecated-`globs` warning, and Antigravity shows both directory origins, one entry and untruncated matching state guidance. Compare nonmatches, TypeScript/Python and exclusion on/off controls. |
| AC-06 | US3 · FR-009, FR-010 · offline | Assert every row of the project table, full and guidance-only, including explicit Claude isolation, unchanged Codex behavior, and explicit Antigravity without project settings/hooks. |
| AC-07 | US3 · FR-011 · offline | Compare preview lists with actual changed paths on matching fixtures, including global, explicit modes, backups, no-ops and collisions. Repository and isolated HOME are byte-for-byte unchanged after preview. |
| AC-08 | US4 · FR-012 · **offline and live** | Global install safely merges both absolute entries and preserves all previous home outputs. No repository initialization. Separately prove personal discovery and both glob sources in Antigravity without a workspace bridge; also check combined entry count. Record a proven limitation separately, not as a pass. |
| AC-09 | US4 · FR-013 · offline | Combined, legacy v1, current-project, global, explicit and rules-only refresh/update preserve scope and backups, pass digests, and respect deleted bridge/entry opt-outs on repeated runs. |
| AC-10 | US1–US4 · offline | `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test`, `cargo build`, `cargo run -- compile --validate` all exit 0 without warnings. |

**Success criteria**

- **SC-001:** One command, zero manual file edits, working native wiring across all three harnesses (AC-01, AC-05).
- **SC-002:** Exactly one installed 34-file catalog; zero copied rule bodies under `.pi/` or `.agents/` (AC-01, AC-06).
- **SC-003:** All 34 validate, all Antigravity globs are brace-free and every file is strictly under 24,000 bytes (AC-04).
- **SC-004:** Repeat init changes zero files; malformed and symlinked inputs leave zero partial writes (AC-02, AC-03, AC-07, AC-08).
- **SC-005:** Record offline results and fresh live Claude Code, Pi and Antigravity evidence before issue closure (AC-01 through AC-10). An offline fixture, model assertion or login error is not live proof.

## Evidence, clarifications and exclusions

Baseline review: `AGENTS.md`, ADR-0013 (embedded policy and historical Claude 2.1.220 measurement), ADR-0017 (observer-only hooks and explicit checks), `doc/adapters/claude.md` and `doc/adapters/pi.md`. R01 measured candidate sizes and ran Pi rules package 0.1.0 discovery and matching, not an interactive Pi session or the final folded catalog. `agy` 1.6.7 stopped at authentication. Google [Rules](https://antigravity.google/docs/rules) and [Customization discovery](https://antigravity.google/docs/customization-discovery) describe manifests, fields and one-level scanning, not proof of the installed runtime. No fresh Claude session was observed. D-001 through D-008 settle selection, encoding, state scope, merge, global scope, tracking, digests and test migration. D-009 separates implementation approval from acceptance.

**Excluded:** Antigravity lifecycle hooks, `.agents/hooks.json`, `lgtm hook --adapter antigravity`, new vetoes or permission changes, moving the catalog, copying it to `.pi/rules/` or `.agents/rules/`, symlinking `.agents/rules`, default project `.codex/`, reading installed guidance for enforcement, a new policy source, unrelated refactors, merge, release tagging, deployment or installation into an owner's live environment. Only the authorized coordinator may present one review PR to `main` or report the publication blocker with a ready title/body.

## Built-in requirements checklist — document quality only

- [x] Outcome, user benefit, priorities, independent paths and failure cases are stated for US1–US4; each maps to observable checks.
- [x] FR-001 through FR-013, AC-01 through AC-10 and SC-001 through SC-005 match the issue and brief. Product scope, exclusions, ownership and recovery boundaries are explicit.
- [x] Contracts include actual paths, shape, trigger conditions, thresholds, opt-outs, invalid inputs, compatibility and negative controls. Alternatives and reversal tests are recorded in the decision log.
- [x] The existing loader, transaction, observer, registry and Pi limitations are distinguished from requested behavior. No unresolved product placeholders or unobserved runtime claims.
- [x] Offline evidence and live acceptance have separate criteria and dependencies. Checked boxes here certify specification review only; they do not certify implementation, review convergence or runtime support.
