# Pi adapter contract evidence

**Observer-only source behavior:** LGTM does not veto built-in tools, commits,
or completion. Installed hooks require a separate binary update and refresh.
Runtime provenance checks remain for observation, diagnostics, and private Jev
requests; they are not commit authorization.

This document records the Pi facts used by the M23 adapter work. The lifecycle
contract remains pinned to the Pi 0.84.2 matrix; built-in tool provenance was
re-probed against Pi 0.84.3 after its edit schema gained descriptive metadata.
This is a capability record, not a claim that Pi enforcement is installed. The
checked-in matrix is `tests/fixtures/pi/0.84.2/capability_matrix.json`; every
matrix claim below is tied to source or live evidence. The 0.84.2 capture
manifest and source excerpts remain under `tests/fixtures/pi/0.84.2/`; the
current built-in tool capture is
`tests/fixtures/pi/0.84.3/tool_provenance.json`.

## Verified event contract

- `session_start` is emitted after extension binding and before resource discovery
  (`session-start`, source fixture `source-session-start-types-0.84.2`).
- `before_agent_start` exposes the expanded prompt and current system prompt. Its
  result can provide a custom message or a replacement system prompt
  (`before-agent-start`, source fixture `source-before-agent-start-types-0.84.2`).
- `tool_call` runs before execution. Pi can accept `{ block, reason }`, but LGTM
  does not return that veto. Its input is mutable in Pi, so LGTM treats it as read-only
  (`tool-call-block`, source fixture `source-tool-call-types-0.84.2`).
- `tool_result` runs after execution and can patch `content`, `details`, `isError`,
  and `usage`. It runs before `tool_execution_end` and final tool-result message
  events (`tool-result-feedback`, source fixture `source-tool-result-types-0.84.2`).
- `tool_execution_end` exposes the completed result and error flag but has no
  typed replacement result (`tool-execution-end`, source fixture
  `source-tool-execution-end-types-0.84.2`).
- `agent_end` may be followed by retry, compaction, or queued continuation;
  `agent_settled` means those automatic continuations are finished. Neither
  event declares a blocking response (`agent-end`, `agent-settled`).
- A global or CLI extension can decide project trust with `yes` or `no`; the
  first decided result wins. Both decisions were exercised in a temporary
  runtime probe (`project-trust-yes-no`, fixture `live-project-trust-yes-no-001`).

## Discovery and failures

Pi resolves project extensions from the startup cwd's `.pi/extensions/` directory,
then global extensions from `~/.pi/agent/extensions/`. The loader does not walk
ancestors for project extensions. A live loader probe recorded project-before-
global order at repository-root startup and global-only loading from a nested cwd
(`project-global-discovery-root`, `project-global-discovery-nested`; fixture
`live-discovery-root-order-001` and `live-discovery-nested-global-only-001`).

A module without a default factory is reported as a load error and skipped while
other discovered extensions continue (`malformed-extension`, fixture
`live-malformed-extension-001`). Extension modules run with the user's full
permissions; only trusted extension sources may be installed.

## Tool provenance

The live SDK captures in the versioned `tool_provenance.json` files record
`pi.getAllTools()` output, including parameter schemas and `sourceInfo`, for
built-in `read`, `bash`, `edit`, and `write` (`builtin-read-provenance`,
`builtin-bash-provenance`, `builtin-edit-provenance`,
`builtin-write-provenance`; fixtures `live-sdk-builtins-001` and
`live-sdk-builtins-0.84.3-001`). Pi 0.84.3 added a human-readable `description`
to the `edit.edits` array without changing its type, required fields, item schema,
or built-in provenance. The current matcher checks the capabilities LGTM uses,
not the exact captured schema. It accepts these compatible changes:

- Built-in paths in either `builtin:read` or legacy `<builtin:read>` form, with
  the matching tool name and `sourceInfo.source` equal to `builtin`.
- A different order for required fields.
- Schema annotations: `description`, `title`, `$comment`, `examples`, `default`,
  `deprecated`, `readOnly`, and `writeOnly`.
- Added optional inputs, or removal of a known optional input. A known optional
  input must keep its expected type if it is present.

Required fields, their types, and the `edit.edits` item contract must still match.
Unknown structural schema keys, new required inputs, and non-built-in origins
remain unverified. This does not promise support for every future Pi change.
The `PI_VERSION` wire label remains the legacy attestation profile; the extension
does not compare it to the installed Pi package version as an eligibility test.

A live SDK probe against installed Pi 1.1.0 confirmed that all four built-ins
pass with the `builtin:` path form. A same-name SDK `read` replacement reported
`sourceInfo.source: sdk` and failed verification. The integration test
`generated_hook_accepts_compatible_pi_changes_without_hiding_failures` also
checks compatible schema changes, rejected origins and structural changes, and
warning deduplication.

A project extension replacing `read` reports non-builtin
project source metadata (`same-name-read-override`; fixture
`live-sdk-override-001`). The override is deliberately **unverified** for built-in
observation. Custom, MCP, provider, and schema-mismatched tools remain
unverified (`custom-tool-provenance`; fixture
`unverified-custom-tool-provenance`). Tool names alone do not establish
provenance.

## Startup attestation

Pi creates a session file only once the session has a conversation. When
`session_start` reports a file that does not exist yet, the extension records
nothing and shows no warning. The first `tool_call`, `tool_result`, or
`agent_settled` event that finds the file sends the attestation once. Tool events
send it before their own hook and do not wait, so that a failure of that hook is
recorded after it; `agent_settled` waits for it. A hook failure recorded while
the attestation is pending is never forgiven: the session is not attested. A run
that settles without the file, or an attestation that fails, produces one
warning, and a session that is left unattested skips the settled hook. An
existing session file (resume, reload) is attested at once, and a session
without a session file (`--no-session`) still warns at start. `lgtm doctor`
reports unverified until an attestation is recorded.

