# 2026-12-13 Checkpoint restore dry run, redo and the restore safety gate (Part 2-02 §3.1-3.2)

Status: P (plan) locked for A-gate. Base: `origin/goat2` @ `6b22610466`. Branch `goat/55165be8`.

## Goal

Add two additive WS RPCs and one fail-closed gate:

1. `checkpoint_restore { threadId, checkpointId, dryRun, expectedPlanHash }` (`expectedPlanHash` required when `dryRun` is false).
   - `dryRun: true` writes 0 bytes anywhere (workspace, `.git`, host data dir) and answers the exact
     file plan from the current working tree to the checkpoint tree:
     `created[] / modified[] / deleted[]` (each `{ path, isBinary }`), `unifiedDiff` (capped, `unifiedDiffTruncated`),
     `dirtyConflicts[]`, `planHash`, and `restoreBlocked?` (the gate's refusal, shown as a warning).
   - `dryRun: false` re-runs the gate, recomputes the plan under the restore locks, refuses `stalePlan` when
     `expectedPlanHash` differs, persists an inverse record (`redoId`) before any workspace byte changes, then
     applies each file with temp file + fsync + rename (+ parent dir fsync on Unix) and answers `redoId`.
2. `checkpoint_redo { threadId, redoId }`: restores exactly the pre-restore state the record holds and answers a new
   `redoId` (its own inverse), so restore -> redo -> redo is a toggle.
3. Restore safety gate, checked at RPC admission (host-ports glue, from store cards) and again at execution
   (checkpoint crate, under the thread and folder locks): refuse file restore unless the thread owns an isolated git
   worktree and no other thread's folders contain or sit inside that worktree. The refusal names the conflicting
   threads and the two ways forward (rewind the conversation only, or fork into a new worktree).

`checkpointId` is `turn:<n>` (`turn:0` = thread start), resolved read-only through
`refs/goat/checkpoints/<b64 thread>/turn/<n>`.

## GOAT 1 reference (pinned `916b5ccc1b2`)

- `apps/server/src/orchestration-v2/CheckpointRestoreSafety.ts:12-90` `isCheckpointRestoreIsolated`: thread needs a
  `worktreePath` equal to the scope cwd; every other non-deleted thread (archived included) contributes its worktree
  path, checkpoint scope cwds, live provider session cwds and, without a worktree, its project root; any
  contain/contained overlap means shared. Checked at admission and again inside rollback
  (`CheckpointRollbackService.ts:248,333,343`).
- GOAT 1 has no dry run, plan hash or redo record; those are new here.

GOAT 2 keeps v1's "other threads" set (archived included, deleted excluded, other machines' cards skipped) and counts
every side chat (GOAT 2 has no durable read-only side chat). Folders per other card: its worktree path, else its
workspace root; while it is live (`card_runtime_busy`) also its resolved folder, and a live card with no folder
conflicts with everything.
Canonicalized with the bounded fs gate; a folder that times out fails closed.

## Design

### Plan (read-only)

Working state of the folder (must equal the linked worktree's top level):
- `ls-files -s -z` (index entries; gitlinks `160000` skipped everywhere),
- `diff-files -z --raw --no-renames` (tracked paths whose working copy differs),
- `ls-files -z --others --exclude-standard` (untracked, not ignored),
- `check-attr filter` over every listed path first (a filter driver refuses `unsupported`), then
  `hash-object --stdin-paths` (no `-w`) for changed/untracked regular files; symlinks hashed from `readlink` via
  `hash-object --stdin --no-filters`.
- Target: `ls-tree -r -z --full-tree <commit>`. A target path missing from the listings is looked up by exact
  directory-entry name (ignored file present => hashed; case-only variant => absent, so case renames stay correct).
- All git calls run with `GIT_OPTIONAL_LOCKS=0`. Sparse checkouts, non-UTF-8 paths and paths with a newline are refused
  (`Unsupported`), never guessed.
- Entry = `{ path, current: Option<(mode, oid)>, target: Option<(mode, oid)> }`; equal => dropped. Exec bit ignored when
  `core.fileMode=false`.
- `planHash = sha256("goat2-checkpoint-restore-plan/v1\0" + checkpointId + "\0" + targetCommit + "\0" + for each entry
  sorted by path: path\0current-or-"-"\0target-or-"-"\0)`, lower hex. Current (mode, oid) pairs are the working-tree
  fingerprints, so any edit that changes what the restore would do changes the hash.
- `dirtyConflicts`: plan paths whose current state differs from the thread's baseline (restored ref, else the highest
  turn checkpoint ref, else HEAD) computed from the same scan plus `ls-tree` of the baseline: read-only, unlike the
  existing `restore_safety` (it stages into a temp index under `.git`).
