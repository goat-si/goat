# Lane goat2_p0_worktree_safety

Rows: `docs/prd/catchup/P0.md:31` (P0-02.3), `:34` (P0-02.6), `docs/prd/catchup/P1.md:60` (P1-04.2),
`docs/backlog/P1.md:318` (marker half). Class C4 (deletion, process). Owns goat2-host-worktree,
goat2-host-checkpoint, goat2-host-terminal and goat2-host-core `worktree/*`. One verdict per row; evidence
is GOAT 2 `file:line` at the lane head, GOAT 1 at `origin/dev`.

## Verdicts

| Row | GOAT 1 source | Verdict | Evidence |
|---|---|---|---|
| P0-02.3 | #3758 | N/A on GOAT 2 (already closed by design) + guard test | see below |
| P0-02.6 | #3703 | defect on GOAT 2 (wider than v1): fixed red-first | see below |
| P1-04.2 | #3690, #3738, PR #4032 | #3690 defect on GOAT 2: fixed red-first; #3738 and #4032 per item below (#3666 and #3757 routed back by the coordinator and fixed red-first, landed `5cc5f83299`; #3562 latent and unreachable today) | see below |
| backlog P1.md:318 (marker half) | v1 `thread.reverted` | defect on GOAT 2: fixed (coordinator option B: host file + contract-first slice); option A (log event) DEFERRED to the owner's conversation-rewind decision | see below |
| coordinator add (2026-12-04) | macOS gate | test isolation gap, fixed red-first on branch `goat2_p0_worktree_safety_mactest` | see below |