A project keeps one attestation, so another session or a subagent replaces it.
Before its settled hook, a session that attested earlier and has no recorded
failure attests once more if the file names another session. A session with a
failure is never attested again. Two sessions that settle at the same moment can
still collide, and one of them then warns with `nonzero`.

## Findings and unverified results after an edit

A finding means that the check ran. Error-severity findings reach the agent as
text added to the tool result, with the rule, path, and message, instead of
looking like a failed hook. Text is capped at 32 findings and states how many
were omitted. One edit cannot attribute the other changes in a session, so the
unrelated-change rule is recorded as `skipped` when it cannot judge them. A
missing test is recorded as `skipped` as well.

The extension still warns when a check could not run, for example in a
directory without a usable Git repository. A `.lgtm/config.json` without a
`version` also still warns on every edit.

## Repeated unverified warnings

An unverified warning means that LGTM could not prove a check ran correctly. It
is not a policy violation or a successful check. The warning includes a bounded
reason code, such as `tool_provenance_unverified`. LGTM attempts to record every
failure in Pi session entries with custom type `lgtm`. Persistence is best effort
if Pi rejects the entry.

Each loaded extension shows a warning once per reason per session. A new
session, `session_start`, or shutdown resets the bounded presentation state.
Failure records and deterministic check results are not changed.

The extension also shows heuristic notices itself, each distinct set once per
session. It records review notices as `lgtm-heuristic-notices` session entries.
They cannot block a tool.

For `tool_provenance_unverified`, check whether another extension replaced a
built-in tool. If Pi changed its API, update LGTM, run `lgtm refresh`, then use
`/reload` or restart Pi. `project_untrusted` requires a project trust decision;
`policy_unverified` requires valid `.lgtm` policy files. Refresh does not grant
trust or repair invalid owner policy. These failures do not veto a direct
commit or another development tool. Optional Jev data requests still require
their own trusted runtime and governed-read bindings.

## Installation and rollback

Plain `lgtm init` sets up Pi together with [Claude Code](claude.md) and
[Antigravity](antigravity.md). Use `lgtm init --agent pi` for Pi alone. Up to
v0.17.0, only the second form set up Pi.

Both forms install the shared rules under `.claude/rules/` and a compact managed
block in `AGENTS.md`. If `.pi/extensions/lgtm.ts` is your own extension, init
leaves it unchanged, prints a note that Pi enforcement is not installed, and
finishes the other files. With `--rules-only`, init writes no `.pi/` files in the
project.

Project setup writes the owned extension to
`.pi/extensions/lgtm.ts`, merges unpinned project package defaults into
`.pi/settings.json`, and merges the configured language-server routes into
`.pi/pi-lsp.json`. Init and refresh remove only the exact old pins shipped by
LGTM through v0.12.3. Other version choices and all package filters remain.
Package identity is compared without its npm version to avoid adding a second
entry for the same package.
Existing top-level Pi settings, timeout values, and named LSP server routes are
also preserved. Pi loads these project resources only after project trust; its
package manager, not LGTM, installs missing packages. Neither LGTM nor pi-lsp
installs language-server executables.

### Language-server routes

pi-lsp fails a whole `lsp_diagnostics` call when a configured server's command
is missing; it skips missing commands only for its own built-in defaults. Init
and refresh therefore add a shipped server only when its command is on `PATH`
at that moment. LGTM installs no language server. After installing one, run
`lgtm refresh` inside the project.

With no shipped server installed and no existing file, `.pi/pi-lsp.json` is not
created: an empty file would hide pi-lsp's defaults and your global servers.

LGTM never changes or removes an existing entry, even when its command is
missing. `.pi/pi-lsp.json` is usually committed, so a teammate without a routed
server must install it or remove the route. `lgtm doctor` lists such routes.

