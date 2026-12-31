# LGTM

`lgtm` adds engineering guidance, edit feedback, and on-demand checks to agent workflows. Automatic hooks observe work; they do not deny tools, intercept commits, or block completion.

**Observer-only hooks start with v0.15.0.** Run `lgtm update` to upgrade the
binary and refresh registered managed hooks, then reload or restart running
agents. Editing this checkout alone does not change installed hooks.

The current release supports Python, TypeScript/JavaScript, Rust, Go, shell,
Terraform, JVM, C#, C/C++, SQL, and mixed repositories. The v0.17.0 binary is
available for x86_64 Linux only. There is no macOS archive for this version.

## Quick Install

x86_64 Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/tcbuilds/lgtm/main/scripts/install.sh | sh
lgtm --version
```

This downloads the latest release, verifies its SHA-256 checksum, and installs `lgtm` to `~/.local/bin`. Add that directory to `PATH` if needed:

```bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc # or ~/.zshrc
```

To install from source instead, use Rust:

```bash
cargo install --git https://github.com/tcbuilds/lgtm
```

## Initialize a Project

From the repository you want to set up:

```bash
lgtm init
lgtm doctor
```

One `lgtm init` sets up Claude Code, Pi, and Google Antigravity together:

| Path | Purpose |
| --- | --- |
| `.lgtm/`, `.gitignore` | Project configuration, and an ignore rule for local evidence |
| `.claude/rules/` | The one rule catalog that all three agents share: 34 files, eight of them in `patterns/` |
| `.claude/settings.json` | Claude Code hooks |
| `.pi/` | The Pi extension, package settings, and language-server routes |
| `AGENTS.md` | A compact LGTM block; your own text stays |
| `.agents/rules.json` | Points Antigravity at `.claude/rules/` |

**This default is newer than v0.17.0.** In v0.17.0 and earlier, `lgtm init` sets
up Claude Code only, and `--agent antigravity` does not exist.

Init checks every selected file before it writes. Malformed JSON, a symlinked
destination, or a file over the size limit stops it with no project changes. The
files are then written as one batch, and a failed write restores the files already
replaced. This does not protect against a crash or power loss in the middle.
Running init again changes nothing when everything is current.

Existing settings are kept. In `.claude/settings.json`, init also merges the
official LSP plugin enablement and protected-file permission entries; explicit
user plugin disablement and unrelated permission rules remain unchanged.

`lgtm doctor` shows any optional checking tools you still need to install, including `gitleaks`, `ruff`, and `semgrep`. It also scans the repository's bounded workspace tree and reports advisory, repository-relevant language servers (such as `rust-analyzer`, `gopls`, or `clangd`). These recommendations never run a server or install anything; missing servers do not affect the doctor's successful exit. Doctor also reports whether the commands Pi relies on and each server in `.pi/pi-lsp.json` can be found; it cannot verify what a running session is able to call. JVM projects receive a coarse Java/JVM recommendation and may need a separate Kotlin language server.

Init keeps an empty `.lgtm/execpolicy.json` compatibility marker. Existing files
are preserved, but LGTM no longer uses their command or path lists to deny work.
Host-agent permissions and sandbox settings remain separate and unchanged.

Commit the generated configuration and hook wiring when it is ready.
Future sessions receive guidance and advisory edit feedback. Commits use ordinary
Git commands, without an LGTM approval transaction or special shell syntax.
See the [Claude adapter](doc/adapters/claude.md),
[Pi adapter](doc/adapters/pi.md),
[Antigravity guide](doc/adapters/antigravity.md), and
[observer-hook decision](doc/adr/0017-observer-hooks-and-explicit-checks.md).

### Choose what to install

| Command | Full setup | With `--rules-only` |
| --- | --- | --- |
| `lgtm init` | Everything in the table above | `.claude/rules/`, `AGENTS.md` block, `.agents/rules.json` |
| `lgtm init --agent claude` | `.claude/rules/`, `.claude/settings.json` | `.claude/rules/` |
| `lgtm init --agent pi` | `.claude/rules/`, `.pi/`, `AGENTS.md` block | `.claude/rules/`, `AGENTS.md` block |
| `lgtm init --agent antigravity` | `.claude/rules/`, `.agents/rules.json` | The same two |
| `lgtm init --agent codex` | `.codex/hooks.json`, every standard in `AGENTS.md` | Every standard in `AGENTS.md` |

- Each full setup also writes `.lgtm/` and the `.gitignore` rule. `--rules-only`
  writes neither, and no hooks, settings, or extensions.
- Codex is set up only when you ask for it.
- `--dry-run` lists the planned files without writing. It works with every
  command in the first column and with `-g`, but not with `--rules-only`.
- `-g` cannot be combined with `--agent` or `--rules-only`.

**Personal files.** Every successful init also handles files in your home
directory: it installs the Pi checkpoint extension at
`~/.pi/agent/extensions/lgtm-checkpoint.ts` unless you have your own, records the
installation under `~/.local/state/lgtm/` for later updates, and retires the old
JEV Auto router. A dry run does none of this.

**Hooks observe only.** Claude Code, Pi, and Codex hooks never deny a tool.
Antigravity gets guidance and no LGTM hooks.

**Editing installed rules does not change checks.** Agents read the files in
`.claude/rules/`, but LGTM's checks use the policy compiled into the binary. See
[ADR-0013](doc/adr/0013-rule-files-as-single-source.md).

### Pi setup

Pi init writes the LGTM extension under `.pi/extensions/`, merges unpinned Pi package defaults into `.pi/settings.json`, and merges language-server routes into `.pi/pi-lsp.json` for the shipped servers whose commands are on `PATH` (run `lgtm refresh` inside the project after installing one; with none installed, init does not create the file). The defaults include web search, GitHub PR status, and goal support. Init and refresh remove only the exact old version pins shipped by LGTM; other package versions, package filters, settings, timeouts, and named server routes are preserved. Run `pi update --extensions` to download newer packages; `lgtm update` changes declarations, not installed npm packages. After the project is trusted, Pi loads the extension and installs missing configured packages through its normal package flow. Language-server executables are not installed by LGTM or pi-lsp; use `/lsp` and `lgtm doctor` to identify missing commands.

The automatic JEV Auto router that earlier releases installed is retired. Init, update, and refresh no longer install it; they back up and remove the copies LGTM shipped. The manual `lgtm_jev_*` advisory tools are unchanged. See [JEV Auto retirement](doc/jev-auto.md).

Pi packages and project extensions execute with the user's permissions. Review the generated files before trusting the project.

### Backups and rollback

Init and refresh replace a shipped rule file that you edited, and first save your
version beside it as `<rule>.<sha256>.bak`. Files with your own names are kept, and
so is an existing Codex `AGENTS.md`. Put lasting changes in a file of your own.

To roll back, remove only what LGTM added:

- its hooks in `.claude/settings.json`;
- `.pi/extensions/lgtm.ts`, and its package and server entries in `.pi/`;
- the block between the `lgtm-pi-guidance` markers in `AGENTS.md`;
- its two entries in `.agents/rules.json`, or the whole file if LGTM created it.

Do not delete a JSON file that also contains your configuration. Keep
`.claude/rules/` while any agent uses it. Reload running agent sessions afterward.
While the project is still registered, refresh can add removed entries back to a
JSON file that remains; the [Antigravity guide](doc/adapters/antigravity.md#backups-and-rollback)
explains how to stop that.

## Initialize All Harnesses Globally

Install every harness supported by this LGTM build under your home directory:

```bash
lgtm init -g
```

Global init writes or merges `$HOME/.claude/settings.json`, installs the rule
documents under `$HOME/.claude/rules/`, writes or merges
`$HOME/.codex/hooks.json`, and adds an LGTM-managed section to
`$HOME/.codex/AGENTS.md` and `$HOME/.pi/agent/AGENTS.md`. It installs the Pi
extension and default tools under `$HOME/.pi/agent/`, and points Antigravity at
the home rules through `$HOME/.gemini/config/rules.json`. Existing hooks,
settings, and instruction text are preserved.

The Antigravity part covers path-scoped rules only, and its discovery in a live
session is [not verified yet](doc/adapters/antigravity.md#personal-scope).
Global init does not create repository `.lgtm` configuration; run normal `lgtm init`
inside each repository that needs project commands, overrides, or execpolicy.

Preview global writes without changing files with `lgtm init -g --dry-run`.
Codex requires reviewing changed command hooks through `/hooks` before they run.

## How the Hooks Work

The `lgtm` binary provides guidance, observations, and explicit checks. It is not a background service.
The repository's `.claude/settings.json` tells Claude Code when to start it:

```text
Claude event
    ↓
