# Worktree removal (cleanup)

How GOAT 2 removes a worktree for cleanup, against v1 @ `916b5ccc1b2`. Owner decision 2026-12-01 (P5-M
force-removal review): rename to trash, prune, re-hash, then delete. Code:
`crates/goat2-host/src/worktree/removal.rs`.

## The gate (v1 parity)

v1 `apps/server/src/storageCleanupRemoval.ts:22-95` (`makeWorktreeRemovalGate`), kept as is: find the
owning repository (`git rev-parse --git-common-dir`), read whether there are changes, save and verify a
snapshot (`worktree/snapshot.rs`), refuse while a process has a file open under the folder (one `lsof`
right before the final check, as v1), refuse with changes when `lsof` could not list everything, then
verify the snapshot again. GOAT 2 adds:

- Only a linked worktree's own top folder is moved: `--absolute-git-dir` must differ from
  `--git-common-dir` and sit in `<common>/worktrees/`, and `--show-toplevel` must be the folder's real
  path; a symbolic link, a main working tree or a subfolder is kept. Every read fails closed (v1's
  `git worktree remove` refused a main tree by itself; the rename does not).
- A worktree locked with `git worktree lock` is kept.
- A worktree with submodules is kept until the cleanup run's submodule check exists (snapshot and
  re-hash record only a submodule's commit).
- The workspace lease covers the folder and everything inside it, with two kinds of holder: a run (engine
  start to run end) and a fork's capture of its source hold it shared; removal holds it exclusively from
  the gate to the rename. A start refused by a removal in progress waits, its inputs queued, and tries
  again after a second. The caller's last card check (`still_free`) runs right before the rename as a
  second line.
- `lsof` is read right before each worktree's final check, as v1.

## The removal (GOAT 2, replaces v1's `git worktree remove --force`)

1. `rename(2)` of the folder to `<data dir>/trash/worktrees/<name>-<time>-<id>`. Same filesystem only;
   any failure (EXDEV included) keeps the worktree where it was. Nothing else has happened but the
   snapshot, which expires on its own.
2. Its own entry in git (`<common>/worktrees/<id>`) is removed under the repository's worktree admin
   lock, after checking that the entry still names the moved folder. A repository-wide
   `git worktree prune` is not used: it would also drop the entry of any other worktree whose folder is
   missing right now (an unmounted volume). A failure is reported as **unknown** with the trash path; it
   is never retried automatically.
3. The moved folder is hashed the way the snapshot was (`git add -A` from the snapshot tree into a
   private index, so ignored files are left out, as in the snapshot). Equal: the folder is deleted now.
   Different: it stays in trash and the report names the recoverable path. A failed delete is
   **unknown** with the path when it still exists.

The branch is never deleted. Retained trash expires after 7 days, or oldest first under disk pressure,
never younger than 1 hour (the cleanup run slice). Its age is the move time in the folder's name
(`<name>-<UTC stamp>-<id>`), never the folder's mtime: a rename keeps the old mtime, so an inactive
worktree would look weeks old the moment it moved. A trash entry whose name has no valid stamp is never
removed automatically. The cleanup run's last check before each move also refuses while the worktree's
thread has an active run, live subagents or an open agent session, not only a busy card.

## Accepted residual risks (owner)

- A process that holds a file open across the rename keeps writing into the moved folder. The re-hash
  catches what it wrote before step 3; that folder is then kept in trash.
- A write between the re-hash and the delete in step 3 is lost.
- Ignored files (build output, `.env`) are in neither the snapshot nor the re-hash, as in v1, where
  `git worktree remove --force` deleted them too.
