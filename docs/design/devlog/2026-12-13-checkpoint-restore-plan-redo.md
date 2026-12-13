# 2026-12-13 Checkpoint restore dry run, redo and the restore safety gate (Part 2-02 §3.1-3.2)

Status: C-gate round 1 & 2 findings folded and verified; ready for PR (`merge=false`, 0 `ci:*` labels). Base: `origin/goat2` @ `6b22610466`. Branch `goat/55165be8`.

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

## C (check) on `f18b4f67c7` (base `6b22610466`)

RED proof. The feature and its tests landed together, so each safety mechanism was switched off in turn and its test
re-run (sources restored after each):

| Mutation | Test that went red |
|---|---|
| keep untracked files the checkpoint's `.gitignore` ignores (off) | `restore_then_redo_is_exact_through_gitignore_changes_links_modes_and_autocrlf` |
| parent link/file walk (off) | `a_link_on_the_way_to_a_checkpoint_file_refuses` |
| filter-driver refusal (off) | `a_filter_driver_refuses_the_dry_run_before_it_can_run` |
| linked-worktree execution check (off) | `execution_refuses_a_main_checkout_and_any_gate_refusal_without_writing` |
| raw (`--no-filters`) redo blobs (off) | `restore_then_redo_is_exact_...autocrlf` |
| stale plan hash check (off) | `apply_refuses_a_stale_hash_without_writing_then_restores_the_checkpoint_exactly` |
| dry run hashing with `-w` | `a_dry_run_writes_no_byte_anywhere_and_plans_every_kind_of_change` |
| redo conflict check (off) | `redo_refuses_when_a_restored_file_changed_and_a_new_turn_drops_the_record` |
| store-backed gate always allows | host e2e `admission_refuses_a_local_folder_and_a_shared_worktree_with_both_ways_forward` |
| dialog confirm drops the plan hash / blocked plan still confirms / redo keeps the old id | `CheckpointRollbackDialog.plan.test.tsx`, `checkpointPlanRestore.test.ts` |

A flake found in C: a redo-of-redo record could be byte-identical to the original restore record in the same second
(same tree, parent and message), so the "old" redo id was the current one. Records now carry a nonce line; the test
then passed 5 of 5 runs in a row.

Fresh runs on this head (all exit 0 unless noted):