- `unifiedDiff`: in-crate Myers line diff (raw blob vs working bytes, CRLF folded for display), 3 lines of context, at
  most 256 KiB per side and 1 MiB total; binary (NUL in the first 8000 bytes) files are listed, not diffed.
- More than 10,000 changed paths refuses `planTooLarge` (fail closed).

### Apply and redo record

- Redo record = one commit on `refs/goat/checkpoints/<b64 thread>/redo` (single slot per thread, durable
  `update-ref`), parent = the baseline before the operation (restored ref value, if any). Its tree holds
  `before/<path>` (raw pre-state bytes of every touched path that existed: `hash-object -w --no-filters`) and
  `after.json` (every touched path with the git mode and raw blob id it holds after the operation, computed
  in-process from the bytes written, or absent). Built in a temp index under the git dir, removed after. Every record
  also gets a 30-day `refs/goat/revert-rescue/<ts>` ref. `redoId` = that commit id; `DiffList.redoId` exposes it.
- Redo touches only the record's paths: it first checks every touched path still matches `after.json` or already
  matches `before/` (else `redoConflict` with the paths, nothing written), then writes the raw `before/` bytes
  and removes paths absent before, writing a new record with the sides swapped.
  This keeps untouched files (including ignored build output a `.gitignore` change would expose) out of reach, which a
  full-tree snapshot restore would delete.
- Only the slot's current record is redeemable (`redoUnavailable` otherwise). A new run start and a legacy
  `revert_checkpoint` file restore delete the slot, as run starts already drop the legacy undo ref.
- File writes: deletions first (then empty parents pruned up to the root), then creates/modifies: content from
  `cat-file --batch --filters` (smudge/eol applied, as `git restore` does; raw bytes for a redo), each file checked
  against its recorded raw id right before it is replaced or removed, temp file `.<name>.goat2-restore-<id>`
  in the same directory, mode 0666/0777 under umask, `sync_all`, rename, parent `sync_all` (Unix). Symlinks are
  created at the temp name and renamed (Windows: plain file with the link text, git's `core.symlinks=false` form).
  The index is then reset to HEAD (`git reset -- .`, as the existing restore). A failure mid-way applies the record's `before/` side back (best effort, logged) and
  answers the error.
- After a restore: restored ref = target commit, legacy undo ref archived and deleted (so the old Undo cannot clobber
  the new state), revert markers `Revert { target_turn }`; after a redo: restored ref = the record's parent (or
  deleted), markers `Undo` (the existing toggle).
- Execution reuses `restore_ref`'s ordering: pending seal wait, thread lock, restoring mark + wait for overlapping
  run starts, folder lock, folder claim, then the gate closure and the git-level isolation check (cwd is the
  top level of a linked worktree: `--git-dir` != `--git-common-dir`), then the stale-plan check.

### Wiring (zero net lines in `crates/goat2-host-core/src/`)

- `goat2-contracts`: `ClientFrame::{CheckpointRestore, CheckpointRedo}`, `HostFrame::{CheckpointRestore, CheckpointRedo}`,
  `CheckpointRestoreAnswer` (tagged `status`: `planned | restored | refused`), `CheckpointRestorePlan`,
  `CheckpointRestorePlanFile`, `CheckpointRestoreRefusal` (+ open enums for reason and alternatives),
  `HostStatus.checkpointRestorePlan`. TS bindings blessed into `packages/contracts-rs`.
- `goat2-host-ports/src/checkpoint_restore.rs`: store glue (card, cwd, busy check, admission gate facts, execution
  gate closure) calling the checkpoint crate.
- `goat2-host-ws`: `connection/dispatch.rs` arms (local only; a frame naming another machine is not part of this
  slice), thread-ownership list in `connection.rs`, `phone_policy.rs` (same class as `revert_checkpoint`),
  `feeds_status.rs` flag = `host.checkpoints().is_some()`.
