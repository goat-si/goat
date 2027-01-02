# PRD: Worktree cleanup answers at once, runs in the background, and spawns far fewer git processes

Owner request: 2026-12-07 (coordinator thread thr_2f1197e5f6e0487b836f91a95745931b). Base: origin/goat2 6910655fb7a.
Status: shipped 2026-12-07 in three slices (lane WC: #4189, #4223, #4230). Section 1 describes the base commit; the run now lives in crates/goat2-host-worktree-runtime/src/worktree/cleanup_run/.

## 1. Problem (observed)

On juns-MacBook-Pro (load 60-75) the owner pressed Settings > Worktree cleanup preview > "Clean up now" and got three stacked toasts: "Could not start worktree cleanup - No answer from the host yet; it may still apply. Check before trying again."

Cause, from source at the base SHA:
1. The button (apps/web/src/components/settings/WorktreeCleanupPreviewPanel.tsx:60) sends respond_worktree_cleanup_preview(confirm).
2. The host (crates/goat2-host-core/src/core/commands.rs:6427 -> worktree/cleanup_run.rs respond_and_publish, ~L699) runs the WHOLE cleanup (run(): plan + snapshot + move for every candidate) and only then answers.
3. apps/web/src/host/client.ts:2205 retains only fork_thread/start_thread/git_run_action/remove_worktree/delete_thread; every other write times out after DEFAULT_COMMAND_TIMEOUT_MS = 15000 (client.ts:648) as unknown_outcome.
4. The button stays enabled; a repeated confirm runs again by design, so each click queues another full run behind the run lock.
5. The run is expensive because it starts the git CLI several times per worktree: local_changes (cleanup_run.rs:193, git status --porcelain=v1 -z --untracked-files=all, 30 s bound), integrated_with_default (cleanup_run.rs:271, git remote, symbolic-ref, merge checks), inventory scan_one after removal, snapshot via git add -A into a temporary index + write-tree (goat2-host-worktree/src/worktree/removal.rs:346-347), plus a bounded folder walk (folder_ages, spawn_blocking). With 100+ worktrees this is hundreds of git processes; on a loaded machine the run takes well over 15 s.
6. The report contract (crates/goat2-contracts/src/storage_cleanup.rs:717 StorageCleanupReport: trigger, started_at, finished_at, entries, counts) has no running/progress state, so the UI cannot show a run in progress. Automatic runs start every 10 minutes (crates/goat2-host-core/src/core/mod.rs ~5425).

## 2. Goals
G1. Confirming a cleanup gets an answer within 1 s regardless of worktree count or machine load.
G2. Only one cleanup run at a time; extra confirms or automatic ticks while a run is active join it instead of queueing another.
G3. The person sees the run in progress (started, N of M checked, removed/kept so far) and its result, from host state, on desktop, web and phone.
G4. Git work scales with repositories and candidates, not with every worktree: at most O(repositories) git calls for facts shared by a repository, plus a bounded number per actual removal candidate.
G5. No loss of safety: every existing keep/snapshot/live-thread rule stays exactly as strict.

## 3. Non-goals
- Replacing the git CLI with gix/git2 (option B). Snapshot and status that decide data safety stay on the git CLI. Revisit only if G4 measurements still miss the targets.
- Redesigning the cleanup rules or the settings UI.
- Browser-artifact and log cleanup unless they share the same code path.

## 4. Requirements
R1 Immediate answer. respond_worktree_cleanup_preview(confirm) and run_storage_cleanup return as soon as the run is accepted, with the accepted run id (or the id of the run already in progress) and the latest finished report. "seen" keeps its current meaning. Keep the wire change additive (new optional fields / open enums) so older clients keep working; regenerate TS (crates/goat2-contracts/src/codegen.rs) and update the v1 seam (apps/web/src/packages/contracts/src/storageCleanupRpcs.ts, rpc.ts) and fakeHost.ts.
R2 Single flight. A run in progress is the only run. A confirm during a run returns that run's id; an automatic tick during a run is skipped. A confirm after a run ends starts a new one (never concurrently, never queued N times).
R3 Progress. Publish run state through the existing storage_cleanup_report subscription (subscribe.rs closed_storage_cleanup_report): state running/finished, started_at, checked/total, removed/kept/failed so far. Throttle to at most ~2 updates/s. Finished report unchanged in meaning.
R4 Batched repository facts. Per repository per run: one git worktree list --porcelain (or reuse inventory), one call that answers merged-into-default for all worktree branches (e.g. git for-each-ref --merged=<default> refs/heads), remotes/default branch resolved once. Cache within the run only.
R5 Cheap pre-filter before any per-worktree git call: pinned threads, live threads (live_threads()), keep_recent, settled/age windows from folder/HEAD mtimes, missing folders. Only survivors get git status.
R6 Bounded heavy work. git status and snapshot only for removal candidates, concurrency limit (default 2; lower under host pressure if the host exposes pressure signals), existing per-call timeouts. Every spawned git uses NoConsoleWindow (#4136) and non-verbatim paths (#4158 verbatim.rs; PC1 showed git for-each-ref exit 128 on \\?\ paths).
R7 Safety invariants (must not change): snapshot before move when worktree_snapshot_changes is on; re-check live threads immediately before each move; unreadable status => keep; move to trash by rename, trash expiry 7 days (never younger than 1 h); restore from snapshot keeps working (worktree/restore.rs).
R8 Client. With R1 the client shows "Cleaning up..." from R3 and disables "Clean up now" while a run is active. Lane UX is already making the client retain this command and disable the button; coordinate so the final client uses the run state from R3, not a long pending request. Phone shows the same state if it renders cleanup.
R9 GOAT 1 parity. Cite what GOAT 1 does (origin/dev of goat-si/goat, storageCleanup.ts respondPreview/requestSweep) and keep or exceed it.

## 5. Acceptance criteria (measured, recorded in the PR)
A1. Fixture with 150 worktrees across 3 repositories (scratch repos under ~/.cache/goat2/scratch/wc/), fake slow git or real git: confirm answers in < 1 s; the run completes; the report matches the pre-change outcome for the same fixture (same removed/kept set).
A2. Git process count for that fixture before vs after, counted through the Git runner. Target: <= 3 per repository + <= 4 per removal candidate.
A3. Five confirms in 2 s produce one run (one report) and five answers with the same run id.
A4. Progress updates arrive while the run is active and a final finished report arrives.
A5. Safety tests: uncommitted changes are snapshotted before move (or kept when snapshots are off); a thread that becomes busy mid-run is not moved; unreadable status keeps the worktree; restore from snapshot works.
A6. Under CPU load (RUST_TEST_THREADS=4 + busy loops on every core, on macmini/mac-studio/lidge, NEVER on juns-MacBook-Pro) the timing tests pass 50 runs (AGENTS.md fake-child rule).
A7. Windows: the cleanup tests pass on PC1 (desktop-7ita50e) via a delegated task; no visible console windows.
A8. cargo test of touched crates, pnpm -r typecheck, pnpm check:ratchets, and the web/desktop tests for the panel pass.

## 6. Plan (one PR per slice, failing-first tests)
S0 docs: this PRD as docs/design/worktree-cleanup-async.md (+ terra plan review).
S1 contract + host single flight + immediate answer + progress publishing (R1-R3), with client consumption (R8, coordinated with UX).
S2 batched repository facts + pre-filter + bounded heavy work (R4-R6) with the spawn-count test (A2).
S3 measurements A1-A7, devlog, GOAT 1 comparison.

## 7. Risks
- Contract change across web/desktop/mobile/v1 seam: keep additive, codegen, update fakeHost.ts.
- Batch merged-check semantics must equal the per-worktree check (squash merges, deleted upstreams): keep the old per-worktree path as fallback when the batch answer is unknown.
- Concurrency with automatic ticks and manual remove_worktree: one run lock, existing per-worktree locks.
