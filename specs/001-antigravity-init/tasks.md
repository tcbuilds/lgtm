# Implementation tasks: #161 — unified project init and Antigravity guidance

**Base:** `cfa56f0a7d3b58524f7500ec84976def64cc4335` (`v0.17.0`) · **Branch:** `feat/antigravity-init` · **Initial state:** 0 of 13 tasks verified. These are instructions for later work, not test results. Read `spec.md`, `plan.md` and the append-only `decisions.md` at the parent's verified planning commit.

## Execution rules

- The Antigravity parent owns the Run, gates, integration, tracking, commits, authorized publication and cleanup. No worker commits, pushes, nested delegation, Goal changes, live installs, credential handling, trust grants or shared tracking edits. No merge, tag or deployment. Preserve unrelated work. Use only this machine via local Orca.
- **Claude Opus 5.6 Low** means native interactive Claude Code Max `claude-opus-5-6` Low for all behavior, logic, tests and repairs. **Terra Medium** means `openai/gpt-6.1-terra:medium` for the one mechanical ledger edit only. Stop a mechanical assignment that needs judgment. No silent substitution. Parent verifies identity, actual effort, named session, two-way wake and release, exact checkout/ref, clean status and a matching CodeGraph index before discovery in each isolated workspace. Start with CodeGraph. Reconcile ownership, pending mail, slots, jobs, Run and private scorecard on every wake.
- Freeze each phase's starting SHA and acceptance criteria. One writer per isolated workspace. Maximum **4 writers**, **10 total concurrent children**, including paused/unconfirmed children, research, host and reviewers. Use only ready tasks. The listed path sets are exclusive within each wave. A later wave may reuse a path only after the prior owner has settled and the parent has verified and integrated it. No directory grants. Task boundaries do not authorize a new dependency, generated fixture, extra test file or new unit suite.
- Use finite timeouts and background completion notifications, not polling. Commands below run from the task checkout. Use a disk-backed per-workspace build location. Use test-owned HOME for CLI children; do not mutate a shared process environment. Run configured diagnostics immediately after edits. Report actual command, nonzero results, test counts, output gaps, diff and scope. No empty filtered test run counts as evidence. Parent inspects the complete diff, reruns affected checks and integrates only verified paths. Check the required Git identity before any parent commit. Never mark a task complete on a worker receipt alone.
- `[P]` indicates a disjoint lane **within the same wave**, not permission to bypass a dependency. Stage names and gate labels below are not additional task IDs. A failed gate stops advancement. Every review round uses the complete integrated phase diff, not individual lanes.

## Phase 1 — A validated, byte-bounded catalog

**Outcome:** All 34 existing files work as one polyglot catalog without changing policy, native paths, body exports, backups or the physical line limit. No CLI default switch in this phase.

### Wave 1A — Accept the metadata

- [x] **T001 [US2]** · **Claude Opus 5.6 Low** · Depends: verified planning commit · **FR-006, FR-007 → AC-04**
  - **Writable only:** `src/policy/frontmatter.rs`, `policy/rule.schema.json`, `src/policy/frontmatter_tests.rs`.
  - Extend the closed schema and YAML/JSON handling per D-002. Accept the four triggers, optional strings, and strict folded `globs: >-`. Reject blank arms, braces, missing glob data, invalid types, malformed folds and unknown keys. Keep `rules:` last. Adjust only the existing `RuleFrontmatter` test literal for the optional fields. Keep the validator and enforcement source unchanged.
  - **Check:** `timeout 600 cargo test --lib policy::frontmatter` and `timeout 300 cargo run -- compile --validate`. Existing catalog still validates before migration. Negative and new-catalog integration evidence follows in T004.

### Wave 1B — Translate the shipped metadata

- [x] **T002 [US2]** · **Claude Opus 5.6 Low** · Depends: T001 · **FR-006, FR-007, FR-008 → AC-04, AC-05**
  - **Writable only:** the following 34 exact source files. This is one behavior assignment: path selection and its bounded state exception. No edits to installed rules, tracked scripts or rule bodies.

