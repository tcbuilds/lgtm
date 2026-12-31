# Google Antigravity guidance

LGTM gives Antigravity the same rule files that Claude Code and Pi read. It adds
one manifest, `.agents/rules.json`, that points at `.claude/rules/`. There is no
second copy of the rules.

**Live status: pending.** LGTM's offline tests cover the files described here.
Whether a running Antigravity session loads them has not been verified yet. See
the [live verification checklist](#live-verification-checklist).

## Scope: guidance only

LGTM installs no Antigravity hooks. There is no `.agents/hooks.json` and no
`lgtm hook --adapter antigravity` command. LGTM does not observe Antigravity
sessions, record evidence from them, or change their permissions. To run the
checks, use `lgtm check` yourself or in CI.

## Commands

| Command | What it writes for Antigravity |
| --- | --- |
| `lgtm init` | Rules, a compact `AGENTS.md` entry, and `.agents/rules.json`, with the Claude Code and Pi setup |
| `lgtm init --agent antigravity` | Rules and `.agents/rules.json`, with the shared `.lgtm/` files and ignore rule |
| `lgtm init --agent antigravity --rules-only` | Rules and `.agents/rules.json` only |
| `lgtm init -g` | Rules under `~/.claude/rules/` and `~/.gemini/config/rules.json`, with the other global setup |

Add `--dry-run` to preview any of these except the `--rules-only` form; the CLI
refuses that combination. `--agent antigravity` never writes `AGENTS.md`,
`.claude/settings.json`, or `.pi/` in the project.

Like every successful init, these commands also handle LGTM's personal files: the
Pi checkpoint extension, the private installation record, and retirement of the
old JEV Auto router.

## The project manifest

A default `lgtm init` writes this content:

```json
{
  "entries": [
    { "path": ".claude/rules", "exclude": ["standards.md"] },
    { "path": ".claude/rules/patterns" }
  ]
}
```

Google documents the manifest in [Rules](https://antigravity.google/docs/rules)
and the search in
[Customization discovery](https://antigravity.google/docs/customization-discovery).
Each directory is scanned one level deep, so `patterns/` needs its own entry.

### One copy of the standards

`standards.md` is the always-on rule. The managed block in `AGENTS.md` carries
the same standards, so loading both would repeat them. LGTM decides as follows:

| Project | `standards.md` in the manifest |
| --- | --- |
| Default init, full or `--rules-only` | Excluded; `AGENTS.md` supplies the standards |
| `--agent antigravity`, `AGENTS.md` has a complete LGTM standards block | Excluded; `AGENTS.md` is not changed |
| `--agent antigravity`, any other `AGENTS.md`, or none | LGTM adds no exclusion; the rule file supplies the standards |

A complete block is one whose text between the LGTM markers is exactly what LGTM
ships. If you edited that text, or `AGENTS.md` holds only your own text, it does
not count. LGTM never removes a `standards.md` exclusion that is already in the
manifest, so check for one if the standards do not load.

`lgtm init --agent pi`, full or `--rules-only`, installs the LGTM block but never
changes `.agents/rules.json`. If a `.claude/rules` directory entry still allows
`standards.md`, the command stops before it writes anything. Run one of these
instead; each also excludes the second copy:

- `lgtm init` for all project surfaces;
- `lgtm init --rules-only` for guidance only.

Or add `standards.md` to `exclude` in every entry for that directory first.

If no such directory entry allows `standards.md`, Pi init warns and continues
when an entry points directly to `.claude/rules/standards.md` or when a
`.claude/rules` entry lists `standards.md` in both `include_only` and `exclude`.
It leaves `.agents/rules.json` unchanged. Check Antigravity for duplicate
standards.

If the manifest is malformed, unreadable, or not a regular file, Pi init
continues with a note and leaves the file alone. A symlink, either
`.agents/rules.json` itself or `.agents`, depends on the command. LGTM never
follows it:

- `lgtm init --agent pi`, with or without `--dry-run`, first searches the
  repository for workspaces. That search stops at any symlink it meets, so the
  command fails before it reaches the manifest check and writes nothing.
- `lgtm init --agent pi --rules-only` does not search the repository. It
  continues with the same note and leaves the link alone.

LGTM never removes an exclusion. If you delete the block from `AGENTS.md`, also
remove `standards.md` from `exclude`, or Antigravity gets no always-on standards.
Refresh does not add the exclusion back while the block is gone.

## Your manifest is kept

If `.agents/rules.json` exists, LGTM adds only what is missing:

- `inherits`, unknown fields, other entries, their order, and duplicates stay.
- An entry that already names a rule directory counts, including spellings such
  as `./.claude/rules/` or the absolute path. LGTM does not resolve links or
  `..` in these paths.
- Your `include_only` and `exclude` values stay. LGTM may append `standards.md`
  to `exclude`, but does not add a second entry to get around your filter.
- A second run changes nothing. When LGTM does change the file, whitespace and
  the order of keys inside an object can change.

Init stops with an error, before it writes any project file, when the manifest:

- is blank, is not valid JSON, or is not a JSON object;
- repeats a key within one object, even one with a different escape, because only
  the last value would survive;
- has `entries` or `inherits` that are not lists of objects with a nonblank
  `path`, or filters that are not lists of strings;
- is a symlink, is under a symlinked directory in the project, or is not a
  regular file;
- is larger than 256 KiB (262,144 bytes), or would be after the merge.

The error names the file and, for a wrong type or a repeated key, that field or
key. It does not print any values.

## Rule files

The 34 files under `.claude/rules/` include eight under `patterns/`. For
Antigravity, each carries a `trigger` and, for path-scoped rules, one `globs`
string without braces. Every shipped file is smaller than 24,000 bytes, so that
Antigravity does not cut it off. See the
[rule file format](../../templates/claude-rules/README.md#frontmatter).

`state-and-concurrency.md` is broader for Antigravity than for the other agents.
Its exact extension list would exceed the size limit, so its 94 patterns end in
`.*`. A file such as `state/README.md` can therefore match. The rule text says
that a name is only a hint and limits the advice to code that owns state or
coordinates work.

Installed rules are guidance. Editing them never changes the policy that LGTM
enforces: that is compiled into the binary
([ADR-0013](../adr/0013-rule-files-as-single-source.md)).

## Personal scope

`lgtm init -g` writes `$HOME/.gemini/config/rules.json`. For a home directory of
`/home/dev`, it contains:

```json
{
  "entries": [
    { "path": "/home/dev/.claude/rules", "exclude": ["standards.md"] },
    { "path": "/home/dev/.claude/rules/patterns" }
  ]
}
```

LGTM writes your actual absolute path, never `~/`. The merge and safety rules are
the same as for a project, except that only an absolute path counts as naming one
of these directories. LGTM keeps a relative entry such as `.claude/rules` as it is
and adds its own two entries.

This scope supplies path-scoped rules only. It excludes `standards.md` so that an
initialized project does not get the standards twice. A project without its own
init therefore gets no always-on LGTM standards in Antigravity; run `lgtm init`
there to add them.

Live discovery of this file is **not verified**. If Antigravity proves not to
support it, use project init.

## Refresh and opt-out

`lgtm refresh` and `lgtm update` maintain registered installations. Projects set
up before Antigravity support do not gain a manifest this way: run `lgtm init` or
`lgtm init --agent antigravity` once.

- **Turn the manifest off:** delete `.agents/rules.json`. Refresh does not create
  it again; a new default or Antigravity init does.
- **Keep your own entries but narrow LGTM's:** add `include_only` or `exclude` to
  its entries. LGTM keeps those filters. If you delete an LGTM entry but keep the
  file, the next refresh of a registered installation adds the entry again.
- **Drop one rule:** delete the file. Refresh does not restore it; init does.

An invalid manifest stops the refresh of that installation before any of its
managed files change. Repair the file and run `lgtm refresh` again.

## Backups and rollback

When init or refresh replaces a rule that differs from the shipped version, it
first saves the old bytes beside it as `<rule>.<sha256>.bak`. The manifest has no
backup because your content stays in it. Keep it in Git.

To restore an edit, copy the backup over the rule. The next init or refresh
replaces that rule again, so keep lasting changes in a file with your own name.

To remove the Antigravity setup:

1. If LGTM created the whole manifest, delete it. Refresh and update will not
   recreate it. If you keep a mixed manifest, back it up first. Check **every**
   `.json` file in `$HOME/.local/state/lgtm/pi-installations/`. Read the JSON,
   not the hashed filename. Match `global: false`, `managed.root` equal to this
   project's resolved absolute directory, and `managed.guidance` containing the
   full absolute path to this project's `.agents/rules.json`. An earlier
   Antigravity record and later Pi, guidance-only or Claude collision records
   can all match. Check all matches, not just records whose `target` is the
   manifest.

   Move **all matching records** to a private backup directory outside the
   registry before removing only the entries or exclusion LGTM added. A
   remaining match can restore them. Keep owner entries and filters. Moving a
   record also stops that record's refresh of the shared catalog and, where
   listed or managed, `AGENTS.md`, Claude hooks, Pi extension, packages and LSP
   settings. Other records or current-project Pi adoption can still maintain
   their own files. If you need both documents, keep the exclusion to avoid
   duplicate standards. Restoring a record or running default or Antigravity
   init can enroll the manifest again.
2. Keep `.claude/rules/` while Claude Code or Pi uses it.
3. In `AGENTS.md`, remove only the block between
   `<!-- lgtm-pi-guidance:start -->` and `<!-- lgtm-pi-guidance:end -->`, and
   only if Pi no longer needs it.

Start a new Antigravity session after any of these changes.

## Live verification checklist

Every step below is **pending**. Use an isolated Antigravity profile and a
throwaway Git repository. Do not copy credentials or change your normal profile.
For each step, record the LGTM and Antigravity versions and which rule files the
session shows as loaded. A model's claim that it read a rule is not evidence, and
a login failure proves nothing about support.

Use a fresh session for each step.

- [ ] **Both directories (pending):** run `lgtm init`, then open `src/lib.rs`.
  Expect `rust.md` and `patterns/rust.md`. Remove the `patterns` entry in a copy
  of the repository; `patterns/rust.md` should no longer load.
- [ ] **TypeScript (pending):** Open `src/app.ts` in a fresh session. Expect
  `.claude/rules/typescript.md` and `.claude/rules/patterns/typescript.md`.
  Record both origins and check for body text without raw YAML.
- [ ] **Python (pending):** Open `src/app.py` in a fresh session. Expect
  `.claude/rules/python.md` and `.claude/rules/patterns/python.md`. Record both
  origins and check for body text without raw YAML.
- [ ] **Language controls (pending):** In a fresh session for each comparison,
  open the root `README.md`. Expect none of the Rust, TypeScript or Python rules
  or patterns. For each matching source file, check that the other two language
  pairs are absent. In a disposable copy remove only the patterns entry and
  repeat each match in a new session. Expect the top rule but not its pattern.
  Record actual origins and any warnings.

  Use the unchanged original for later checks.
- [ ] **One copy of the standards (pending):** expect the standards once, from
  `AGENTS.md`. Remove the exclusion in a copy and compare. Then run
  `lgtm init --agent antigravity` in a new repository and expect them once, from
  `standards.md`.
- [ ] **Filters (pending):** give the first entry both `include_only` and
  `exclude`, and record which one wins.
- [ ] **State rule (pending):** in separate sessions, edit `src/worker.rs` and a
  code file in a nested `state/` directory, such as `src/state/store.rs`. For each,
  expect `state-and-concurrency.md`, complete to its last heading and without raw
  frontmatter.
- [ ] **State rule controls (pending):** open the root `README.md` and `src/lib.rs`
  and expect the state rule not to load. Then open `state/README.md` and record
  what happens: the broader Antigravity pattern can match it.
- [ ] **Personal scope (pending):** run `lgtm init -g` in the isolated profile and
  open a Rust file in a project without `.agents/rules.json`. Expect rules from
  both home directories.
- [ ] **Personal scope control (pending):** delete
  `$HOME/.gemini/config/rules.json` in that profile and open the same file. Expect
  those rules not to load. **Then run `lgtm init -g` again and confirm that the
  file is back.** The next step proves nothing without it.
- [ ] **Both scopes together (pending):** with the personal file restored, open a
  project set up with `lgtm init`. Confirm that both manifests exist, and expect
  the standards once.
