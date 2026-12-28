# Changelog

User-visible changes to LGTM, newest first. Links open the detailed release
notes, including verification, limits, upgrade steps, and rollback guidance.
Dates below are GitHub publication dates, in UTC. This index starts at v0.1.2;
earlier tags are not reconstructed here.

## Unreleased

Add changes here under **Features**, **Improvements**, **Bug fixes**,
**Security**, or **Breaking changes**, as needed. Include migration steps for
changes that require user action. Do not list planned work as a shipped feature.
At release time, move these entries into a dated version section and link its
notes in `doc/releases/`.

## [v0.17.0](doc/releases/v0.17.0.md) — 2026-12-28

### Breaking changes

- This release provides a binary for x86_64 Linux only. It has no macOS archive.
- The automatic JEV Auto router and its gates helper are retired and no longer
  ship, so LGTM no longer makes a classifier request before each model step.
  `lgtm init`, `lgtm refresh`, and `lgtm update` back up to
  `~/.local/state/lgtm/jev-auto/retired/` and remove the copies LGTM shipped in
  v0.14.0 to v0.16.0. Run `/reload` in open Pi sessions. Edited, linked, or
  unproven copies are kept and reported; move them out of the extensions
  directory to stop their requests. Preview with `lgtm init --dry-run`. The
  manual `lgtm_jev_*` tools are unchanged. See
  [JEV Auto retirement](doc/jev-auto.md), including errors and how to go back.
- Secret-scan allowlist paths in `.gitleaks.toml` and entries in
  `.gitleaksignore` now match paths relative to the repository root. Migration:
  change absolute-path entries to root-relative ones. Patterns that depend on a
  leading directory separator, such as `/state/`, no longer match a top-level
  directory.
- `lgtm policy export` publishes by atomic rename. Some network and FUSE file
  systems do not support it, and export now refuses there.
- Secret scans now ignore `GITLEAKS_CONFIG` and `GITLEAKS_CONFIG_TOML`. Custom
  rules and allowlists supplied through them stop applying with no warning:
  secrets that only those rules detect pass, and findings those allowlists hid
  now fail, until you move the config to the repository's `.gitleaks.toml`. An
  allowlist-only config also needs `[extend]` with `useDefault = true`.

### Improvements