.claude/settings.json hook
    ↓
lgtm hook <event>
    ↓
select relevant rules → guide the agent → observe changes → report findings
```

At the start of a session, LGTM gives the agent a small permanent contract.
When you submit a task, it selects only the relevant standards and sends a
compact MUST/REVIEW packet before coding begins. Before a tool call, it records
a baseline when possible. After edits, fast checks can return advisory feedback.
A commit attempt does not run repository verification or ask for LGTM approval.
Stop and subagent-stop only report that no completion checks ran.

Request verification when you need it:

```bash
lgtm check --tier full
```

Actual error-level failed checks return exit 2. Operational errors return nonzero.
Unavailable checks remain `unverified`, not passed; an exit-0 result alone does
not prove every check ran. Host permissions and optional owner-configured CI or
Git hooks can impose their own requirements.

### Markdown lint

An explicit full check (`lgtm check`, or `lgtm check --tier full`) also runs
[markdownlint-cli](https://github.com/igorshubovych/markdownlint-cli) over the
repository's `.md` and `.markdown` files. Fast and targeted checks and the agent
hooks never run it. Install it with `npm install -g markdownlint-cli`.

Findings are warnings: they do not change the exit status, and no file is edited.
Files that Git ignores, symlinks, and the directories the other checks exclude
are left out, and `--workspace` limits the files to that workspace's root. The
repository's markdownlint configuration and `.markdownlintignore` apply.
markdownlint silently ignores a malformed configuration file and uses its default
rules. When the ignore file excludes every selected file, the result is
`not_applicable`. Submodules and nested Git repositories are not covered. A
directory that is not a Git repository, a missing command, a timeout, or any
other incomplete run is reported as `unverified`, not passed. To turn the check
off, add `"markdown-lint"` to `disabled_rules` in `.lgtm/config.json`.

### A concrete prompt

Imagine you send this to Claude Code:

```text
Fix the timeout bug in src/api/orders.py. Add a regression test, keep the
request bounded, and run the relevant checks before you finish.
```

LGTM does not paste every rule file into the conversation. It classifies the
words `fix` and `timeout` as a bug-fix task, notices the Python file, and
selects the small set of rules about regression tests, external-call timeouts,
error handling, and verification evidence. The agent receives a
compact packet like this (simplified):

```text
Detected task intent: bug-fix.