- `packages/goat2-client`: `checkpointRestore` / `checkpointRedo` request helpers.
- `apps/web`: `CheckpointRollbackDialog` asks a dry run when the host flag is on and the thread is local: file
  counts, binary and conflict markers, expandable diff, the non-isolated warning (Restore files disabled), stale plan
  refresh; confirm sends `dryRun:false` with the hash; the existing inline Undo strip calls `checkpoint_redo` when a
  `redoId` is held. 9 locales. `apps/mobile` untouched.

## Verification plan (RED first)

- Checkpoint crate: dry run leaves every byte and mtime of the worktree, its git dir and the common dir unchanged;
  plan classification (untracked, ignored-in-target, exec bit, symlink, binary, case rename); hash stable and
  sensitive; stale hash refuses with 0 bytes changed; redo record exists before the first file changes (pause hook);
  restore -> redo is byte/mode exact including a `.gitignore` change over ignored output; redo toggle; stale redo id;
  redo conflict; execution gate refuses a main checkout even when the admission closure allows it; pure overlap
  cases (equal, ancestor, descendant, sibling, plan-mode side chat, unresolvable folder).
- Host e2e (`crates/goat2-host/tests`): flag on; worktree thread dry run -> apply -> redo over WS; non-isolated thread
  refused at admission with alternatives.
- Contracts serde round trips and generated drift; client helper tests; web dialog tests and a real screenshot.
- Gates: fmt, clippy (touched crates), `pnpm -r typecheck`, `pnpm check:ratchets`, oxlint, i18n, discipline, and a
  diff check that `crates/goat2-host-core/src/` has zero net lines.

## Out of scope

- Routing these frames to a thread on another machine (the web keeps the existing revert flow for remote threads).
- Changing the legacy `revert_checkpoint` command's gate (lives in host-core).

## A-gate round 1 (2026-12-13): FAIL from both reviewers; dispositions

Reviewers: codex `anthropic/claude-opus-5-5` (xhigh) and codex `xai/grok-4.7` (xhigh), read-only, on this plan.