Landed: `94a7ca622a` (macOS test fix), `7b6a0359e9` (rows above + marker contract), `5cc5f83299` (#3666, #3757 follow-up). macOS
post-merge (C4) on macmini at goat2 `1dd6e9df8b`: goat2-host-worktree 156/0, goat2-host-checkpoint 69/0, goat2-host-terminal 32/0
(1 ignored), goat2-host-core --lib 669/0 (2 ignored), goat2-host worktree_restore + mcp_worktree + worktree_threads +
checkpoint_revert + remote_panels 63/0; 0 .dSYM.

## P0-02.3 (#3758): snapshot-to-delete race in Storage Cleanup

v1 (`apps/server/src/storageCleanup.ts:905-927` @ `cf248161458`) verified a snapshot and then ran
`git worktree remove --force`, so a tracked edit made in between was in neither the snapshot nor on disk.

GOAT 2 never runs `git worktree remove --force` on a cleanup or explicit removal: both paths
(`crates/goat2-host-core/src/worktree/cleanup_run.rs:37`, `remove_host.rs:20`, `:401`) go through
`crates/goat2-host-worktree/src/worktree/removal.rs` `remove` (`:440-462`), which under the exclusive lease
verifies the snapshot (`prepare`, `:120-266`), runs the caller's last check, then renames the folder into
`<data dir>/trash/worktrees` (`move_aside`, `:270-287`) and only then re-hashes the moved folder against the
snapshot tree; any difference keeps it in trash as `Retained { why: Changed }` (`finish`, `:384-430`). A writer
that reaches the folder by path after the rename finds nothing there. Worktrees with initialized submodules are
never moved (`:180-182`), so v1's submodule half has no GOAT 2 path either. This is the row's own
"atomically move to staging before final verification and unlink" option.

Guard: `crates/goat2-host-worktree/src/worktree/tests.rs` `an_edit_after_the_snapshot_is_verified_is_kept`
edits a tracked file after the snapshot is verified (inside `still_free`, right before the move), with and
without earlier changes, and requires the edit to survive in trash. Mutation check: with the re-hash
comparison disabled in `finish` the test fails (`tests.rs:4975`), so it guards v1's behaviour.

Residual (owner-accepted, P5-M force-removal review 2026-12-01, `removal.rs:17-20`): a process that already
holds a file open across the rename and writes between the re-hash and the delete loses that write.


## P0-02.6 (#3703): overlapping checkouts during "Revert files too"

v1's report: its restore reservation kept same, inside and around folders out in one server, but another
GOAT server on the machine was kept out only for the exact worktree path. GOAT 2 had less:

- In one server the restore reservation was exact-path only: `restoring` is keyed by the canonical folder and
  run starts look up their own folder (`crates/goat2-host-checkpoint/src/checkpoint/mod.rs:384-401`), and the
  restore's busy check compares canonical folders for equality (`crates/goat2-host-core/src/core/commands.rs:4936-4950`).
  A run in a folder inside the restored one started mid-restore, and a restore rewrote files under a running
  turn in a folder inside it. Red: `crates/goat2-host-core/src/worktree/restore_overlap_tests.rs` (both tests
  failed on `18f0460187`: `thr-inside` started during the paused restore; the revert answered `restored_files: true`
  with the run active).
- Across servers there was nothing: `worktree/lease.rs` lived in one process ("one server per machine"), while
  docs/DECISIONS.md:108 runs one server per data dir, so Dev, Nightly and release servers can share a checkout.

Fix:

1. A restore takes a `Restore` hold in the workspace lease (`crates/goat2-host-worktree/src/worktree/lease.rs`
   `try_restore`, rule in `lease::conflicts`), injected into the checkpoint service as its folder claim
   (`CheckpointService::set_folder_claim`, wired in `crates/goat2-host-core/src/core/mod.rs` `Host::open`; no new
   crate edge). As v1 (`checkpointRestoreReservation.ts:8-90`): no run starts in the restored folder, a folder
   inside it or a folder around it while files are rewritten (the start waits with `BEING_RESTORED` and retries,
   as for a removal). The restore refuses while a run uses the folder or one inside it, or a removal, creation or
   restore overlaps. A run already going in a folder around it does not stop it (v1 reserves turn starts only;
   otherwise any thread running in the home folder would make "Revert files too" unavailable). R1 (macmini,
   CHANGES @ `644a0ae1c6`) found the first cut let starts around it through; fixed in `4aecd7fc74` with
   `runs_starting_in_a_folder_inside_or_around_a_restore_wait_for_it` (red at `18f0460187`: `thr-around` started).
   R2 (macmini, CHANGES @ `979b815705`) found the other order: a run around the folder that took its hold just
   before the restore could still begin its start during it (the start's `wait_while_restoring` was exact-path).
   Fixed in the checkpoint service (coordinator-verified, not re-reviewed): `wait_while_restoring` matches
   folders inside and around, a run start marks itself under way (`before_run_with` → `enter_start`) under the
   same lock as restore marks, and a restore waits for overlapping starts under way before it takes the folder
   lock (v1 `checkpointRestoreReservation.ts:34-41`). Red at `15d85ee257`:
   `a_run_start_in_an_overlapping_folder_waits_for_a_restore` (`tests.rs:3080`) and
   `a_restore_waits_for_an_overlapping_run_start_under_way` (`tests.rs:3136`); green after, 20/20 under 4 busy loops.
2. Cross-server: `crates/goat2-host-worktree/src/worktree/lease_registry.rs`, a port of v1
   `workspaceLeaseRegistry.ts` @ `905c3e48af9` in `~/.goat2/workspace-leases`: one holder file per server kept
   locked for life (`File::try_lock`; v1 used an SQLite lock), one record per claim published before the others
   are read, dead holders' records removed, anything unreadable refuses. Every lease, run hold and restore is
   claimed there with the same conflict rule (`lease::conflicts`). A real server joins at start
   (`crates/goat2-host/src/server.rs`, before `Host::open_with_factories`; fake-engine test hosts stay out).
   Red: `lease::tests::another_servers_claims_hold_this_one_out_and_back` fails at `lease.rs:297` with the
   registry ignored. R1 fixes: any unreadable registry entry refuses the claim (was skipped), and a real server
   with no HOME/USERPROFILE refuses to start (was: started without the registry).

## Coordinator add: macOS checkpoint test (2026-12-04)

`goat2-host-checkpoint` `rebuilt_turn_index_caches_binary_and_empty_file_stats` failed 3/3 on macmini
(`tests.rs:803:68`). Cause (macmini task + reproduced on lidge): that Mac's `~/.config/git/ignore` lists `*.png`;
git reads that default `core.excludesFile` (and `core.attributesFile`) even with `GIT_CONFIG_GLOBAL` set, so the
testkit's git isolation (`crates/goat2-host-testkit/src/lib.rs:79-112`) did not cover it and the checkpoint
correctly left the ignored `image.png` out. Not a product bug: a person's ignore file should apply to their diffs.
Red on Linux with `XDG_CONFIG_HOME` pointing at such an ignore (same panic). Fix: the testkit config sets
`core.excludesFile` / `core.attributesFile` to `/dev/null`; guard `crates/goat2-host-testkit/tests/git_xdg_isolation.rs`.
Second cause (macmini verified `7d99e0d418c` green only 2 runs in 3): the testkit wrote one shared
`~/.cache/goat2/scratch/testkit/gitconfig` that test processes of other builds on the machine (other lanes'
worktrees on older code) rewrite with their own content mid-run. Red on lidge with a loop rewriting it with the
old content (5/5 failed); fixed by one file per content (`gitconfig-<fnv1a>`), green 5/5 under the same loop.
Own branch `goat2_p0_worktree_safety_mactest` (`dae8de905e8`), test-only (light check per AGENTS.md).

## P1-04.2 (#3690, #3738, PR #4032)

**#3690 (terminals after a restore).** Removal already closes the thread's terminals inside the folder right
before it moves (`crates/goat2-host-core/src/worktree/remove_host.rs:456-465`), and `removal.rs` keeps a folder any
process still uses (lsof, `:226-231`), so the deleted-folder half has no GOAT 2 path. The set-aside half did: a
restore that moves a leftover folder aside (`restore.rs` `move_leftovers_aside`) or archives an unfinished checkout
(`archive_incomplete`, `git worktree move`) left the thread's shells running in the moved folder under its old name.
Red: `host_tests.rs` `restore_closes_terminals_in_a_folder_it_sets_aside` (no `kill` in the terminal core log at the
lane head before the fix). Fix: `close_terminals_before_set_aside` right before both moves (for an unfinished
checkout only after `archive_incomplete`'s checks passed). R1 (macmini, CHANGES @ `7299347eaa`) fixes: only the
restoring thread's terminals are closed and a live terminal of another thread in the folder refuses the restore;
every terminal open holds its folder shared (`TerminalService` open guard wired to `lease::try_share`, as v1
`Manager.ts` leases terminal opens), so none opens while a restore or removal holds it. Mutation-checked: without
the guard the test fails at `host_tests.rs:1399`, without the refusal at `:1420`. R2 (macmini @ `495a05cf7c`) fixes,
coordinator-verified, not re-reviewed: the per-user terminal daemon is shared by every GOAT server and the
person's own terminals, so live terminals this host does not own in the folder refuse the move too
(`TerminalService::terminals_under_path`; red without it at `host_tests.rs:1380`), and a list that fails or does not
answer in 5 s, or a close that fails, refuses instead of moving (fail closed). Residual: the drawer shows the terminal ended, with no reason text (a notice needs a
contract field; not in this row).

**#3738 items** (audit by a terra subagent, GOAT 2 `18f0460187`, v1 `origin/dev` `905c3e48af9`):

| Item | Verdict | Evidence |
|---|---|---|
| #3455 review-guide checkouts left by a crash | N/A: GOAT 2 has no review-guide checkouts | no guide service in goat2-host-forge / -core (`forge/mod.rs:1-24`); v1 `PullRequestReviewGuideService.ts:213-320` |
| #3562 "Clean up now" joins a pending "seen" | latent, unreachable today: the shared client keys both responses by environment (`packages/v1/client-runtime/src/state/storage.ts:52-55`), but GOAT 2 web sends each response directly (`apps/web/src/v1/seam/state/server.ts:534-542`) and the phone path is blocked (`phonePolicy.ts:59-68`) | open for whoever enables phone cleanup |
| #3663 unknown storage kind breaks old clients | N/A: GOAT 2 has no storage-usage report (web disables it, `apps/web/src/v1/seam/goat2/diskUsage.ts:49-56`); the cleanup report kind is an open enum (`crates/goat2-contracts/src/storage_cleanup.rs:451`) | |
| #3666 fresh worktree ignores the cleanup snapshot | defect on GOAT 2 (and still in v1 `origin/dev` `ThreadWorkspaceService.ts:232-330`): fixed red-first in this lane (coordinator routing 2026-12-05) | `start_fresh` applies the thread's latest cleanup snapshot when the old folder is gone: the new branch starts on the snapshot's commit, `apply_snapshot_to_worktree` + `verify_restored_worktree` with the snapshot as Restore does, `restoredFrom: snapshot` so the existing notice says what came back (ignored files do not). Red: `host_tests.rs` `start_fresh_brings_back_the_cleanup_snapshot_and_skips_it_on_a_moved_branch` (`restoredFrom: fresh`). R1 (macmini, CHANGES at `1c69cd5c47`) fixed red-first: only a snapshot of the thread's current worktree path and branch is used (`start_fresh_never_brings_back_a_snapshot_of_an_earlier_worktree`); the final check after a sync setup script verifies the snapshot's content as Restore does, so a setup that rewrites a restored file fails `verify_failed` with the new worktree kept (`start_fresh_fails_when_the_setup_script_rewrites_the_restored_snapshot`); P2: a pushed copy that moved on while the local branch is gone, and a leftover `.git` in a folder git no longer lists (`start_fresh_follows_a_moved_pushed_branch_and_ignores_a_stale_dot_git`). A branch that moved since starts fresh without the snapshot, as before (the R1 refusal broke `goat2-host/tests/worktree_restore.rs` `snapshot_conflict_and_passing_retry_and_fresh_mode_idempotency`: Fresh is the way out when Restore refuses that snapshot); the snapshot ref stays for manual recovery |
| #3692 mobile keeps showing Recreate | N/A: `LiveThreadWorkspaceBanner.tsx:16-25` refreshes on run, item count, foreground and a 30 s timer | |

**PR #4032 (lazy probes, under-lease recheck, duplicate registrations). Throughput (#3757), routed back to this lane by the
coordinator, fixed red-first: a removal probes only its own worktree (`inventory::scan_one`, used before the lease and in
the under-lease recheck, which both scanned the whole repository), and the removing `worktree.cleanup` sweep lists the
worktrees without probing them, keeps what needs no probe to keep and lets each removal probe its target
(`remove_host::host_cleanup_sweep`, moved out of `mcp_ops.rs`). Red: `a_removing_sweep_probes_each_worktree_a_bounded_number_of_times`
(97 `git status` probes for 8 worktrees, bound 2N+2). The scheduled run's plan scans without probing
(`cleanup_run::plan` uses `scan_with(.., false)`): its rules decide from threads and folder ages, and only a worktree they
reach reads its commits on no remote (`inventory::with_ahead`) and its local changes. Red:
`the_scheduled_plan_probes_no_worktree_status_up_front` (9 `git status` probes to plan 8 worktrees, now 0; a worktree
with a commit only it holds still stays). Dry runs and the inventory list probe every worktree, as v1 (they show
status).** The under-lease recheck exists (`remove_host.rs`: a fresh probe of the one path, eligibility, HEAD and unsaved
work again). Two git registrations resolving to one folder are not refused as v1 does, but the removal moves and
snapshots the folder by its own `.git` entry and leaves the other entry prunable, so nothing is lost: a deliberate N/A
(coordinator 2026-12-05).

Review of `b58f0231f8` (macmini, #3666 round 2 + #3757 round 1): APPROVE, no P0/P1. P2s, fix forward: Fresh can bring
back a snapshot that Restore already used at the same path, and Fresh never marks a snapshot as restored; with a snapshot,
a sync setup script that adds unignored files now fails Fresh as it fails Restore; the removing sweep has no 60 s budget
(v1 `WorktreeInventoryService.ts:829-868`). Fix forward on `goat2_p0_worktree_safety_ff`: Fresh skips a snapshot Restore already
brought back and marks the one it uses restored (red: `start_fresh_skips_a_snapshot_already_restored_and_marks_the_one_it_uses`).

## backlog P1.md:318 (marker half)

Coordinator option B (2026-12-05): the host keeps the turns a checkpoint file restore undid in
`threads/<id>/checkpoints/reverts.json` (`crates/goat2-host-checkpoint/src/checkpoint/reverts.rs`: version 1, at most 64
records, atomic write under the thread's index lock; missing or unreadable is no markers with one warning), written in
`restore_ref` (a revert records the range of later turns; Undo takes the latest record back and a second Undo puts it back; a new
run drops what Undo took back). `vcs_diff` sets `TurnCheckpoint.reverted`; host status `checkpointRevertMarkers` says so.
Contract-first slice: branch `goat2_p0_worktree_safety_contract` `5c7e52ea1f` (capability off; review APPROVE).
Red: `checkpoint::tests::reverted_turns_are_marked_by_the_host_and_follow_undo` (fails with the field always false).
Web: `useTurnDiffFromHost` takes the host's mark when the host advertises it and the rollback flow records nothing in the
browser then (`turnDiffRevertMarks.test.ts` red first); older hosts keep the browser record. R1 fixes: marks come from the thread's turn list, read again on reconnect
and when the window comes back, so a revert or Undo on another client shows without a reload (red-first:
`checkpointRefresh.test.ts`); records are ranges (no truncation), a file over 1 MiB is unreadable; past 64 records the oldest fold into
merged settled ranges instead of being dropped (R2 P2). A missing file
stays silent: it is the normal state of every thread that never reverted. Option A (v1's
`thread.reverted` log event with conversation rewind) is DEFERRED to the owner's rewind decision.