MUST: Add a regression test that fails before the repair and passes after it.
MUST: Bound the external request with a timeout and cancellation path.
MUST: Do not claim checks passed without current evidence.
REVIEW: Keep the change small and preserve unrelated user edits.
```

The packet guides the agent before it writes code. Post-tool findings are
observations, not permission decisions. An explicit check records what it
actually ran; the agent's promise is not evidence that a check passed.

### Full lifecycle, step by step

```mermaid
flowchart TD
    A[Session starts] --> B[Provide guidance]
    B --> C[User submits task]
    C --> D[Select relevant policy]
    D --> E[Tool requested]
    E --> F[Best-effort baseline and tracking]
    F --> G[Host permissions control tool execution]
    G --> H[Advisory post-tool findings and evidence]
    H --> C
    C --> I[Agent finishes]
    I --> J[Completion notice: no checks ran]
    K[User or CI requests lgtm check] --> L[Run selected bounded checks]
    L --> M[Record results and return exit status]
```

The five Claude events have different jobs:

| Event | Job | Typical result |
| --- | --- | --- |
| `SessionStart` | Detect the repo and provide the permanent contract. | Context injection |
| `UserPromptSubmit` | Classify intent and inject only relevant policy. | Context injection |
| `PreToolUse` | Record baselines and shell observations when possible. | No LGTM permission response |
| `PostToolUse` | Give advisory feedback and record findings after completed tools. | Nonblocking context |
| `Stop` | Report completion without running checks or verifying claims. | Nonblocking notice |

Evidence is written locally under `.lgtm/evidence/`. It records what ran, its
exit status, touched files, findings, and policy decisions. It is a ledger for
the current repository—not a hidden upload to the lgtm project.

### What LGTM can and cannot prove

LGTM can prove that configured commands ran, that a check found a violation,
and that a matching test file changed when its test-association rule applies.
It cannot prove that a test fully understands new business behavior or that a
subjective design choice is “good.” Those remain review findings. A passing
test suite is evidence that tests passed; it is not proof that the right test
was added.

## Context Efficiency

LGTM avoids pasting the full standards document into every agent turn. A
representative tokenizer benchmark measured these payloads:

| Payload | Tokens |
| --- | ---: |
| Full standards document | 4,263 |
| Session-start contract | 136 |
| Bug-fix Rust policy packet | 518 |
| Feature Rust policy packet | 460 |

That makes the standards portion of a turn about 85–86% smaller: roughly
3,600 tokens saved per prompt. The session contract is sent at session start;
later prompts usually receive only the smaller, task-specific packet. Across a
20-turn session, this can save roughly 70,000–75,000 standards tokens.

These are measured standards-only values using an OpenAI-compatible tokenizer.
Actual total context also includes conversation history, code, and tool output.

For Codex, Git hooks, or CI, run the same checks directly:

```bash
lgtm check --tier full
```

See [the Codex adapter contract](doc/adapters/codex.md) for exit statuses and
platform limits.

[Shell change tracking](doc/shell-change-tracking.md) records script edits, new files,
deletions, and renames without claiming unchanged pre-existing user files. Missing
or ambiguous hook events remain unverified.

PostToolUse provides fast, touched-file feedback. Repository tests, builds,
lint commands, and coverage run only through an explicit check request.
Use `lgtm check --tier fast|targeted|full` to select a tier and `--workspace ID`
to select a configured workspace. No successful result authorizes a later commit.

An optional, owner-installed Git hook can still reject a push. LGTM init does
not install it. If you choose that separate policy, copy
[`scripts/lgtm-pre-push`](scripts/lgtm-pre-push) into a versioned hooks directory
and point Git at it:

```bash
mkdir -p .githooks
test ! -e .githooks/pre-push || {
  echo 'Refusing to replace existing .githooks/pre-push' >&2
  exit 1
}
hook_tmp=$(mktemp .githooks/.pre-push.XXXXXX)
curl -fsSL https://raw.githubusercontent.com/tcbuilds/lgtm/main/scripts/lgtm-pre-push \
  -o "$hook_tmp"