- `lgtm refresh` now handles the Pi installation of the current project, even
  when it has no installation record. It creates an absent `.pi/settings.json`
  there, and an absent `.pi/pi-lsp.json` once a shipped language server is
  installed, lists each managed file, and says why a project is
  not adopted. To upgrade a repository, run `lgtm update`, then `lgtm refresh`
  inside it, then `/reload`. A failed batch of managed writes is now rolled
  back, and a failure in the current project does not stop other
  installations from being refreshed. See [upgrade an existing
  repository](doc/adapters/pi.md#user-guide-upgrade-an-existing-repository).
- An explicit full check (`lgtm check`) now runs markdownlint-cli over the
  repository's Markdown and reports findings as warnings. A missing tool or an
  incomplete run is reported as `unverified`. Install it with
  `npm install -g markdownlint-cli`.
- Project Pi setup and refresh now route `.md` and `.markdown` files to the
  Marksman language server, so `lsp_diagnostics` reports broken Markdown links.
  LGTM does not install it. An existing `marksman` entry, or another route for
  those extensions, is left as it is. See [installation and
  rollback](doc/adapters/pi.md#installation-and-rollback).
- Project Pi setup and refresh now add a shipped language server only when its
  command is on `PATH`, so an uninstalled server no longer makes the whole
  `lsp_diagnostics` call fail. With none installed, `.pi/pi-lsp.json` is not
  created and pi-lsp's own defaults apply. After installing a server, run
  `lgtm refresh` inside the project. Existing entries are never changed or
  removed, so remove a route by hand if its command will stay missing; because
  the file is usually committed, teammates need the same servers.
- `lgtm doctor` reports whether `rg`, `fd`, `codegraph`, `marksman`,
  `markdownlint`, `pwsh` (when enabled), and each configured language server
  can be found. Run from a Pi session's bash tool, it now lists which tools
  that session can use and which ones its last background worker lacks. This
  needs a refreshed extension (`lgtm refresh`, then `/reload`). Without that
  evidence, or when it is stale, doctor says `UNVERIFIED`. Only tool names and
  states are recorded, in Pi's session file. See [tool health in
  `lgtm doctor`](doc/adapters/pi.md#tool-health-in-lgtm-doctor).
- The LGTM Pi extension now shows heuristic notices itself, each distinct set
  once per session, and records review notices as `lgtm-heuristic-notices`
  entries. They still cannot block a tool.
- Project Pi setup and refresh now declare `pi-intercom` and
  `pi-execution-time`, unpinned. Project and global setup add `+grep`, `+find`,
  and `+ls` beside `+codemode`; a custom tool list still gets only `+codemode`.
  See [package updates and default
  tools](doc/adapters/pi.md#user-guide-package-updates) for what each package
  does and how to opt out.
- Project Pi setup and refresh set the `pi-subagents` `worker` role to `inherit`:
  it gets what `defaultTools` selects, and a background worker also loads your
  extensions. LGTM adds this only when nothing you configured is affected.
  Read-only roles keep their limits. See [subagent worker
  tools](doc/adapters/pi.md#user-guide-subagent-worker-tools) to opt out.
- Project Pi setup and refresh no longer declare a default package that your
  global Pi settings pin to a version or filter.

### Security

- `lgtm policy add`, `policy docs`, and `policy export` stage output in a new
  private directory and publish it by atomic rename. They no longer write
  through or clear files or links planted at predictable staging names.
- A secret scan no longer drops findings when gitleaks fails or times out on
  another touched file, and the failed result says that its list may be
  incomplete. Scanning goes on to later files while time allows: failed attempts
  share a 45-second limit, and the result says when files were skipped because
  it ran out. After a file scan times out, each later file gets at most
  5 seconds, so a slow healthy file may be reported as unscanned.
- A repository `.gitleaks.toml` that loads no detection rules, typically one
  with only an `[allowlist]`, no longer records `no-committed-secrets` as
  passed. Gitleaks found nothing with such a file and exited 0. Files in the
  repository are now left unscanned and the check is `unverified`; findings in
  files outside it are still reported. `lgtm doctor` warns about the file. If
  your config is like this, add `[extend]` with `useDefault = true` to
  `.gitleaks.toml`, then scan the repository and its history again: earlier
  passes under that config do not show that no secrets were committed.
- Secret scans now ignore the `GITLEAKS_CONFIG` and `GITLEAKS_CONFIG_TOML`
  environment variables. With no repository config, or in earlier releases when
  LGTM ran from a subdirectory, an inherited config with no detection rules made
  gitleaks find nothing, and `no-committed-secrets` was recorded as passed. See
  Breaking changes above for migration.

### Bug fixes

- Pi no longer marks a working post-edit check as unverified for a tracked
  Markdown edit, a source edit without a test, a second edit in the same
  session, a shell call that only deletes files, an edit in a repository with no
  commit, or an edit after another session replaced the baseline.
- Pi findings that used to reach only stderr now arrive as tool-result text with
  the rule and path, so they no longer look like a failed hook.
- After a single edit, the unrelated-change rule is recorded as skipped when
  other changes are present or another session's baseline is found. A missing
  or malformed baseline, or a Git failure, stays unverified.
- The `AGENTS.md` block that `lgtm init --agent pi` generates now passes
  markdownlint with its default rules. Upgrades keep text outside the block.
- A fresh Pi session no longer warns "LGTM Pi hook is unverified (nonzero)".
  Pi creates the session file only with the first conversation, so the
  extension now attests at the first tool event or settled run that finds it.
  Until then `lgtm doctor` still reports unverified. A hook failure recorded
  before then leaves the session unverified. Run `lgtm refresh`, then `/reload`
  Pi.
- A second Pi session or subagent in the same project no longer makes the first
  one warn at every settled run. It attests again unless it had a failure.
- `lgtm init` no longer records Pi's installed packages under `.pi/` as a
  workspace. In a project that had them before its first init, this wrote a
  `.pi-npm` workspace that every later command rejected. To repair such a
  config, remove that entry from `workspaces` in `.lgtm/config.json`.
- `lgtm policy export --force` keeps the old bundle in place until the new one
  is complete. A failed publication leaves the old bundle unchanged. If the
  replaced bundle cannot be fully removed, export exits 0 and prints a warning
  with the leftover path.
- Secret scans use the repository root's `.gitleaks.toml` and
  `.gitleaksignore`, from any directory. A nested workspace without its own
  config uses those of the enclosing Git root when that root has a config. A
  nested Git repository does not.
- Secret scans now report unverified, not clean, for an unreadable or
  non-regular file and for an unusable config. An unreadable or non-regular file
  does not hide findings in other files. `lgtm check` still exits 0 when a
  scan is only unverified, so read its output.
- `config.md` no longer scopes any `.txt` file whose name contains
  `requirements`, such as `product_requirements.txt` or
  `user-requirements.txt`. Dependency rules now select `requirements.txt`,
  `requirements-*.txt`, `requirements_*.txt`, `requirements.*.txt`, and `dev`,
  `development`, `test`, `tests`, `testing`, `prod`, `base`, `local`, `ci`,
  `doc`, `docs`, `lint`, `build`, `optional`, `extra`, or `extras` prefixed
  `-requirements.txt` and `_requirements.txt` files. Tradeoff: any other
  `<word>-requirements.txt` or `<word>_requirements.txt`, such as
  `foo-requirements.txt`, is no longer selected. `lgtm refresh` and
  `lgtm update` replace an untouched v0.16.0 `config.md` after saving it as a
  content-addressed `.bak`.
- When one codemode script called several `lgtm_jev_*` tools and the classifier
  had answered, every call after the first failed with "Cannot read properties
  of undefined (reading 'input')". The tools now report complete usage to Pi, so
  the calls succeed and session cost totals stay valid. Results are unchanged.

## [v0.16.0](doc/releases/v0.16.0.md) — 2026-11-08

### Features

- Add `state-and-concurrency.md` guidance for implicit state machines,
  check-then-act races, idempotent and recoverable cross-system operations,
  lease fencing tokens, event ordering and duplicates, and failure-path tests.
  It loads only for state, worker, queue, event, lock, lease, retry, and polling
  paths. Error-handling, code-organization, and testing rules gain pointers for
  polling and agent loop bounds, idempotency keys, and authoritative business
  rules. All new rules are `should` or `review` guidance; no new blocking checks.
- `lgtm refresh` and `lgtm update` install `state-and-concurrency.md` and replace
  the eight changed shipped rule files (`error-handling.md`,
  `code-organization.md`, `testing.md`, `config.md`, `infrastructure.md`,
  `sql.md`, `patterns/sql.md`, `patterns/testing.md`). As for every rule
  upgrade, each replaced file that differs from the new template is first saved
  as a content-addressed `.bak` beside it, so an untouched v0.15.1 install gains
  eight backups. A Codex `AGENTS.md` from v0.12.0 through v0.15.1 that was never
  edited is upgraded by `lgtm init --agent codex`; an edited one is kept.

### Bug fixes

- LGTM's rule-path matcher no longer lets `**/X` match `X` in the middle of a
  file or directory name, and a brace option starting with `*` no longer leaks
  into its siblings (`{*a,b}` matched `xb`). The matcher decides rule selection
  for every agent (prompt fallback packets, pre-tool baselines, `lgtm` rule
  selection output) and Pi's read-time guidance injection; Claude Code's native
  `.claude/rules/` loading uses its own matcher and is unaffected. Matches that
  were mid-name false positives are gone: `bios/` (iOS), `myandroid/`,
  `nomobile/`, `latest_version.py`, `contests/`, `my__tests__/` (testing),
  `mydocs/`, `XREADME.md` (config), and `x.github/workflows/` (infrastructure).
  Real naming conventions the old behavior covered by accident are now explicit
  globs: `*.env.example` and `*requirements*.txt` (config), `*.Dockerfile*`,
  `*.dockerfile*`, and prefixed `*-docker-compose*.yml` (infrastructure),
  `*_tests/` and `*-tests/` (testing), and `*_migrations/` (SQL). The new globs
  also cover `requirements-dev.txt` and lowercase `*.dockerfile`.

## [v0.15.1](doc/releases/v0.15.1.md) — 2026-10-26

### Bug fixes

- Claude Code init writes only the four `Edit(...)` deny rules. Claude Code
  never matches path-scoped `Write(path)` rules, so the `Write(...)` twins
  protected nothing and printed "Deny rule Write(...) never matches" warnings at
  startup. Init merges and managed refresh remove the four exact legacy entries;
  other `Write(...)` rules are preserved. Protection is unchanged.
- Pi setup no longer installs `npm:pi-mcp-extension` or `npm:rtfd-pi`. It uses
  Pi's built-in MCP support and adds `npm:@upstash/context7-pi` for library
  documentation. Init and managed refresh remove the retired entries and add
  Context7 when missing; MCP server configuration is not changed.

## [v0.15.0](doc/releases/v0.15.0.md) — 2026-10-25

### Breaking changes

- Automatic hooks become observers: they no longer deny commands, protect edit
  paths, intercept commits, request approval, or block task completion. Stop
  and subagent-stop events report without running verification commands, and
  post-tool findings are nonblocking context.
- The guarded-commit CLI, commit parser, approval transactions, and adapter
  denial/approval/completion-veto responses are removed. Move verification to
  an explicit `lgtm check` or CI. Init stops generating native Codex command
  bans; init and managed refresh retire only LGTM-owned Codex command rules.

### Upgrade notes

- `lgtm check` still runs requested verification and returns exit code 2 on
  error-level failures. Run `lgtm update`, then reload or restart agents. Roll
  back with `lgtm update --version v0.14.2`.

## [v0.14.2](doc/releases/v0.14.2.md) — 2026-10-19

### Bug fixes

- Finish old flat Jev extension migration inside `lgtm update`. Back up older,
  edited, or partial legacy source files outside Pi discovery, preserve existing
  backups, and install the current bundle without manual file moves. Unsafe
  destinations and custom directory overrides remain protected.

## [v0.14.1](doc/releases/v0.14.1.md) — 2026-10-19

### Bug fixes

- Embed both global Jev auto source files in the binary. Init, update, and refresh
  install them without a source checkout or manual copies. Track unchanged managed
  pairs for upgrades, preserve custom edits and managed removals, and report legacy
  conflicts instead of enabling duplicate entrypoints.

## [v0.14.0](doc/releases/v0.14.0.md) — 2026-10-19

### Features

- Install a personal Pi checkpoint extension through `lgtm init`. Before
  automatic compaction, it saves a bounded handoff and can update an existing
  plan using session evidence. It makes an extra model request and can add cost.
- Add per-step tool routing and quiet heuristic-notice presentation through the
  separately installed Jev auto extension. Hard findings and required checks
  remain deterministic; classifier output never grants permission.

### Bug fixes

- Isolate test installation registries, distinguish registry limits from
  timeouts, and retain missing-project records without recreating hooks.
- Reserve time for test-command cleanup and reap child processes without
  weakening containment checks.
- Run notice-producer scenarios in separate bounded processes so a shared
  timeout cannot expire across unrelated cases; failures name the scenario.

### Upgrade notes

- Run `lgtm update`, then `/reload` or restart Pi for refreshed managed hooks.
  Run `lgtm init --agent pi` to install the new checkpoint extension; update
  does not install or refresh that separate file yet.
- Jev auto remains a manual two-file personal installation. See the release
  notes for its directory layout, privacy limits, and rollback steps.

## [v0.13.1](doc/releases/v0.13.1.md) — 2026-10-18

### Bug fixes

- Fix valid Jev request reads rejected after Pi guidance hooks drop structured
  content. Accept only a complete visible text block that matches the existing
  read digest. Removed or changed text still fails closed; no raw reread occurs.
- Recognize the exact v0.13.0 Pi hook templates during upgrade. Create a backup
  if none exists; preserve an existing canonical backup. Custom hooks remain protected.
- Update managed Pi extensions with `lgtm update`, then run `/reload` or restart
  each running Pi session to load the fix.

## [v0.13.0](doc/releases/v0.13.0.md) — 2026-10-18

### Features

- Add six optional Jev tools for file questions, review flags, scope and claim
  advice, diagnostic triage, compaction advice, and untrusted-text warnings.
  Managed Pi setup includes them; startup makes no classifier call.

### Breaking changes

- Earlier advisory API drafts used inline bodies; now pass a bounded workspace
  JSON file through `requestPath`.
  Keep `preview` and `allowSend` in outer arguments. Review still accepts `{}`.
- Prepare private requests outside recorded tool arguments. References cannot
  erase earlier logs, and rejected inline calls may already be recorded by Pi.

### Improvements

- Preserve lazy native context fields and structured governed results. Accept
  fractional classifier scores, bound pending operations, and respect cancellation.
- Measure rendered JavaScript execution for coverage and share privacy code.
- Correct CI's MUST-only gate to evaluate failed/error results from one valid
  evidence record. Warning reviews remain visible; malformed evidence blocks.

### Security and bug fixes

- Inspect complete structured Git output and separate NUL-delimited paths;
  disable rename detection and external/text diff drivers to catch private origins.
- Consume governed read output only, reject missing or redirected bindings,
  and keep source previews metadata-only. Redact credentials and owned nested
  errors before provider transport or journaling; redaction remains a heuristic.

### Upgrade notes

- Run `lgtm update`, then `/reload` or restart each Pi session. Update draft tool
  callers to the reference-input API. Jev advice never grants permission or
  replaces deterministic enforcement. See the detailed release notes for limits
  and rollback guidance.

## [v0.12.6](doc/releases/v0.12.6.md) — 2026-10-17

### Bug fixes

- Accept Pi's current and legacy built-in tool paths, safe schema annotations,
  reordered required fields, and added optional inputs. These compatible changes
  no longer cause false tool-verification failures.
- Keep late failures from an old session out of the new session's warning state.

### Improvements

- Show hook warnings once per reason per session, with a reason code and repair
  guidance. Continue attempts to record every failure in session evidence.
- Recognize v0.12.5 and the earlier compatibility-build hooks during refresh.
  Preserve strict tool-origin checks, Bash-result tracking, and tool-call IDs.

### Upgrade notes

- Run `lgtm update`, then `/reload` or restart each running Pi session. Loaded
  hooks do not change when a file on disk changes. No Pi package update is needed.

## [v0.12.5](doc/releases/v0.12.5.md) — 2026-10-14

### Features

- Track shell-made file changes, including redirects, scripts, deletions,
  renames, and executable-bit changes, without requiring an Edit or Write event.

### Bug fixes

- Route Pi Bash results with native tool-call IDs. Add Claude Bash success and
  failure hooks so shell changes reach Stop checks.
- Migrate the old Claude matcher once without repeatedly restoring an owner-removed
  failure hook. Do not claim unchanged pre-existing dirty files as new edits.

## [v0.12.4](doc/releases/v0.12.4.md) — 2026-10-12

### Features

- Add Pi package defaults for web search, GitHub PR status, and explicit goal
  sessions. Packages still need their own credentials and user setup.

### Improvements

- Use unpinned Pi package names so old project defaults do not block updates.
  Keep custom versions, package filters, and other owner settings.

### Breaking changes

- Init and refresh remove the exact old LGTM package pins shipped through
  v0.12.3, even if an owner independently selected the same version. Other pins
  remain. Unpinned packages can receive breaking updates: review changes, run
  `pi update --extensions` in the project, then reload Pi.

## [v0.12.3](doc/releases/v0.12.3.md) — 2026-10-12

### Features

- Adopt known older hooks at the standard global Pi path during update, without
  a prior registry entry. Custom hooks and untracked projects are not adopted.
- Share managed engineering guidance between global Codex and Pi instructions.
- Enable Pi codemode beside existing tools while preserving explicit opt-outs.

### Security

- Reject uncertain Stop evidence reuse and keep staged-commit assessments fresh.
- Bound Ruff scans, version probes, output capture, and process cleanup. Report
  uncertain cleanup or unsupported containment as unverified, not as a clean pass.

## [v0.12.2](doc/releases/v0.12.2.md) — 2026-09-30

### Features

- Refresh registered managed rules, guidance, installed hooks, Codex execpolicy,
  and Pi configuration after `lgtm update`. Add `lgtm refresh` for manual binary
  replacement; keep `refresh-pi` as an alias.

### Upgrade notes

- Installations from v0.12.1 or earlier need one matching init registration.
  Register only the adapters in use; reload running agents afterward. Customized,
  repointed, removed, or disabled integrations remain protected during refresh.

## [v0.12.1](doc/releases/v0.12.1.md) — 2026-09-29

### Improvements

- Remove the 512-file source-scan cap and exclude runtime artifacts from its
  budget. Keep traversal and execution limits.

### Bug fixes

- Terminate active Pi hook processes on cancellation or session shutdown.
- Correct Pi pre-tool timeout margins and refresh missing rule descriptions.

### Breaking changes

- LGTM's shipped rule filenames become managed output: init backs up and replaces
  edits to those files. Keep custom guidance in separately named files. Preview
  replacements with `--dry-run`; review backups before committing them.

## [v0.12.0](doc/releases/v0.12.0.md) — 2026-09-08

### Features

- Add scoped shared-mobile, iOS, and Android design guidance for accessibility,
  layout, navigation, input, loading, errors, offline states, and permissions.
- Deliver the guidance through Claude rules, Pi's embedded catalog, and Codex's
  combined instructions. These are design instructions, not compliance checks.

## [v0.11.1](doc/releases/v0.11.1.md) — 2026-09-07

### Bug fixes

- Remove the ten-minute Pi runtime-attestation expiry. Otherwise valid long
  sessions no longer become unverified merely because time passed.
- Repair runtime-marker lookup and filter unsupported tools. Keep integrity,
  trust, policy, session-identity, and future-timestamp checks.

## [v0.11.0](doc/releases/v0.11.0.md) — 2026-08-28

### Features

- Configure Claude language-server plugins and protected-file permissions at init.
- Configure Pi project packages and language-server routes while preserving
  existing package choices, filters, routes, timeouts, and explicit disablements.

### Bug fixes

- Validate managed JSON before writing files. Recognize Pi 0.84.3 descriptive
  array metadata and safely upgrade v0.10.1-generated Pi extensions.

## [v0.10.1](doc/releases/v0.10.1.md) — 2026-08-27

### Improvements

- Add bounded `.gitignore` pattern handling for nested workspace discovery.
- Keep warning-level post-tool feedback non-blocking and show coverage evidence
  in human-readable reports. Improve path and endpoint signal boundaries.

### Security

- Strengthen bounded downloads, atomic updater replacement, external-process
  cleanup, and output capture for update and scanning operations.

### Bug fixes

- Correct a macOS locking-test assumption that blocked publication of v0.10.0.
  This is the published release of the v0.10 hardening changes.

## [v0.9.0](doc/releases/v0.9.0.md) — 2026-08-19

### Features

- Add Pi 0.84.2 adapter support, project/global installation, built-in tool
  verification, runtime attestation, and session-bound evidence.
- Add path-scoped guidance after verified Pi reads while preserving tool results.
  Custom tools and direct-first-edit guidance are not claimed as verified.

## [v0.8.9](doc/releases/v0.8.9.md) — 2026-08-19

### Features

- Add `lgtm init -g` for global Claude/Codex hooks and guidance, with a dry run.
  Merge managed content without replacing unrelated user hooks or instructions.

## [v0.8.8](doc/releases/v0.8.8.md) — 2026-08-18

### Features

- Publish the v0.8 feature set: session-deduplicated path guidance, workspace-scoped
  coverage gates, tooling guidance, and structural JavaScript script discovery.

### Security

- Bound command work and current-task evidence. Enforce workspace command paths
  and report incomplete policy, module, or coverage evidence as unverified.

### Bug fixes

- Handle macOS `/var` and `/tmp` aliases in persistent path-guidance state.
  Include the portability repairs from the unpublished v0.8.0–v0.8.7 tags.

## [v0.7.3](doc/releases/v0.7.3.md) — 2026-08-12

### Improvements

- Make Stop use targeted checks by default. Move full checks to intercepted
  direct commits, explicit full checks, pre-push, and CI.
- Reuse successful full evidence only while its session and content inputs match.

## [v0.7.2](doc/releases/v0.7.2.md) — 2026-08-12

### Bug fixes

- Keep chat-only Stop events quiet and bound non-actionable output.
- Record edited files directly and restore omitted full-tier Stop checks.
  v0.7.3 later changes the default Stop tier to targeted.

## [v0.7.1](doc/releases/v0.7.1.md) — 2026-08-03

### Security

- Fix Codex rules generated with invalid `decision="deny"`, which caused Codex
  to discard the whole file. Emit `forbidden` and regenerate owned rule files.
  Affected Codex projects must rerun `lgtm init --agent codex`.

## [v0.7.0](doc/releases/v0.7.0.md) — 2026-08-03

### Features

- Install rule guidance during normal init. Expand changed-test association to
  seven language packs and keep rule prose beside its machine-readable fields.

### Security

- Match prohibited command shapes across equivalent flag spellings and wrappers.
  Redact wrapper-carried values from denial messages.

### Bug fixes

- Tighten test-pass claim matching and allow safe symlinked repository ancestors.

### Breaking changes

- Retire checked-in `policy/rules.json` and the aggregate standards document.
  Checkout consumers must use `templates/claude-rules/rules/`; policy export
  still produces a derived `rules.json`.
- A missing source/test association becomes advisory `unverified`, not a hard
  Stop failure. Users who relied on that blocking behavior must adjust their gate.

## [v0.6.0](doc/releases/v0.6.0.md) — 2026-08-02

### Bug fixes

- Install the default destructive-command policy and route Claude Bash calls
  through it before execution. Existing policy files stay unchanged.
- Make Codex rules-only init write `AGENTS.md`, not Claude-only rule files.
  Existing users need to rerun the matching init command to receive these repairs.

## [v0.5.0](doc/releases/v0.5.0.md) — 2026-08-01

### Features

- Add `lgtm init --rules-only` to install Claude guidance without hooks or
  repository enforcement configuration.

## [v0.4.0](doc/releases/v0.4.0.md) — 2026-08-01

### Features

- Add copyable, binary-free Claude rule templates. Guidance is not enforcement.

### Bug fixes

- Treat expired waivers as inactive instead of invalidating the whole waiver file.
- Allow writes within new directories, reduce false verification claims, and
  exclude fixture/testdata trees from workspace discovery.

## Earlier published releases

| Version and notes | Published (UTC) | Category | Summary |
| --- | --- | --- | --- |
| [v0.3.1](doc/releases/v0.3.1.md) | 2026-07-13 | Features | Add Codex permission/subagent hooks, stable binary paths, and a documented execution-path capability matrix. |
| [v0.3.0](doc/releases/v0.3.0.md) | 2026-07-13 | Features | Add native Codex hook setup, event adapters, and optional execpolicy output. |
| [v0.2.6](doc/releases/v0.2.6.md) | 2026-07-12 | Bug fixes | Repair older generated V2 configs containing obsolete legacy keys after schema validation. |
| [v0.2.5](doc/releases/v0.2.5.md) | 2026-07-12 | Bug fixes | Stop adding legacy fields to valid V2 configs and preserve their bytes on re-init. |
| [v0.2.4](doc/releases/v0.2.4.md) | 2026-07-12 | Bug fixes | Stop treating operational LGTM notes as repository test claims. |
| [v0.2.3](doc/releases/v0.2.3.md) | 2026-07-12 | Bug fixes | Correct macOS canonical-path assertions and clarify the README's enforcement flow. |
| [v0.2.1](doc/releases/v0.2.1.md) | 2026-07-12 | Bug fixes | Detect declared Python tools without guessing unrelated commands. |
| [v0.2.0](doc/releases/v0.2.0.md) | 2026-07-12 | Features | Add policy authoring, pinned organization bundles, workspace/coverage support, and local evidence statistics. |
| [v0.1.4](doc/releases/v0.1.4.md) | 2026-07-12 | Features | Add checksum-verified atomic self-update, read-only update checks, and version selection. |
| [v0.1.3](doc/releases/v0.1.3.md) | 2026-07-12 | Bug fixes | Use portable Linux musl downloads to avoid the `GLIBC_2.39 not found` startup failure. |
| [v0.1.2](https://github.com/tcbuilds/lgtm/releases/tag/v0.1.2) | 2026-07-11 | Historical record | Only a comparison link is retained in its GitHub release; detailed notes are unavailable here. |

## Tags without a published release

The following tags have source notes but no published GitHub release in the
release list used for this index. Keep them separate from shipped releases.
Some early notes describe planned success that later release jobs did not reach;
see v0.8.8 and v0.10.1 for the published follow-ups.

| Tag and source notes | Status / follow-up |
| --- | --- |
| [v0.10.0](doc/releases/v0.10.0.md) | macOS release tests failed; published as v0.10.1 after repair. |
| [v0.8.7](doc/releases/v0.8.7.md) | Unpublished portability attempt; included in v0.8.8. |
| [v0.8.6](doc/releases/v0.8.6.md) | Unpublished portability attempt; included in v0.8.8. |
| [v0.8.5](doc/releases/v0.8.5.md) | Unpublished portability attempt; included in v0.8.8. |
| [v0.8.4](doc/releases/v0.8.4.md) | Unpublished portability attempt; included in v0.8.8. |
| [v0.8.3](doc/releases/v0.8.3.md) | Unpublished portability attempt; included in v0.8.8. |
| [v0.8.2](doc/releases/v0.8.2.md) | Unpublished portability attempt; included in v0.8.8. |
| [v0.8.1](doc/releases/v0.8.1.md) | Unpublished portability attempt; included in v0.8.8. |
| [v0.8.0](doc/releases/v0.8.0.md) | Feature release attempt; published with fixes in v0.8.8. |
| [v0.2.2](doc/releases/v0.2.2.md) | Source notes retained; no published GitHub release listed. |