```text
templates/claude-rules/CLAUDE.md
templates/claude-rules/rules/android-ui.md
templates/claude-rules/rules/anti-slop.md
templates/claude-rules/rules/c-cpp.md
templates/claude-rules/rules/code-organization.md
templates/claude-rules/rules/config.md
templates/claude-rules/rules/csharp.md
templates/claude-rules/rules/error-handling.md
templates/claude-rules/rules/go.md
templates/claude-rules/rules/infrastructure.md
templates/claude-rules/rules/ios-ui.md
templates/claude-rules/rules/jvm.md
templates/claude-rules/rules/mobile-ui.md
templates/claude-rules/rules/naming.md
templates/claude-rules/rules/observability.md
templates/claude-rules/rules/performance.md
templates/claude-rules/rules/python.md
templates/claude-rules/rules/react.md
templates/claude-rules/rules/rust.md
templates/claude-rules/rules/security.md
templates/claude-rules/rules/shell.md
templates/claude-rules/rules/sql.md
templates/claude-rules/rules/state-and-concurrency.md
templates/claude-rules/rules/testing.md
templates/claude-rules/rules/typescript.md
templates/claude-rules/rules/web-ui.md
templates/claude-rules/rules/patterns/core.md
templates/claude-rules/rules/patterns/go.md
templates/claude-rules/rules/patterns/python.md
templates/claude-rules/rules/patterns/react.md
templates/claude-rules/rules/patterns/rust.md
templates/claude-rules/rules/patterns/sql.md
templates/claude-rules/rules/patterns/testing.md
templates/claude-rules/rules/patterns/typescript.md
```

  - Entry always on; other 33 use source-order brace-free folded scalar strings. Use only the seven terminal-extension simplifications for 94 state globs (D-003). Compare the diff against the base: descriptions, `paths`, headings, bodies, policy records and marker bytes unchanged. No file at or above 24,000 bytes. Keep lines ≤400 characters.
  - **Check:** `timeout 300 cargo run -- compile --validate`, `timeout 600 cargo test --test rule_files --test state_concurrency_guidance`, `timeout 120 git diff --check`. Supply the exact path-to-raw-SHA-256 mapping for T003. The ledger still needs T003; do not present T002 alone as a passing phase or release it outside integration.

### Wave 1C — Pin exact bytes and prove scope

- [x] **T003 [P] [US2, US4]** · **Terra Medium** · Depends: T002 verified bytes and parent-checked path/hash list · **FR-007, FR-013 → AC-04, AC-09**
  - **Writable only:** `src/init/template_digests.rs`.
  - Substitute exactly the 34 verified hashes in `CURRENT_TEMPLATE_DIGESTS` by destination path, including `standards.md`. No reorder, release relabel, legacy changes or generated `AGENTS.md` digest change. If the generated document differs, stop and return the evidence to T002. Never adjust expectations to cover a changed body.
  - **Check:** `timeout 600 cargo test --lib init::rules::tests` and `timeout 120 git diff --check`.
- [x] **T004 [P] [US2]** · **Claude Opus 5.6 Low** · Depends: T001, T002 · **FR-006, FR-007, FR-008 → AC-04, AC-05**
  - **Writable only:** `tests/rule_files.rs`.
  - Exercise both frontmatter forms via the public loader. Cover absent optional fields, four enum values, required glob data, single and folded strings, CRLF, bad indentation, wrong types, blank elements, both braces and unknown fields. Audit all 34 embedded sources, the sole entry, all pattern paths, line limits, byte cap, source-order expansion and the exact state exception. Bound the test's expansion to the finite expected alternatives. Preserve old assertions. Do not generate fixtures or another catalog.
  - **Check:** `timeout 600 cargo test --test rule_files --test rule_scope --test path_injection --test state_concurrency_guidance` and `timeout 300 cargo run -- compile --validate`.

### Phase 1 gate — parent, before phase 2

Integrate T001–T004. Verify exact bodies and counts from the full diff. Run `timeout 180 cargo fmt --check`, `timeout 900 cargo clippy --all-targets --all-features -- -D warnings`, `timeout 900 cargo test --lib`, `timeout 900 cargo test --test rule_files --test rule_scope --test init_rule_install --test path_injection --test state_concurrency_guidance`, `timeout 600 cargo build` and `timeout 300 cargo run -- compile --validate`. Check zero warnings. Reconcile D-002, D-003 and D-007. Run the **phase-boundary `pi-review` gate** below on the entire phase. Record the passing review and verified baseline for phase 2. Live AC-05 is not satisfied by this phase.