chmod 755 "$hook_tmp"
mv "$hook_tmp" .githooks/pre-push
git config core.hooksPath .githooks
```

Keep the repository CI workflow enabled as the final authority; `git push
--no-verify` can bypass local hooks.

### Automatic upgrades

From v0.12.2 onward, `lgtm update` refreshes **all tracked LGTM-managed output**,
not just the binary: shipped rules, managed guidance, installed Claude/Codex hook
wiring, retirement of LGTM-owned Codex command rules, Pi extensions, and installed Pi package/LSP
configuration. It covers registered project and global installations regardless
of the directory where you run the update. Rules-only installs are tracked too.

It also adopts the Pi installation of the project in the current directory, even
when that project is not registered. To upgrade such a repository, run
`lgtm update`, then `lgtm refresh` inside it, then reload Pi. See [upgrade an
existing repository](doc/adapters/pi.md#user-guide-upgrade-an-existing-repository)
for the ownership checks, skip reasons, and recovery.

Repository policy and command configuration are not redetected or rewritten.
Unrelated settings, custom files, customized Pi extensions, and edited Codex
files are preserved. Edited shipped rule files are backed up before replacement.
Removed files and hook events stay disabled; refresh does not add missing
previously installed hooks. The one exception is that the current project's
absent `.pi/settings.json` and `.pi/pi-lsp.json` are created. Refresh also
retires the old automatic
[JEV Auto router](doc/jev-auto.md). Reload or restart running agent sessions
afterward.

**One-time migration from v0.12.1 or earlier:** after upgrading, run your original
init command once for each existing installation (`lgtm init`,
`lgtm init --agent codex`, `lgtm init --agent pi`, or `lgtm init -g` for global).
Those versions did not track installations. New init and verified Pi session
starts register installations automatically. LGTM does not search your disk for
unregistered repositories. A Pi project with an owned extension can be adopted by
running `lgtm refresh` inside it instead. Future upgrades need no per-repo
reinitialization.

**Opting out:** delete `.agents/rules.json`, a rule file, or the whole LGTM block
in `AGENTS.md`, and refresh leaves it out. Running init again restores it.

**Adding Antigravity to an existing project:** update and refresh never add it.
Run `lgtm init` once, or `lgtm init --agent antigravity` for Antigravity alone.

## Common Commands

```bash
# Check for or install the latest LGTM release
lgtm update --check
lgtm update

# Refresh all tracked managed files after replacing the binary manually
lgtm refresh

# Check that the bundled policy is valid
lgtm compile --validate

# Show the latest verification report
lgtm report

# Show one task from an evidence file
lgtm report --evidence .lgtm/evidence/evidence.jsonl --task TASK_ID

# Create a temporary, audited exception for an eligible rule
lgtm waive --rule RULE_ID --reason "why" --owner OWNER --expires YYYY-MM-DD
```

LGTM reports unavailable checks as `unverified` instead of claiming they passed. Waivers require an owner, reason, and expiration date. Security-critical rules cannot be waived.

## Development

```bash
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo build --locked
```

Read [AGENTS.md](AGENTS.md) for contribution guidelines and [doc/adr/](doc/adr/) for architecture decisions.