| # | Finding | Disposition |
|---|---|---|
| O1 (P1) | `execute_part` (host-core `core/commands/execute.rs`) lists every `ClientFrame` variant; the new frames need arms there. | Folded. Two arm lines in the part-10 list (frames served in `goat2-host-ws`), offset by two behavior-neutral import merges in host-core production files (`core/peer_exec.rs`, `appearance/client_patch.rs`): net 0 in `crates/goat2-host-core/src/`, checked with `git diff --numstat`. The runtime busy state host-core keeps (`card_is_busy`) is covered at execution by the folder claim (`worktree::lease::try_restore` refuses while any run holds a shared hold on the folder or a folder around or inside it) plus the card-level checks and `pending_run` at admission and execution. |
| O2 (P1) | Untracked files the checkpoint's ignore rules match are kept by the existing restore (`git clean -fd` after `.gitignore` is restored) but deleted by this plan. | Folded: an untracked file that only exists now is deleted only when neither the current rules nor the checkpoint's `.gitignore` files (plus `info/exclude` and `core.excludesFile`) ignore it. RED test. |
| O3 (P1) | Symlinks or files in a path's parent folders; a directory where the checkpoint has a file. | Folded: every parent of every planned path is walked without following links; a symlink or file parent is allowed only when it is itself a planned deletion, else `unsupported`; a directory where the checkpoint has a file is `unsupported` unless everything under it is a planned deletion. Re-checked at write time. |
| O4 (P1), G3 (P1) | Redo not byte exact through filters; redo must also delete paths only the restore created, with modes. | Folded: the record keeps raw bytes (`hash-object -w --no-filters`) for `before/` with git modes, and `after.json` lists every touched path with the raw blob id (computed in-process from the bytes written, or absent). Redo writes raw bytes and removes paths absent before. One apply function for both directions. autocrlf RED test. |
| O5 (P2), G1 (P1) | Clean filter drivers can run during a dry run. | Folded: `check-attr filter` over every path the scan would hash; any path with a filter driver refuses `unsupported`. Builtin eol/ident conversion stays (no external command). All read-only calls set `GIT_OPTIONAL_LOCKS=0`. |
| G2 (P1) | The existing restore ends with `git reset -- .` (index at HEAD). | Folded: same reset after the files are written, for restore and redo. |
| G4 (P1), O6 (P2) | Gate weaker than GOAT 1: plan-mode side chats are not read-only; a card with no folder; NotFound. | Folded: every other thread and side chat counts (GOAT 2 has no durable read-only side chat); a card with no usable folder conflicts (fail closed); a missing folder resolves through its nearest existing parent and still conflicts when it overlaps (stricter than GOAT 1's skip). Past checkpoint folders of other threads are not tracked per card in GOAT 2: P2, recorded as a follow-up. The legacy `revert_checkpoint` stays ungated in this slice (it lives in host-core and gating it changes existing test expectations): coordinator decision. |
| G5 (P1), O9 (P2) | A card created after the gate; bytes stored for redo differ from the hashed scan. | Folded: the gate closure runs again right before the first workspace write; the `before/` raw bytes are read once, hashed in-process and checked against the blobs git stored, then the clean hashes are recomputed and compared with the scan (`stalePlan` on any difference); each file is re-checked against its recorded raw id right before it is replaced or removed. Runs cannot start in the folder while the claim is held. |
| G6, O9 | `expectedPlanHash` optional on apply. | Folded: required when `dryRun` is false (closed decoder). Hash entries are `mode:oid`. |
| O7 (P2) | Crash mid-apply; orphaned `before/` blobs; `hasUndo` after reload; legacy restore must clear the slot. | Folded: redo accepts a path matching `after/` or already matching `before/`; every record also gets a 30-day rescue ref; `DiffList.redoId` exposes the slot; legacy `restore_ref` and both run-start paths clear it. |
| O8 (P2) | skip-worktree / assume-unchanged / unmerged entries; nested repositories. | Folded: tags from `ls-files -v`; those entries are hashed from disk; records ending in `/` are never planned. |
| O10 (P3) | ThreadGone and cache resets; "git-mode exact". | Folded. |

## A-gate round 2 (2026-12-13): opus NEAR-PASS, grok FAIL; dispositions (review rounds end here)

| Finding | Disposition |
|---|---|
| Opus P1: subagents that outlive their run hold no folder share, so the claim misses them. | Folded: `WsHost::card_runtime_busy(&ThreadCard)` (default `true`, fail closed), implemented in host-core with `worktree::restore::card_is_busy` (runs, run starts, asks, resends, preparation, live subagents). Called at admission and inside the execution gate. Host-core stays at net 0 (+3 for it, offset by merging two same-module import groups in `core/mod.rs`). RED test: busy card refuses. |
| Grok P1-1: `check-attr filter` must run before `diff-files`. | Folded in the scan: the check covers every listed path (tracked, untracked, and ignored files the checkpoint names) before `diff-files` or `hash-object` runs. |
| Grok P1-2: a card published after the gate during apply. | Rebutted: a card writes nothing by itself; its run must take a shared hold, which conflicts with a restore at any overlap (`goat2-host-worktree/src/worktree/lease.rs:48`), and run starts also wait on overlapping restores (`checkpoint/lifecycle.rs:305-340`). The gate is re-run once right before the first write. |
| Grok P1-3: `before_run.rs:132` clears refs outside the thread lock. | Rebutted: it runs inside the start mark (`before_run.rs:87-93`), and a restore waits for every marked start in an overlapping folder before taking its folder lock, while later starts wait for the restore (`lifecycle.rs:305-340`). The new path uses the same mark and wait. |
| Opus P2: `engine.cwd` of every card (home-folder threads) blocks every restore. | Folded: another thread's worktree path and workspace root always count; its engine folder and resolved folder count only while it is live (`card_runtime_busy`); a live thread with no folder conflicts. |
| Opus P2: an unparsable checkpoint `.gitignore` line. | Folded: any parse error makes the checkpoint's rules keep every untracked file. |
| Opus P2: the index reset drops staged-only content. | Documented: same as the existing restore (`git reset -- .`). |
| Grok P2: Design section text. | Superseded statements are corrected in the Design section at D. |

A-gate verdict: near-pass after folds; residual P2 items above are fix-forward. The legacy `revert_checkpoint` command stays ungated (coordinator decision, PR body).