## Phase 2 — Install, refresh and verify all selected surfaces

**Outcome:** One default project transaction, explicit modes, global bridge, honest previews, v1 refresh/update, documentation and recorded native host acceptance. Do not activate hooks for Antigravity or change Codex policy behavior.

### Wave 2A — One write plan for preview and apply

- [x] **T005 [US1, US3, US4]** · **Claude Opus 5.6 Low** · Depends: phase 1 gate · **FR-001, FR-004, FR-005, FR-009, FR-011, FR-012 → AC-01, AC-02, AC-03, AC-06, AC-07, AC-08**
  - **Writable only:** `src/init/runner.rs`, `src/init/rules.rs`, `src/init/global.rs`.
  - Unify actual project planning with preview before adding targets. Replace individual publication loops in full, guidance-only and global installs with the existing rollback-capable batch via shared planned writes. Preserve file modes, private backups, preflight-before-creation, guess handling, collision, migration and maintenance boundaries. Report only changes including guidance and backups. No behavior changes to unselected agents. Do not add a new filesystem abstraction.
  - **Check:** `timeout 900 cargo test --test init --test init_rule_install --test init_pi --test init_global --test checkpoint --test jev_auto_install` and `timeout 600 cargo test --lib init::managed_refresh`. Confirm rollback cases actually ran.

### Wave 2B — Manifest merge and global integration

- [x] **T006 [US1, US3, US4]** · **Claude Opus 5.6 Low** · Depends: T005 · **FR-002, FR-003, FR-004, FR-008, FR-011, FR-012, FR-013 → AC-02, AC-07, AC-08, AC-09**
  - **Writable only:** `src/init/antigravity.rs` (new), `src/init/mod.rs`, `src/init/global.rs`, `src/init/pi_installations.rs`, `src/init/managed_refresh.rs`.
  - Implement the shared validated merger, existing typed errors, lexical identity and additive filters. Wire personal scope first using resolved absolute HOME, per-entry standards exclusion, global preflight, private output, accurate preview and global enrollment on real init only. Preserve that enrollment on Pi registration and global refresh. Skip missing or untracked manifests. Keep legacy global Pi migration separate. Add workspace scope variants with their first caller in T008; no unused placeholders. Live discovery remains a gate, not a feature flag.
  - **Check:** `timeout 900 cargo test --test init_global --test managed_upgrade --test pi_upgrade --test installation_registry`, `timeout 300 env HOME="${PROBE_HOME:?}" CARGO_HOME="${CARGO_HOME:?}" RUSTUP_HOME="${RUSTUP_HOME:?}" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:?}" cargo run -- init -g --dry-run` **only with `PROBE_HOME` set to the isolated HOME described below**, and `timeout 120 git diff --check`. Confirm no preview write. T007 supplies new behavioral assertions.

### Wave 2C — Global evidence and project selection

- [x] **T007 [P] [US4]** · **Claude Opus 5.6 Low** · Depends: T006 · **FR-003, FR-004, FR-008, FR-011, FR-012 → AC-02, AC-07, AC-08**
  - **Writable only:** `tests/init_global.rs`.
  - Add isolated HOME plus separate cwd tests for the two exact absolute destinations, no tilde, entry exclusion, existing owner fields and filters, global collision, idempotency, aliases, preview-to-write parity, failure snapshots including HOME and no repository changes. Exercise malformed, oversize, wrong type, symlinked target and ancestor. Keep global flag and no-HOME checks.
  - **Check:** `timeout 600 cargo test --test init_global --test checkpoint`.