- `cargo fmt --check` (touched crates); `cargo clippy -p goat2-host-checkpoint -p goat2-host-ports -p goat2-host-ws -p goat2-contracts -p goat2-host-core --all-targets -- -D warnings`; `cargo check --workspace --tests` (before the last edits).
- `cargo test --no-fail-fast -p goat2-host-checkpoint -p goat2-contracts`: 147 suites, 959 passed (includes 14 new restore tests, contracts `generated` drift and `roundtrip` with 4 new fixtures).
- `cargo test -p goat2-host-ports -p goat2-host-ws`: passed (the earlier `--no-fail-fast` run's only failures were the two fixed above).
- `cargo test -p goat2-host --test checkpoint_restore_plan --test checkpoint_revert --test admission`: 3 suites, 32 passed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm lint:oxlint` (no finding in touched files), `pnpm check:i18n` (9 languages, 0 missing), `python3 scripts/check-layers.py --manifests`, `node scripts/check-discipline.ts 6b22610466 HEAD` (0 findings).
- `@goat2/client` vitest: 249 files, 2381 passed. `apps/web` vitest unit `src/timeline src/state src/changes src/host`: 202 files, 1279 passed; browser `CheckpointRollbackDialog.browser.test.tsx`: 3 passed.
- `crates/goat2-host-core/src/`: `git diff --numstat` +10 / -10, net 0.
- UI rendered in Chromium with the app CSS (light and dark, preview and blocked states) and looked at against `DESIGN.md`.

NOT RUN: the full `apps/web` unit and browser suites, Playwright e2e, `cargo test` for `goat2-host-core` and the rest of
`goat2-host`'s integration tests, Windows (symlink and permission paths are Unix-tested only), and a packaged-app
check against a live host. `node apps/web/scripts/check-web-flat.mjs` exits 1 on six files this change does not touch.

## C-gate round 1 (2026-12-13) on `f18b4f67c7`: opus FAIL (1 P1), grok FAIL (2 P1s); all folded

| Finding | Disposition |
|---|---|
| Opus P1: ignored case-variant file or parent folder overwritten outside redo record on case-insensitive disk. | Folded: plan-time `check_parents` (`restore_plan_checks.rs`, split from `restore_plan.rs` to stay under the 1,000-line ratchet) resolves each component to its on-disk spelling (Unix `(dev, ino)` match) and refuses `unsupported` when a target-only file or parent folder collides under another spelling not scheduled for deletion. Write-time `apply_changes` refuses a create when `symlink_metadata(full)` succeeds after removals, and `ensure_parents` checks exact component spelling. Test: `an_ignored_case_variant_file_or_parent_refuses_without_overwriting`. |
| Grok P1-1 / Opus P2-5: second-gate refusal or failed write drops or clobbers the previous redo slot and archives legacy undo early. | Folded: `checkpoint_restore_apply` and `checkpoint_redo` capture `previous_slot`, defer `archive_and_delete_undo_ref` until after `apply_or_recover` succeeds, and restore `slot` to `previous_slot` on second-gate refusal or when `done == 0` / full recovery succeeds; incomplete recovery keeps the new `slot` so `checkpoint_redo` can finish restoring `before/`. Test: `a_second_gate_refusal_keeps_the_previous_redo_slot_and_legacy_undo_ref`. |
| Grok P1-2: `hold_for_restore` held `thread_lock` while awaiting `starting` marks (ABBA deadlock with `before_run_with`). | Folded: `hold_for_restore` waits out any earlier overlapping `restoring` mark, inserts its `restoring` mark, and awaits overlapping `starting` marks *before* calling `wait_for_pending_seal` and taking `thread_lock` / `folder_lock` / `claim`; `RestoreHold` drops `_restoring` last. Test: `a_restore_and_a_run_start_on_the_same_thread_never_deadlock`. |
| Opus P2-2: dry run ran `core.fsmonitor`. | Folded: `read_only`, `check_linked_worktree_top`, and dry-run `is_work_tree` / `resolve_commit` pass `-c core.fsmonitor=false`. Test: `a_core_fsmonitor_hook_never_runs_during_dry_run`. |
| Opus P2-3: idle cards without workspace binding whose `engine.cwd` equals or sits inside the worktree missed by `other_folders`. | Folded: `OtherThreadFolders.descendant_only_folders` captures idle workspace-less cards' `resolved_cwd_option()`, checked with `key.starts_with(&worktree)` in `check_isolation` (keeping ancestor `$HOME` threads non-conflicting). Test: `idle_card_without_workspace_conflicts_inside_worktree_but_not_at_ancestor`. |
| Opus P2-4 / Grok P2-4: Undo/Redo phase swapped after reload or across windows. | Folded: redo commits carry `Goat-Redo-Phase: restored\|undone`; additive `CheckpointRedoPhase` exposed on `DiffList.redoPhase` (contracts re-blessed); web hydration sets `redoPhase` from `list.redoPhase`. Tests: `redo_slot_reports_restored_and_undone_phase_across_toggles`, host e2e `checkpoint_restore_plan`, web `checkpointPlanRestore.test.ts`. |
| Opus P2-6: `cargo fmt --check` failed at `restore_apply.rs:245`. | Folded: formatted all touched crates; `cargo fmt --check` passes. |
| Grok P2-3: `remove_path` did not pin parent directories against symlink swaps. | Folded: Unix `remove_path` walks parents with `openat(..., O_RDONLY \| O_DIRECTORY \| O_NOFOLLOW \| O_CLOEXEC)` and unlinks with `unlinkat` (`AT_REMOVEDIR` for empty parent pruning). Test: `safe_rel_path_rejects_escapes_and_unix_delete_refuses_symlink_parents`. |
| Opus P3-7: `read_record` trusted stored paths. | Folded: `is_safe_rel_path` rejects empty, absolute, `.`, `..`, `\\`, `//`, NUL and newlines in `before/` and `after.json`. Test: `safe_rel_path_rejects_escapes_and_unix_delete_refuses_symlink_parents`. |
| Opus P3-8: client applied the 30 s diff-read timeout to `checkpoint_restore` / `checkpoint_redo`. | Folded: `checkpointRequest` passes `Math.max(this.vcsTimeoutMs, 120_000)`. |

Fresh verification on round-2 head (all exit 0):

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` on `goat2-contracts`, `goat2-host-checkpoint`, `goat2-host-ports`, `goat2-host-ws`, `goat2-host-core`.
- `cargo test -p goat2-host-checkpoint --lib` (124 passed), `cargo test -p goat2-contracts` (all suites including `generated` drift check), `cargo test -p goat2-host-ports --lib`, `cargo test -p goat2-host-ws --lib`, `cargo test -p goat2-host --test checkpoint_restore_plan --test checkpoint_revert --test admission` (32 passed).
- `pnpm -r typecheck`, `pnpm check:ratchets` (0 regressions), `pnpm lint:oxlint` (0 errors, 0 warnings in touched files), `pnpm check:i18n` (9 languages, 0 missing), `python3 scripts/check-layers.py --manifests` (61 crates, 0 violations).
- Vitest: `@goat2/client` (249 files, 2381 passed), `apps/web` unit `src/timeline src/state src/changes src/host` (202 files, 1280 passed), browser `CheckpointRollbackDialog.browser.test.tsx` (3 passed).
- `crates/goat2-host-core/src/`: +10 / -10, net 0.

## C-gate round 2 (2026-12-13) on `fc9bdd679c6`: dual review (`antigravity/gemini-4-neon`, backend/safety + vertical/contracts/web)

Both reviewers confirmed every Round 1 item closed and flagged two remaining P1s (plus fix-forward P2/P3 hardening), all folded and tested on the final head:

| Finding | Disposition |
|---|---|
| P1 (both): `apps/web/src/changes/V1ChangesSurface.tsx` `confirmRollback` dropped `planHash` and called legacy `executeCheckpointRollback` (`revert_checkpoint`) instead of `applyCheckpointPlan`. | Folded: `confirmRollback(planHash?: string)` mirrors `V1ThreadTimeline.tsx`, calling `applyCheckpointPlan` when `planHash !== undefined` and returning `{ stale: outcome.stale }` on failure. Regression test added in `apps/web/src/changes/V1ChangesSurface.live.test.tsx`. |
| P1 / P2 (both): `refuse_filter_drivers` omitted `target.keys()` (files deleted since the checkpoint), so apply's `cat-file --batch --filters` could run an external smudge filter driver. | Folded: `candidates` in `restore_plan.rs` now deduplicates `tracked ∪ untracked ∪ found ∪ target.keys()`. Regression test: `a_deleted_filter_driver_file_refuses_the_dry_run_before_apply_can_smudge`. |
| P2: `checked_path` vs `is_safe_rel_path` mismatch on `\\`/`\r` and `.git` component / `write_atomic` guard. | Folded: `checked_path` delegates to `is_safe_rel_path`, `is_safe_rel_path` also rejects `.git` components case-insensitively, and `write_atomic` asserts `is_safe_rel_path`. |
| P2: post-scan re-verification in `checkpoint_restore_apply` skipped symlink OIDs and file modes. | Folded: `restore_plan_ops.rs` now compares both file modes (respecting `core.fileMode`) and `MODE_LINK` OIDs between `scan` and `read_states`. |
| P2 / P3: empty directories in `dir_fully_deleted` and `baseline_commit` using `capture::resolve_commit`/`resolve_head`. | Folded: `dir_fully_deleted` returns `false` for empty directories; `baseline_commit` uses `read_only` (`-c core.fsmonitor=false`). |
| P2 / P3 residual (fix-forward): concurrent legacy `restore_ref` clobbering `self.restoring`, tracked case-only disk rename without index update looping `StalePlan`, `checkpoint_redo` mapping dir-over-deleted-file to `StalePlan` instead of `RedoConflict`, and `write_atomic` `openat`/`renameat`. | Recorded as fix-forward (all fail closed with zero data loss). |