The Marksman route (`.md` and `.markdown`) makes `lsp_diagnostics` report broken
Markdown links with [Marksman](https://github.com/artempyanykh/marksman).

- To replace the route, edit the `marksman` entry. To disable it, keep the entry
  and set `"extensions": []`. While `marksman` is on `PATH`, a deleted entry is
  added again by the next init or refresh, unless another route covers `.md` or
  `.markdown`.
- If a differently named route already covers `.md` or `.markdown`, LGTM does
  not add Marksman: pi-lsp's `lsp_fix` fails when two servers match a file and
  none is named.

### Tool health in `lgtm doctor`

`lgtm doctor` looks up commands on disk without starting them: `rg` and `fd`
(also in Pi's `bin` directory; `fd` also as `fdfind`), `codegraph`, `marksman`,
`markdownlint`, `pwsh` when the project's settings enable the `powershell` tool,
and each server in `.pi/pi-lsp.json`, honouring its `env.PATH`. It reads the
initialized project that contains the current directory. A route with an empty
`extensions` list is reported as disabled, and a `rust-analyzer` rustup proxy
comes with `rustup component add rust-analyzer`. Without a project file, pi-lsp
uses a legacy `.pi/lsp.json`, its global file, or its own defaults; doctor does
not inspect those. A configured or
found command is not proof that a running session can call the tool.

#### Live tool access

To see what a running session has, ask the agent in that session to run
`lgtm doctor` with its bash tool. Pi tells that tool which session it is in, and
doctor reads what the LGTM extension noted there. Doctor starts nothing. In a
plain terminal it can only report `UNVERIFIED`.

Each tool of your session is listed in one group:

- `active`: switched on now.
- `deferred`: registered, but not switched on. Pi's `tool_search` tool, when it
  is on, can find it and switch it on. Scripts in the `codemode` tool can also
  call it when that tool is on.
- `codemode-only`: not switched on by itself. Scripts in the `codemode` tool,
  which is on, can call it.
- `inactive`: registered, but not switched on, and in no group above or below.
- `restricted`: not active, deferred, or codemode-only. The project's `.pi/settings.json` removes
  it with a `-name` entry in `defaultTools`. Global settings are not checked
  for this group.

A `still connecting` line means that some tools had not arrived yet, so the lists
may be short. Run doctor again later.

Doctor then compares your session with the last recorded background worker (a
subagent that runs in the background). A new worker replaces the previous one
when LGTM verifies its session marker. If its tool list is missing or invalid,
doctor reports `UNVERIFIED` instead of showing the older list.
`parent-only` names tools that you have and the worker does
not. `changed` names tools that both have, in different groups. Tools that only
the worker has are not listed.

`UNVERIFIED` means doctor could not prove the answer. It gives the reason and a
next step. The common cases are:

- No Pi session: run it from Pi's bash tool. A session that is not saved
  (`--no-session`) cannot be checked.
- The extension is not active in the running process, for example in a session
  resumed with `pi --no-extensions`: start or reload Pi with the extension.
- No worker recorded: start a background worker, then run doctor again. A
  project keeps only one worker record, so another session's worker can replace
  yours.
- The worker started before the latest reload of your session: start a new
  worker.
- The session loaded a different extension or `lgtm` executable: run
  `lgtm refresh`, then `/reload` in Pi.
- You ran it inside a worker: run it in the parent session to compare.

What is stored: the extension adds each tool's name, how Pi exposes it, and
whether it is active to Pi's own session file. It also adds the names of
connections still pending, and details to match the record: session ids, the
project folder, the Pi version, and the start time. It never stores tool
descriptions, arguments, or results. To find the worker, LGTM keeps
`.lgtm/evidence/pi-child-attestation.json`, which has no tool list. A random
value is also kept in the Pi process's environment (`LGTM_PI_NONCE_...`) and
passed to its commands. It only proves that the record belongs to the running
process. It is not a credential.

Limits:

- Only the last recorded background worker is compared.
- Foreground subagents do not load the LGTM extension, so doctor never sees
  them.
- Doctor reports access only. It does not prove that a listed tool works.
- Anyone on your machine who can edit the session file can fake the result.
- Each change of the tool list, and each new verification when two sessions
  share a project, adds one record of a few kilobytes to Pi's session file.

Global setup uses the existing `lgtm init -g` command and writes the owned
extension to `~/.pi/agent/extensions/lgtm.ts` alongside the other global harness
files, including Antigravity's `~/.gemini/config/rules.json`. Both generated extension files embed the absolute executable path, are
upgraded only when their LGTM ownership markers match, and keep one
collision-safe `.bak` copy before a first upgrade. A user-authored extension at
either path is preserved. Remove the owned extension and its backup to roll back
that scope. For project package or LSP rollback, remove only the generated entries
and preserve unrelated JSON settings. No repository `.lgtm` configuration is
written by global init.

Init, update, and refresh no longer install the automatic JEV Auto router. They
back up and remove the copies that LGTM shipped, and report any they cannot
prove are LGTM's. See [JEV Auto retirement](../jev-auto.md).

A project-root Pi session uses the project extension. When Pi starts in a nested
cwd, the project extension is not discovered, so the global extension prefers the
nearest root with a regular `.lgtm/config.json`; partial `.lgtm` markers are only
a fallback when no initialized config exists. The global extension is inert when
no marker exists and skips a root-start session when the current cwd contains the
owned project extension.

## Automatic upgrade refresh

Project/global init, rules-only init, and verified Pi session starts register
managed installations in `$HOME/.local/state/lgtm/pi-installations/` (the registry
retains its original directory name). Registration is outside repository tracking.
LGTM does not search the disk for repositories.

`lgtm update` invokes the newly installed executable to refresh all tracked managed
files: rules, guidance, installed hooks, retirement of LGTM-owned Codex command rules, Pi extensions,
and installed Pi package/LSP configuration. An already-current update also refreshes
them. Only canonical Pi extensions pointing to that executable are changed;
customized, repointed, missing, or disabled extensions are preserved. Existing
hook events are reconciled without re-adding removed events, except for the
one-time Claude failure-hook migration described in
[shell change tracking](../shell-change-tracking.md). A deleted
`.agents/rules.json` or `AGENTS.md` block stays removed, and projects set up before
Antigravity support do not gain a manifest until you run init. Repo policy and
command configuration, owner settings, and custom files remain untouched. Edited
shipped rules are backed up using the existing init backup behavior.

Existing backup collisions fail visibly without overwriting owner content. If
refresh fails after binary installation, repair the reported problem and run
`lgtm refresh`; the updater reports that the binary was already installed.

**Older installations:** refresh also checks the standard global hook path,
`~/.pi/agent/extensions/lgtm.ts`. It can adopt a known LGTM template at that path
if the hook points to the running executable. It replaces the old active hook and
keeps the existing backup policy. It does not search for other repositories or
adopt custom hooks. Versions through v0.12.1 do not run refresh after an
update; run `lgtm refresh` after that first upgrade. A verified session start also
registers its Pi installation.

**Running sessions still need `/reload` or a restart.** Updating a file on disk
cannot replace an extension already loaded in Pi. Refresh does not prove native
runtime compatibility or re-enable disabled integrations. If you
replace the binary outside `lgtm update`, run `lgtm refresh` afterward.
`refresh-pi` remains a compatibility alias.

Pi hook subprocesses use a 10-second transport deadline. There is no longer a
separate 310-second commit path or automatic full-gate request. Timeout,
cancellation, and shutdown still terminate LGTM's child process, record the
failure, and clean up listeners. They do not veto the underlying development tool.

## User guide: upgrade an existing repository

1. Run `lgtm update`.
2. Run `lgtm refresh` in the repository, at its root or in a nested directory.
3. Use `/reload` in open Pi sessions, or restart Pi.

### What refresh does in the current project

Refresh looks upward from the current directory for the nearest
`.lgtm/config.json`. It searches no other directory, and HOME is never a
project. It adopts the project only when all of these are true:

- `.lgtm/config.json` is a valid config file.
- `.pi/extensions/lgtm.ts` is an unedited LGTM project extension.
- The extension runs the `lgtm` executable that you are running.
- Neither path goes through a symlink inside the project, and no linked
  `.lgtm/config.json` lies between the current directory and the project root.
- The extension names that executable by an absolute path without `..`, outside
  `/proc` and `/dev`.

An adopted project does not need an installation record. Refresh updates its
extension and existing managed guidance, merges missing defaults into
`.pi/settings.json` and `.pi/pi-lsp.json`, creates either file when it is
absent, and then records the installation. It does not create `.pi/pi-lsp.json`
while no shipped language server is installed. It lists each of the three files
as created, updated, unchanged, or not created. Your values and the policy
files stay as they are. Guidance files that you removed stay removed. Other
registered projects are not given settings files that they do not have.

### Why a project is not adopted

Refresh prints one of these reasons, writes nothing for this feature, and still
exits with status 0. Registered installations are refreshed as usual.

| Reason | What to do |
| --- | --- |
| Not an LGTM project | Change directory, or run `lgtm init` (`--agent pi` for Pi alone). |
| Pi extension missing or disabled | Run `lgtm init --agent pi` to enable it. |
| Edited Pi extension | Keep your edits, or move the file away and run init. |
| Different executable | Run that `lgtm`, or run init again with this one. |
| Unusable executable path | Run `lgtm init --agent pi` again. |
| Linked path | Replace the symlink with a real file or directory. |
| Invalid config | Repair `.lgtm/config.json`. |
| HOME, or an unusable current directory | Run refresh inside the project. |

In an adopted project, a malformed or symlinked `.pi/settings.json` or
`.pi/pi-lsp.json`, a foreign or linked `.pi/extensions/lgtm.ts.bak`, and a full
installation registry are errors. They are checked before the first write, so
the project stays untouched.

A failure in the current project does not stop the run. Other registered
installations, the global installation, and JEV Auto retirement are still
handled, and the command then exits with an error that carries both reports.
`lgtm update` shows only that the refresh failed, so run `lgtm refresh` to read
them.

### Recovery after a failed write

Refresh writes the managed files of an installation as one batch. The extension
and the installation record follow as separate steps. If a write in the batch
fails, refresh restores the files it had already replaced and removes the ones it
had created. If a later step fails, earlier changes stay. For the current
project the error lists each settings file and the extension as created,
updated, unchanged, or not created. Fix the cause, such as a full disk or a read-only
directory, and run `lgtm refresh` again.

If restoring also fails, the error lists every file that was not restored.
Files that the batch created, including backups, are then kept. Run
`lgtm refresh` again to finish the update, or take the earlier contents from a
listed backup.

## User guide: installation records and test isolation

The installation registry is a list of locations to refresh. It is not a list of
running agents. Tests that run init or verified Pi session-start hooks must set
the child process's `HOME` to a test-owned temporary directory. The temporary
fixture removes that directory and its registry when the test ends. Do not change
process-wide `HOME` in parallel Rust tests; use an isolated CLI child instead.

To check for leaks, run the full suite with a separate temporary HOME and an
isolated build directory. Keep Cargo and Rustup paths explicit so the test can
still use the installed toolchain. After the suite, verify that the outer test
HOME has no installation records. Records inside individual test fixtures are
expected; records in the outer HOME show a missing isolation boundary.

Refresh reports missing managed project roots for the current binary as stale
registrations. It skips those projects without deleting records or recreating
hooks. All directory entries still count toward the 4,096-entry scan limit,
including stale and unrelated records. The 30-second budget also remains in force.
The errors distinguish a full registry from a timeout.

If the registry is full, inspect the records and move only confirmed stale ones
to a backup directory outside the registry. Keep real installations and do not
use a temporary-path prefix alone as proof that a record is stale. Then run
`lgtm refresh`. There is no `lgtm repair` command. If the error is a timeout,
retry once and inspect the registry and storage if it persists.

## User guide: package updates

Pi project settings take precedence over global settings for the same package.
An old project pin can therefore keep a package old even when its global entry
has no version. LGTM no longer adds these version pins. The default list includes
`pi-web-search`, `@narumitw/pi-github-pr`, `@narumitw/pi-goal`, `pi-intercom`,
and `pi-execution-time`. None of them is pinned.

Run `lgtm update` to update LGTM and refresh registered project declarations.
Then run `pi update --extensions` in the project to update its installed packages.
Reload Pi after the update. LGTM does not run npm or download these packages.
Global init still manages guidance, the hook, and default tools; it does not add
the project package list to global settings.

The two newest defaults do this:

- `pi-intercom` sends messages between Pi sessions on the same machine. An
  incoming message can start a turn in the receiving session.
- `pi-execution-time` shows task and session timers.

To skip a default package, keep its entry and add Pi package filters. Do not
remove the entry: the next init or refresh adds it again. LGTM keeps your filters.
An empty list loads nothing of that resource type:

```json
{
  "packages": [
    {
      "source": "npm:pi-execution-time",
      "extensions": [],
      "skills": [],
      "prompts": [],
      "themes": []
    }
  ]
}
```

Pi can still install a filtered package.

A project package entry replaces your global entry for the same package. So when
your global settings pin a default package to a version, or give it filters,
project init and refresh do not declare it. A plain, unpinned global entry
changes nothing. LGTM never removes a project entry that already exists.

Migration uses an exact list of the old LGTM specifications. If you chose the
same exact version yourself, LGTM cannot tell that choice from its old default
and removes that pin too. Different custom versions remain. Object-form settings
keep their resource filters and other fields when their source is migrated.

Unpinned packages can receive breaking changes. Extensions run with your user
permissions. Review updates before you trust them. Web search needs a supported
provider and its credentials. Installing goal support does not start a goal.
To roll back a package, select a tested version in Pi settings and reconcile the
installation with Pi. An exact old LGTM default will be migrated again on refresh.

## User guide: shared guidance and codemode

Run `lgtm init -g` to set up global guidance. LGTM puts the same engineering
standards in `~/.codex/AGENTS.md` and `~/.pi/agent/AGENTS.md`. Each file has an
LGTM-managed section. LGTM changes only that section. It does not copy your
private Codex instructions into Pi or remove your Pi preferences.

On update, older global installations get the Pi section once. After this step,
removal of the section is an opt-out. Update does not add it again.

Global setup also adds these entries to `defaultTools` in
`~/.pi/agent/settings.json`. Project Pi setup adds them to `.pi/settings.json`:
`+codemode`, `+grep`, `+find`, and `+ls`. Each `+name` entry adds a tool beside
the existing tools.

Codemode lets the agent use a script to find tools and call them. It does not
change the selected chat model. It does not enable a classifier account or force
the agent to use a classifier.

LGTM installs no executables. The `grep` tool uses `rg`, and the `find` tool uses
`fd`; Pi manages both itself.

LGTM preserves your tool list and codemode mode:

| Your `defaultTools` | What LGTM adds |
| --- | --- |
| Not set | All four entries |
| `[]` | Nothing |
| Only `+name` and `-name` entries | Each of the four with no entry yet |
| Any plain name, such as `read` | Only `+codemode` |

LGTM does not add a tool that you already list as `name`, `+name`, or `-name`.
`-builtin:codemode` in `extensions` stops only `+codemode`; the other three follow
the table. Existing Pi settings get the same merge on refresh while the LGTM hook
is present. A removed settings file stays removed after migration. Earlier LGTM
releases wrote `["+codemode"]`; refresh adds the other three to that list.

To check the change:

1. Run `lgtm refresh`.
2. Open the two global `AGENTS.md` files. Check their managed sections.
3. Open the Pi settings file. Check `defaultTools` for the four entries.
4. Restart Pi, or use `/reload` to load the changed files.

To opt out of one tool, add `-name`, such as `-grep` or `-codemode`.
Project init and refresh also read `defaultTools` in your global
`~/.pi/agent/settings.json`, without changing it, so they do not add back a tool
that you excluded there:

| Global setting | What a project does not gain |
| --- | --- |
| `-name` | `+name` |
| `[]` | All four entries |
| A list with a plain name | The three tools besides `+codemode` |
| `-builtin:codemode` in `extensions` | `+codemode` |

Other global values have no effect, so teammates without global setup still get
all four. LGTM reads that file through links and past a byte order mark, as Pi
does. A file that is missing, unreadable, or malformed counts as no preference
for tools and packages. LGTM never removes an entry that a project already has.
Pi applies project settings on top of global settings, so a project `+name` that
already exists, or that was added on a teammate's machine, still overrides your
global opt-out. For a certain opt-out, put `-name` in the project
`.pi/settings.json`.

To stop all additions, set `[]` in each file that LGTM manages. In Pi, `[]`
disables all built-in tools. A project `[]` alone does not cancel global `+name`
entries. A list with a plain name gets only `+codemode`; add `-codemode` to stop
that. In a project file, a plain-name list replaces the global selection.

To stop guidance refresh, remove the LGTM-managed section after migration. Keep
your personal text. To restore setup, run `lgtm init -g` again. Explicit tool
opt-outs remain in force; remove them yourself before setup if you want those
tools enabled again.

A refreshed hook is not proof that every Pi version or tool is supported. If Pi
still reports an unverified hook, check its runtime evidence. Do not remove the
warning or mark the hook verified without that check. In particular, codemode
calls are not a new claim of verified LGTM enforcement.

## User guide: subagent worker tools

The bundled `worker` role of `pi-subagents` has a fixed tool list, so it lacks
codemode, language-server, and web tools. Project Pi init and refresh add this to
`.pi/settings.json`. Global settings do not get it:

```json
{
  "subagents": {
    "agentOverrides": {
      "worker": { "tools": "inherit" }
    }
  }
}
```

With `inherit`, the worker gets the built-in tools that `defaultTools` selects.
A background worker also loads your extensions. Only `worker` changes; read-only
roles keep their limits.

To opt out, give the worker your own list in the project file, for example:

```json
{
  "subagents": {
    "agentOverrides": {
      "worker": {
        "tools": ["read", "grep", "find", "ls", "bash", "edit", "write"]
      }
    }
  }
}
```

Do not remove the entry: the next init or refresh adds it again. LGTM leaves any
existing project `worker` entry unchanged.

LGTM adds the entry only when it can see that nothing you configured is
affected. When unsure, it adds nothing. For example, it adds nothing when:

- `defaultTools` in either file is `[]`, has a plain name, or removes one of
  `read`, `grep`, `find`, `ls`, `bash`, `edit`, or `write`;
- a global or provider `worker` override has any key besides `description`,
  `model`, `defaultProvider`, `fast`, `thinking`, or `tools: "inherit"`, or the
  project has a provider `worker` override;
- `subagents.disableBuiltins` is `true`, or `subagents.agentScanDirs` is set;
- you may have your own `worker` agent in `.pi/agents`, `.agents`,
  `~/.pi/agent/agents`, or `~/.agents`, or one of these cannot be fully read;
- your global settings exist but cannot be read, or `HOME` is not set.

LGTM checks only at init and refresh, and does not remove an `inherit` that is
already there. So once the entry exists:

- a later `disableBuiltins: true` no longer disables `worker` in that project;
- later `defaultTools` limits apply to the worker;
- a custom `worker` created later is affected until you edit the project entry.

It also adds nothing when `PI_CODING_AGENT_DIR` or
`PI_SUBAGENT_EXTRA_AGENT_DIRS` is set and not empty, or when a global
`subagents`, `agentOverrides`, or `agentOverridesByProvider` value is not an
object. It does not inspect agents that ship inside installed npm packages or
nested agent directories. Pi applies a project override over a global one, field
by field, so the entry also overrides the settings of a teammate whose machine
differs from yours.

MCP tools are separate. With Pi's built-in MCP, a child gets only the tools that
`mcp:` selectors name in its `tools` list, such as `mcp:my-docs/get-item`. An
`inherit` worker does not get them. To give it MCP tools, replace `inherit` with
your own list that includes those selectors. The `pi-mcp-adapter` package has
different rules; see the `pi-subagents` agent documentation, "MCP tools".

Two things were seen with Pi 1.10.0 and pi-subagents 0.90.0:

- `mcp:<server>` gives the worker that server's tools as direct tools. It does
  not give it `list_mcp_resources`, `list_mcp_resource_templates`, or
  `read_mcp_resource`.
- If the tools of a selected server do not register in the worker, the worker
  fails to start, and the error names the missing tool. This happened with the
  CodeGraph server, which worked in the parent session. The cause is not known.

## Jev advisory tools and request privacy

Managed project/global init includes six advisory Jev tools, exposed through
native codemode. Startup makes no classifier call and needs no extra key. Explicit
judgments use Pi's native OpenRouter `~typesafe/jev-latest` classifier and its
existing auth. Missing APIs, model, or provider return `unavailable`; deterministic
check results are unchanged, and development tools are not vetoed.

### Breaking draft API change: file references

The repaired API ships in **v0.13.0**. Earlier PR drafts
accepted inline excerpts, questions, claims, and state. These inputs now use a
bounded JSON request file. Only `requestPath` and the documented boolean controls
belong in tool arguments. Review flags still use an empty argument object.

**Why:** Pi records nested tool arguments before a tool runs. Redacting a result
or an `lgtm-jev` entry cannot remove an earlier argument record. With a valid
reference call, that record contains a path and controls, not the request body.
Pi can still record malformed inline arguments before Jev rejects them. Do not
put private data into any tool argument, including `write.content`, a command
literal, or a codemode script literal.

Prepare request files in an owner-approved editor or with a local command that
reads an approved file and writes JSON **without printing its contents**. Do not
copy raw logs through a model-facing tool result to build a request. Keep private
request files out of Git, give them owner-only permissions, and delete them when
finished. File references do not erase earlier logs or protect files left on disk.

Request files must be workspace-contained, regular, single-link UTF-8 files of at
most 32 KiB and 1,500 lines (a trailing LF counts as another line). Symlinks, private locations, prohibited paths, changed reads, malformed
JSON, and missing native read permission are rejected. Reads pass through Pi's
governed `read` path. The JSON body must match the selected tool's schema. The owned read-result hook
must be active in an initialized project; missing or changed read metadata fails
closed. A path digest observes the executed read arguments, not an unforgeable
authority token. Cooperative path redirects are rejected rather than followed
with a raw read of the original path.

| Tool | JSON request body | Outer controls |
| --- | --- | --- |
| `lgtm_jev_files` | `paths`, `questions` | `preview` |
| `lgtm_jev_scope` | `scope`, `claims`, optional `revision` | none |
| `lgtm_jev_triage` | `command`, `exitCode`, `excerpt`, optional `cwd`, `finding` | `allowSend` |
| `lgtm_jev_compaction` | optional `changedPaths`, `unfinished`, `constraints`; at least one item | none |
| `lgtm_jev_untrusted` | `source`, `excerpt` | `allowSend` |

`preview` and `allowSend` are not JSON-body fields. Body text cannot grant upload
permission. Redaction is a conservative heuristic, not proof that arbitrary
source has no secrets. It handles quoted JSON credential names, common config
assignments and token forms, emails, home paths, and IPs. Private-key blocks are
rejected. Common credential files such as `.npmrc`, `.netrc`, `.aws/`, and
`.ssh/` are denied. Unknown formats can escape a heuristic: review selected
inputs before sending them. Results do not create permission or verification. Jev keeps at most 64 active or
settling invocation IDs; overload returns `advisory_busy` without a new request.
Owned nested native errors are replaced with fixed text before Pi's error
journal sees them, including late errors after advisory cancellation. Deterministic
post-tool checks still run. Normal tool calls outside Jev are unchanged. Native
events or other trusted in-process extensions can still observe data; this is
not a sandbox against extensions or same-user filesystem changes.

## Jev file questions

Put one to eight `paths` and one to four typed `questions` in the request file.
For example, an approved request can contain:

```json
{
  "paths": ["src/checks/auth.rs"],
  "questions": {
    "lexical_check": {
      "type": "bool",
      "instructions": "Does this file check lexical signals rather than prove runtime authorization?",
      "criteria": {"true": "Lexical review signals", "false": "No such check"}
    }
  }
}
```

Use the path to that file, not its contents:

```js
const preview = await tools.lgtm_jev_files({requestPath: "advice-request.json", preview: true});
text(preview);
const judged = await tools.lgtm_jev_files({requestPath: "advice-request.json"});
text(judged);
```

Each source file is at most 16 KiB and 1,500 lines. The batch source budget is
64 KiB. File judgments have five-second deadlines inside a twenty-second total
budget, including request loading. Files are read sequentially, with at most one
classifier call per file. Preview reads its request file, but checks only metadata for selected source
files. It reads no selected-source bytes and makes **zero classifier calls**.
Its call/byte counts and eligibility labels are estimates, not content or native
read-permission proofs.

The tool rejects private/credential-bearing content and unsafe or filtered reads.
It consumes only final governed text, never raw source snapshots or a discarded
field. If a guidance hook adds text and Pi drops `structuredContent`, Jev can use
a complete visible text block whose SHA-256 matches the read binding. It does not
combine blocks, strip guidance, or recover removed text. Replaced structured text,
changed bindings, and removed or altered file blocks still fail closed. This
applies to request files and selected source files. Metadata changes cause `stale` or unavailable outcomes.
Metadata checks are not byte-identity or race-proof guarantees. Bool answers retain probabilities. Choice labels outside the offered
criteria become explicit no-match. Scores are finite expected level indices in
`[0, criteria.length - 1]`, including fractional values such as `1.5`.
Malformed, missing, or out-of-range answers are unavailable, not negative matches.

Results contain typed judgments, safe question IDs/types, file metadata,
coverage/status, and reported usage. `hashKind: "governed_output"` labels the
SHA-256 of the authorized returned text, not a proven on-disk file hash;
`coverage: "governed"` makes that scope explicit. They do not contain source or rubric bodies.
Use ordinary reads before editing or quoting. Request files and chosen source
files can contain sensitive data that heuristics cannot recognize; approval of
the input remains the caller's responsibility.

### Replay and coverage checks

`tests/fixtures/pi/jev_replay_corpus.json` retains the hand-labeled public-source
corpus and rubric `lgtm-pi-jev-replay-v1`. The offline preflight uses a scripted
provider to check transport, bounds, stale input, hostile-text handling, and
typed results. It is marked `semanticQuality: "not-evaluated"`; scripted agreement
is not classifier accuracy. The older live result in
[the replay record](../jev-replay-results.md) is historical evidence, not a fresh
live verification of the reference-input API.

Run `cargo test --test jev_pi` for generated-extension integration checks. Run
`node scripts/jev-coverage.cjs` with Node 24 and Rust installed to measure the
original JS fragments, plus checkpoint integration. The loader verifies each
rendered fragment byte-for-byte, then executes it under its original source
filename. Node type stripping retains the checkpoint TS source filename for
measurement. Pinned c8 writes real LCOV to `target/jev-coverage/lcov.info`.
Coverage includes the `jev*.js` templates and `checkpoint.ts`, including
unexecuted files. The 80% line and branch thresholds remain unchanged. CI imports
that report into SonarCloud; fixture files are classified as tests, not
production sources. No coverage exclusions or fabricated counts replace missing
execution.

A live replay needs separate owner approval and a bounded call/cost budget.
Record source identities, model alias/version, failures, abstentions, elapsed
time, and actual cost. Compare against grep or CodeGraph. No advantage over grep
is claimed by the old small corpus, and no paid replay runs during init or tests.

## Jev diff review flags

`lgtm_jev_review` uses fixed read-only Git calls through Pi's native Bash tool.
It validates complete structured output and a separate NUL-delimited name list.
It disables rename detection and external/text-conversion drivers for both Git
operations, so old private rename endpoints remain visible. It checks the path
list again after reading the patch. Truncated native output,
changed path lists, private paths, and recognized sensitive content are rejected
before classification. A clean worktree makes no classifier call.

```js
text(await tools.lgtm_jev_review({}));
```

Input is capped at 200 files and 192 KiB of complete diff before the UTF-8-safe
48 KiB clip. Clipping is reported as partial coverage. Hunk text is never used
as returned filename metadata. Four independent flags cover auth/permissions,
data loss, public interfaces, and state/concurrency complexity. There is no
aggregate risk score. Missing answers remain unknown. These flags never change
a gate, grant permission, or create passed-command evidence.

## Jev scope and claim advice

A scope request file holds a 512-character `scope`, one to eight bounded
`claims`, and an optional 40-hex `revision`. The tool reads the revision and
complete NUL-delimited changed paths through native Bash. It rejects private or
incomplete path lists and bounds the list to 200 paths.

```js
text(await tools.lgtm_jev_scope({requestPath: "scope-request.json"}));
```

A revision mismatch is `stale`; no changes is `empty`. Both make zero classifier
calls. Per-claim verdicts are supported, unsupported, contradicted, unclear,
missing, or invalid. These are advice, not verification. Automatic completion
does not inspect claims; use actual command results as evidence. Claim and scope
bodies are not returned.

## Jev diagnostic triage

A triage request file holds `command`, integer `exitCode`, and an already-minimized
`excerpt`, plus optional `cwd` and `finding`. The tool reads that request file,
not a full log. It redacts metadata and excerpt before the 8 KiB byte clip.
Private keys in any field reject the request, including preview.

```js
text(await tools.lgtm_jev_triage({requestPath: "triage-request.json"}));
// Send only after the owner has approved the selected input and preview.
text(await tools.lgtm_jev_triage({requestPath: "triage-request.json", allowSend: true}));
```

Only outer `allowSend: true` permits a classifier call. Preview and advice return
safe facts, counts, clipping information, and a bounded cause category: code,
tool, environment, or unknown. They do not return the excerpt or suggest/apply a
repair. Unavailable advice does not prevent normal log inspection.

## Jev compaction advice

A compaction request file contains bounded `changedPaths`, `unfinished`, and
`constraints` lists. It reads no transcript and cannot compact anything.

```js
text(await tools.lgtm_jev_compaction({requestPath: "compaction-request.json"}));
```

The result contains a recommendation and a sanitized preservation checklist.
Private-key state is rejected. Missing answers remain partial or unavailable.
Use Pi's own `/compact`; its summary format, cut safety, settings, and tool/result
pair handling stay in control.

## Jev untrusted-output advice

An untrusted request file holds bounded `source` and `excerpt` fields. Both are
sanitized before preview, transport, return, or optional session metadata.
Private-key content in either field is rejected. The excerpt is clipped to
8 KiB on a UTF-8 boundary, with provided/inspected coverage reported.

```js
text(await tools.lgtm_jev_untrusted({requestPath: "untrusted-request.json"}));
// Send only after reviewing the selected input and redacted preview.
text(await tools.lgtm_jev_untrusted({requestPath: "untrusted-request.json", allowSend: true}));
```

The result has a suspicious flag and an instruction-injection, exfiltration,
benign-quoting, or unclear category. **This is not a security boundary.** A clean
inspected span says nothing about unseen text. Advice never overrides trusted
instructions, permissions, or deterministic checks. No raw excerpt is returned.

## Answer caching for explicit advisory tools

The six explicit advisory tools do not cache answers.
No persistent answer cache ships. The decision rule is measurement first: caching is
only justified when repeat queries of the same identity actually reuse answers
enough to beat the cost and risk it adds. The offline preflight makes no live
calls by design, and the live replay has no measured repeat reuse, so there is no
net benefit to claim. Adding storage now would create stale-answer risk for a
cheap decision without evidence.

If a future live replay shows real reuse, a cache may be added only with a
bounded, private design: identity covers the exact input, questions, provider and
model, policy, and source freshness; a moving alias like `~typesafe/jev-latest`
must resolve to a concrete version before reuse; errors are never cached as
negative judgments; expiry and size limits are enforced; corrupt state fails
closed; and cancellation never writes. Do not add a database or service to cache
these decisions.

## Finding approval capability

The `lgtm-pi-finding-approval` protocol and commit authorization machinery are
removed. There is no native confirmation, staged commit assessment, or second
assessment after notice presentation. Legacy veto or approval responses are
diagnosed and ignored; they cannot become permission to block a tool.

Advisory notices still use `lgtm-pi-heuristic-notices` version 1. The LGTM
extension shows them itself. A notice does not approve an operation, change a
failed check, or create verification evidence. Each tool event makes one bounded
observer request, not an authorization transaction.

The bounded runtime identity helper remains because explicit Jev requests need
to bind approved data to the installed extension and executable. Removing a
commit gate does not permit private files to bypass those read and privacy checks.

## Explicit source-check scope

The bounded full-repository source scan preserves `.pi/extensions/`,
`.pi/settings.json`, and `.pi/pi-lsp.json`. It excludes only the known runtime
subtrees `.pi/orca-recovery/`, `.pi/subagents/`, `.pi/subagent-output/`,
`.pi/npm/`, and the root `.killer-whale/`. A real source-path limit remains a
source-scan failure; it is not reported as aggregate-budget expiry.

A failed required command is not a heuristic notice. Inspect the failure, repair
its cause within the approved task, and rerun the check; do not ask for a waiver
instead. An explicit check also reports incomplete containment as unverified: a
command can exit successfully while a child process, even an unreaped zombie on
Linux, remains. Passing tests alone do not prove that nothing was left behind.
Ask the owner only when a repair needs new authority or a product decision.

## Path-scoped guidance

For a verified built-in `read` result, the Pi extension validates the result
shape, safely resolves the path against the event cwd, verifies repository
containment, and forwards only the normalized path and session identity to the
shared M20 path-injection service. The service performs frontmatter matching,
body extraction, ordering, bounds, and persistent per-session deduplication.
Matching bodies are returned as additional text after the original `content`
array; `details`, `isError`, and `usage` are preserved. Malformed results,
unsafe paths, and degraded shared state remain bounded unverified outcomes.
This path is guidance only and does not change tool input or enforcement results.

Pi cannot provide verified context before a direct `edit` or `write` call through
the current event contract. LGTM does not veto that call, but path-scoped
guidance remains unsupported/unverified for that direct-first-edit case.
A preceding `read` is the supported guidance path.

The supported built-in input paths captured by the fixture are:

| Tool | Required input | Optional input |
| --- | --- | --- |
| `read` | `path` | `offset`, `limit` |
| `bash` | `command` | `timeout` |
| `edit` | `path`, `edits[].oldText`, `edits[].newText` | none |
| `write` | `path`, `content` | none |

## Live rule-loading checklist

Every step below is **pending**. Use an isolated Pi profile and a throwaway Git
repository. Do not copy credentials or change your normal profile. For each step,
record the LGTM and Pi versions, the `@the-forge-flow/pi-rules` version, and which
rule files the session shows as loaded. A model's claim that it read a rule is not
evidence, and a login failure proves nothing about support.

Run `lgtm init` once in the repository, and use a fresh session for each file.

| Open | Expect from `.claude/rules/` | Expect from `.claude/rules/patterns/` |
| --- | --- | --- |
| `src/lib.rs` | `rust.md` | `rust.md` |
| `src/app.ts` | `typescript.md` | `typescript.md` |
| `src/app.py` | `python.md` | `python.md` |
| `src/state/store.rs` | `rust.md`, `state-and-concurrency.md` | `rust.md` |
| `README.md` (control) | None of the files above | None of the files above |

Rules that apply to every file, such as `security.md`, can load for the control
too.

- [ ] **Rule and pattern origins (pending):** read each file in the table and
  record the path that each rule was loaded from. Keep what the
  `@the-forge-flow/pi-rules` package loads apart from the text that the LGTM
  extension adds to a `read` result; one does not prove the other.
- [ ] **Neutral control (pending):** read the root `README.md` and expect no
  language, pattern, or state rule from the table.
- [ ] **No package warnings (pending):** in every session, expect zero
  deprecated-`globs` warnings and zero parse errors from
  `@the-forge-flow/pi-rules`. The rule files keep `globs` for Antigravity and
  `paths` for Pi.

The [Antigravity checklist](antigravity.md#live-verification-checklist) and the
[Claude Code checklist](claude.md#live-rule-loading-checklist) cover the same
installed files.

## Deferred claims

M23.2 does not claim a hard Stop gate, provider payload coverage, or interception
of custom/MCP/overridden tools. M23.7 does not claim direct pre-execution
path-scoped context for `edit` or `write`; a preceding verified `read` result is
required. The `agent_settled` notification writes current Pi enforcement evidence
through the existing evidence JSONL path; `agent_end` and Stop remain
non-blocking. The adapter preserves original `tool_result` fields and fails open
with an explicit unverified marker when provenance, schema, trust, runtime
loading, or shared guidance state is not proven.