- [x] **T008 [P] [US1, US3]** · **Claude Opus 5.6 Low** · Depends: T005, T006 · **FR-001–FR-005, FR-008–FR-011, FR-013 → AC-01, AC-02, AC-03, AC-05, AC-06, AC-07, AC-09**
  - **Writable only:** `src/main.rs`, `src/init/mod.rs`, `src/init/runner.rs`, `src/init/rules.rs`, `src/init/antigravity.rs`, `src/init/pi_installations.rs`.
  - Add the selector and public compatibility mapping from D-001, workspace scope cases and D-004 merge. Integrate full and guidance-only plans, real dry-run labels, separate root/bridge counts and help. Add one prechecked registration per selected project per D-006, including the collision case; keep legacy wrappers, hooks, `--migrate-config` and flag conflicts. Reuse Pi planning and LSP conditions. Preflight backups, markers, input shapes and output limits; do not preflight unrelated harness settings. Keep reporting accurate for owner exclusions and override precedence.
  - **Check:** `timeout 600 cargo build`, `timeout 300 cargo run -- init --help`, `timeout 900 cargo test --test init --test init_rule_install --test init_pi --test checkpoint --test jev_auto_install`. Compare current versus explicit flags. Do not weaken existing tests to hide differences; any changed assertions go to T009 or T010 with the failing evidence.

### Wave 2D — Default regression coverage and refresh routing

- [x] **T009 [P] [US1, US3]** · **Claude Opus 5.6 Low** · Depends: T008 · **FR-001–FR-005, FR-008–FR-011 → AC-01, AC-02, AC-03, AC-06, AC-07**
  - **Writable only:** `tests/init.rs`.
  - Keep the bare helper bare. Add a literal no-flag fresh Git case with a test-owned routed server on PATH, 34 files/eight patterns, no duplicate trees and all default outputs. Cover no server, preview, byte-stable second run, exact v1 record count, alternate explicit Claude helper for named Claude cases, single-agent isolation, no Codex project default, prior Claude/Pi installs, foreign extension, owner guidance including pre-existing Codex text, override and worker safeguards. Test valid owner merges, aliases, restrictive filters, inherited entries, dedup and explicit Antigravity → default transition. Table-drive invalid selected inputs, including blank, malformed, wrong root/arrays/entries/filters, non-UTF-8, exactly 262,144 bytes, overflow before/after merge, non-regular file, symlinked files/parents, malformed markers and unsafe backup. Compare full snapshots of project and separate HOME and check named nonzero errors.
  - **Check:** `timeout 900 cargo test --test init --test init_pi`.
- [x] **T010 [P] [US2, US3]** · **Claude Opus 5.6 Low** · Depends: T008 · **FR-005, FR-007, FR-008, FR-009, FR-010, FR-011 → AC-03, AC-04, AC-06, AC-07**
  - **Writable only:** `tests/init_rule_install.rs`, `tests/checkpoint.rs`.
  - Compare all installed rule bytes to the embedded catalog and strict size limit. Verify counts 34 fresh, 0 unchanged-plan, 1 edited with backup; entry/bridge are distinct labels. Cover bare guidance-only and all four explicit guidance-only variants. Verify no project config, ignore change, settings or extensions, the unchanged personal checkpoint policy including explicit Antigravity, and no mutations on preview or failure. Keep symlink and non-file regressions.
  - **Check:** `timeout 600 cargo test --test init_rule_install --test checkpoint --test jev_auto_install`.
- [x] **T011 [P] [US4]** · **Claude Opus 5.6 Low** · Depends: T006, T008 · **FR-003–FR-005, FR-008, FR-013 → AC-02, AC-03, AC-09**
  - **Writable only:** `src/init/pi_installations.rs`, `src/init/managed_refresh.rs`, `src/init/current_project.rs`, `src/init/rules.rs`.
  - Complete D-006 selection recovery and identity validation based on stable v1 target/agent and known guidance. Preserve combined enrollment on verified session start, narrower registration and current-project fast path. Validate existing records before use. Separate collision/Claude settings eligibility from Pi ownership. Untracked Pi adoption must not enroll a bridge. Refresh only existing tracked manifests in the same managed batch, preserving owner filters, marker opt-outs, deleted rules, current-project-only settings creation, independent legacy records, binary/root checks and existing limits. No scan or updater rewrite.
  - **Check:** `timeout 900 cargo test --test current_refresh --test managed_upgrade --test installation_registry --test pi_upgrade --test state_concurrency_guidance` and `timeout 600 cargo test --lib init::managed_refresh`.

