# JEV Auto retirement

The automatic JEV Auto router and its gates helper are retired. LGTM no longer
ships them, and init, update, and refresh never install them. They made one
classifier request before each model step. That no longer happens once the
installed copies are gone and Pi is reloaded.

The six manual `lgtm_jev_*` advisory tools are unchanged. See
[Jev advisory tools](adapters/pi.md#jev-advisory-tools-and-request-privacy).

Heuristic notices used to pass through the router. The LGTM Pi extension now
shows them itself, each distinct set once per session, and records review
notices as `lgtm-heuristic-notices` session entries. They still cannot block a
tool.

<a id="install-and-verify-without-a-release"></a>

## Install and verify

There is nothing to install. `lgtm init`, `lgtm refresh`, and `lgtm update` back
up and remove the copies that LGTM shipped in v0.14.0 to v0.16.0. These releases
all shipped identical files. Both layouts under `~/.pi/agent/` are covered:

- `extensions/jev-auto/index.ts` and `extensions/jev-auto/jev-auto-gates.ts`
- `extensions/jev-auto.ts` and `extensions/jev-auto-gates.ts`

Only an exact content match proves that a file is LGTM's. Backups go to
`~/.local/state/lgtm/jev-auto/retired/`, named `index.<sha256>.bak` and
`gates.<sha256>.bak`. Older backups in `~/.local/state/lgtm/jev-auto/legacy/`
are not touched. An emptied `extensions/jev-auto/` directory is removed; if that
fails, the command says so and still succeeds.

The install receipt, `~/.local/state/lgtm/jev-auto/receipt.json`, stays. LGTM
v0.14.0 to v0.16.0 reads a receipt without router files as a deliberate removal
and does not reinstall the router. An older `lgtm` binary that has no such
receipt can reinstall it, so update every copy of `lgtm` on the machine.

`lgtm refresh` and `lgtm update` retire the router only after the registered
installations refresh successfully. If that refresh fails, the router stays in
place until the next successful one.

To preview, run `lgtm init --dry-run`. It lists what would be retired and writes
nothing. `lgtm update --check` also retires nothing.

After retirement, run `/reload` in every open Pi session. An open session keeps
the router it already loaded. A repeat run finds nothing to retire.

## Preserved copies

Edited, linked, unreadable, or otherwise unproven copies stay in place and are
reported. If either file of a pair is unproven, both files of that pair are
kept. A kept pair that still has its entry point (`index.ts` or `jev-auto.ts`)
may still make automatic provider requests. To stop that, move it out of the
extensions directory and run `/reload`.

Other files in `extensions/jev-auto/` are left alone.

## Errors

An error from retirement says that remaining copies may still make automatic
provider requests. Fix the cause and run `lgtm refresh`.

- **Something else is at a backup name.** Nothing is retired. Move that entry
  away.
- **Permissions, or a linked state directory.** The command stops if it cannot
  write its backups under `~/.local/state/lgtm/jev-auto/retired/`, including
  when a directory on that path is a link. Nothing is retired. It also stops if
  it cannot move a router file out of its directory.
- **Partial retirement.** If some files were already retired when the error
  occurred, the message names them and the backup directory. Run `/reload`.
- **A file changed during retirement.** The changed file is not removed. Retry
  after the other writer finishes. If it could not be put back, the message
  gives the path under `~/.pi/agent/` where it was kept.

`lgtm update` has already installed the new binary when any of these happens;
run `lgtm refresh` to see the details.

## Going back

Copy the saved files to their original names, then run `/reload`. Recreate the
`jev-auto/` directory first if you used that layout. An exact copy is retired
again on the next `lgtm init`, `lgtm refresh`, or `lgtm update`. A copy with any
edit, such as an added comment line in one of the two files, is preserved. That
is how to keep the router deliberately.
