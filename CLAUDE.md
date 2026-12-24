# Rules for agents in this repository

Several agents, on two machines, may work on this repository at the same time. These rules
keep them out of each other's way and keep work from being lost. How the code is put
together: README.md.

## Where to work

- The main checkout stays on `main` and clean. Do not edit files, switch branches or commit
  there. Its `result` is the installed Lumen: run `nix-build` there only on `main`.
- One task = one worktree + one branch, started from a fresh `origin/main`. The branch is just
  `<task>`:

  ```sh
  git fetch origin
  git worktree add <worktrees>/<task>/lumen -b <task> origin/main
  ```

  `<worktrees>` is `~/worktrees` on the laptop and `/mnt/storage/worktrees` on the desktop.
  If the app has already put the session into a worktree of its own (`.claude/worktrees/`),
  stay there and do not make a second one.
- Commit after every finished step and push your own branch; never end a turn with uncommitted
  changes. Unfinished work is a `wip: ...` commit on your branch.
- The repository is public, and so is every pushed branch: no keys, private addresses, machine
  names or emails, in a `wip` commit either.
- Changes you did not make belong to another session or to the user: do not commit, stash,
  restore or delete them. No `git stash` at all: all worktrees share one stash.
- Files move between the machines only through git, never by copying over a checkout.

## Splitting the work

Before the first edit, see what the other open branches touch:

```sh
git fetch origin
for b in $(git for-each-ref --format='%(refname:short)' --no-merged origin/main refs/heads refs/remotes/origin); do
  echo "== $b"; git diff --name-only origin/main...$b
done
```

If your task needs the same places, tell the user and do the tasks one after another, or
land the shared part first as a small task of its own.

- A new screen, dialog or part of the daemon is a new file plus a `mod` line, not another
  hundred lines in a file everybody edits.
- Nearly every feature passes through these files. Only add to them, next to related code; do
  not rename, move or reformat what is there:

  | File | What meets there |
  | --- | --- |
  | `lumen-proto/src/lib.rs` | `Request`, `Item`, `SessionView`, `Snapshot`, `PROTOCOL` |
  | `lumend/src/server.rs` | `handle`: one arm for each request; the work itself goes elsewhere |
  | `lumend/src/core.rs`, `turn.rs` | `State`, `Chat`, `snapshot`, the course of a turn |
  | `lumen-app/src/shell.rs` | `Page`, `Panel`, `Menu`, the fields of `Shell`, `render` |
  | `tests/e2e.py`, `tests/tour.py` | the lists `SCENES` and `FLOWS`; in a conflict keep both sides |

- These are tasks of their own, done while no other branch is open in the same files: a
  refactoring or reformatting of a file above, a new GPUI or nixpkgs revision, a new jcode
  version.
- **`PROTOCOL` gets its number at the merge.** Two branches that both go from 3 to 4 merge
  without a conflict, and then a window talks to a `lumend` that means something else. If you
  changed the protocol, this must print a line after the rebase; if it does not, the number is
  taken, so use the next one (also in `protocol=` in `tests/e2e.py` and `tests/tour.py`):

  ```sh
  git diff origin/main -- crates/lumen-proto/src/lib.rs | grep PROTOCOL
  ```

- Conflict in `Cargo.lock`: take the version from `main` and run
  `cargo metadata --format-version 1 >/dev/null`,
  which adds your dependencies again. Do not merge it by hand.
- After another branch lands, rebase yours at the next step, not at the end.

## Building and running side by side

- Every task builds in a directory of its own with a `target` of its own
  (`CARGO_TARGET_DIR`). Never share `target` or cargo's `build-dir` between worktrees, and never
  sync two branches into one build directory: cargo does not tell them apart and can hand you
  the other branch's binary without a word.
- `nix-build` and `relax` are safe side by side. `nix-build` needs no `target`, and the scenes
  run with its `result/bin`.
- `lumen --demo` keeps one home and one daemon for all builds, so a window from your branch
  would attach to another branch's `lumend`, or stop it. Give each task its own home:

  ```sh
  LUMEN_HOME=~/.local/share/lumen-<task> ./result/bin/lumen --demo
  ```

- Without `--demo` and `LUMEN_HOME`, `lumen` opens the user's real chats and key. Never do that
  from a task branch.
- Stop only your own daemon: `lumen stop` with the same `LUMEN_HOME`, never `pkill lumend`.
- `e2e.py` and `tour.py` make their own homes and may run side by side. Give `tour.py` its own
  folder for the pictures: `/tmp/shots-<task>`.

## Getting into main

Only when the user has asked for it, one branch at a time:

1. `git fetch origin && git rebase origin/main`, then the `PROTOCOL` check above.
2. Check the rebased code, not what you tested before: the unit tests and `relax check` from
   README.md, then `nix-build` and `e2e.py`; `tour.py` too if the window changed. `live.py`
   spends real tokens: only when the user asks.
3. `git push origin HEAD:main`, never with force. Rejected means someone was first: start again
   from 1. (Your own branch needs `git push --force-with-lease` after a rebase.)
4. `git pull --ff-only` in the main checkouts, then remove the worktree, the branch here and on
   `origin`, and the task's `LUMEN_HOME` and build directory.