### Wave 2E — Lifecycle evidence and documentation

- [ ] **T012 [P] [US4]** · **Claude Opus 5.6 Low** · Depends: T007, T009, T010, T011 · **FR-003, FR-004, FR-005, FR-008, FR-012, FR-013 → AC-02, AC-03, AC-08, AC-09**
  - **Writable only:** `tests/managed_upgrade.rs`, `tests/current_refresh.rs`.
  - Cover new full/default, rules-only, explicit Antigravity, global, collision and pre-change v1 Claude/Pi/extension-only registrations. Include overlapping old registrations, same-root current/nested versus outside refresh, verified registration retention and untracked Pi adoption with a foreign manifest. Test missing entry inside an existing bridge versus deleted bridge, deleted root file, both markers removed, orphan marker, invalid/symlinked tracked manifest, owner backups, disabled events, repeated refresh, and `update_current`. Include a v0.17.0 template upgrade: remove only the newly added trigger/globs block from an embedded source in memory, confirm the prior bytes against the base during review and assert their exact private backup. Check unchanged project policy and zero managed-batch writes on invalid input. Keep all previous tests.
  - **Check:** `timeout 900 cargo test --test managed_upgrade --test current_refresh --test pi_upgrade --test installation_registry --test state_concurrency_guidance`.
- [x] **T013 [P] [US1–US4]** · **Claude Opus 5.6 Low** · Depends: T007, T009, T010, T011 · **FR-001–FR-013 → AC-01–AC-10**
  - **Writable only:** `README.md`, `templates/claude-rules/README.md`, `doc/adapters/claude.md`, `doc/adapters/pi.md`, `doc/adapters/antigravity.md` (new).
  - Document one-command setup, explicit choices and all guidance-only scopes, `-g`, preview, output paths, PATH-dependent LSP file, project versus personal effects, observer-only boundary, single catalog, brace expansion and state false positives, owner filters and exclusions, personal scope limitation, refresh opt-outs, backups, rollback and reload. Explain that installed edits do not change binary policy. Include the reproducible live checks below with actual status; no unverified discovery claims. No hooks or invented URLs. This is behavioral documentation, not mechanical transcription.
  - **Check:** `timeout 300 cargo run -- init --help`, `timeout 600 cargo test --test rule_files --test init_global --test init_rule_install`, `timeout 120 git diff --check`. Compare the printed choices and examples against all five rows of the specification and run Markdown diagnostics.

### Phase 2 gate — combined offline and live acceptance

The parent verifies T005–T013 at the integrated SHA. Preserve a revision-bound record of each result. A test failure or unavailable harness is not a pass. Run these checks from a fresh disk-backed temporary HOME with the real `CARGO_HOME` and `RUSTUP_HOME` set explicitly, an isolated `CARGO_TARGET_DIR`, and no copied credentials. Use the same isolation for T006's preview. Take HOME snapshots before and after that preview; keep build output outside the snapshot. Confirm no outer HOME installation records leak from the suite.

```sh
timeout 180 cargo fmt --check
timeout 1200 cargo clippy --all-targets --all-features -- -D warnings
timeout 2400 cargo test
timeout 900 cargo build
timeout 300 cargo run -- compile --validate
timeout 300 cargo run -- init --help
timeout 120 git diff --check
```

Record output, exit 0, actual test coverage and zero warnings for AC-10. Run final Spec Kit convergence when installed or required. Keep at most two final spec-correction waves across rounds, never weakening requirements. Run **phase-boundary `pi-review`** on the full phase, respecting the convergence policy below. The following live checks are separate owner-authorized acceptance work supervised by the parent, not automatic CI or permission for a writer to sign in or grant trust.

1. **AC-05, project.** In an isolated clean Git repo with a distinct safe HOME and a shipped LSP command, run the built `lgtm init` once. Record file inventory, trigger metadata, versions and actual host session evidence. Open `src/lib.rs`, `src/app.ts` and `src/app.py` in fresh Claude Code and Pi sessions. Check the rule and pattern origins for each language. Require body-only Claude output, no parse errors and no deprecated-`globs` warning from Pi's `@the-forge-flow/pi-rules`. Distinguish native package results from extension-injected guidance. Use a neutral nonmatching path as a control for each language.
2. **AC-05, Antigravity.** With the same installed bytes, obtain native discovery or prompt/tool evidence for both workspace directories, matching Rust rule and pattern, and one root standards entry. Compare a clean explicit Antigravity install, where standards comes from the catalog. In disposable copies vary only the patterns entry and the top-directory exclusion as controls. Check `include_only` plus exclusion precedence. Probe `src/worker.rs`, a nested `state/` code file and `src/lib.rs` separately. Confirm the last state-body heading is present on a match, no truncation, no state rule on the neutral control and no raw YAML. Record actual behavior for the broader extension example. Use fresh sessions to avoid persistent dedup hiding a miss. Never infer discovery from the model's assurance.
3. **AC-08, Antigravity.** In an authorized isolated personal profile run the built `lgtm init -g`; start from another clean project without a workspace bridge. Record effective rules from both absolute personal directories and a negative control without the manifest. Then check a default project in that profile for a single always-on entry. If global discovery is proven unsupported, return evidence for a superseding decision: no inert file, no false AC-08 pass, accurate limitation. If authentication is unavailable, report the exact blocked probe. Do not copy credentials, alter an owner profile, grant consent or substitute documentation for a live run.
4. **SC-005.** Store sanitized action, binary SHA, environment, tool/package versions, origins, expected versus actual results, warnings and controls outside Git. Verify final bytes after any repair. If a probe changes the design or implementation, reopen the affected phase with its original round count.

## Required `pi-review` gate at both phase boundaries

The Antigravity parent owns each gate and the round ledger. Reread the original issue and brief, exclusions, approved scope, checks and decisions. Freeze the integration checkout. Reserve one bounded read-only Pi host (`openai/gpt-6.2-sol:medium`) and three independent reviewer slots together. The host executes the installed `pi-review` skill once per requested round, including its preflight, complete shared packet, scorecard, triage and timeout policy. The existing matrix is Terra 6.1 xhigh, Sol 6.2 medium and Astra 6.3 medium; verify routes at launch. No substitute reviewers. Each reviewer receives the **whole** integrated diff from the recorded phase baseline, including relevant uncommitted/new files. No task, wave or lane reviews.

Record actual coverage and failures. Parent validates findings against the spec and source, groups fixes by invariant and sends only confirmed in-scope repairs through Claude Opus 5.6 Low. Rerun affected checks and repeat the complete phase gate after material repairs. Count the initial round; stop at the first passing gate. The run and skill ceiling is ten rounds per phase; apply any tighter binding ceiling, including the three-round Pi instruction where applicable. No reset on resume. A missing required review, unresolved blocker/major, failed required check or exhausted round budget blocks completion. Do not equate timeouts with approvals.

## Traceability and handoff

| Acceptance | Task evidence | Additional gate |
|---|---|---|
| AC-01, AC-03 | T005, T008, T009, T010, T011 | Full project snapshot and repeat; SC-001, SC-002, SC-004 |
| AC-02 | T005–T009, T011, T012 | Invalid input and rollback controls; SC-004 |
| AC-04 | T001–T004, T010 | Compile, catalog and digest evidence; SC-003 |
| AC-05 | T002, T004, T008, T013 | Live checks 1–2; SC-001, SC-005 |
| AC-06, AC-07 | T005–T010 | All modes, global scope and zero preview mutations; SC-002, SC-004 |
| AC-08 | T006, T007, T012, T013 | Live check 3; SC-005 |
| AC-09 | T003, T006, T008, T011, T012 | Legacy and new records, both update paths, opt-outs |
| AC-10 | T001–T013 | Full combined commands and phase gates; SC-005 |

Before handoff, the parent verifies the actual integrated diff, original requirements, both gates, ledger, worker settlement, confirmed cleanup of only this Run's safely handed-off child worktrees, final Git state and scorecard coverage. Present one authorized review PR against `main` only after verifying its head, base and actual CI status. Otherwise supply the ready title/body and blocker. No merge, tag, deployment, issue closure on missing live proof or invented success.
