# 2026-12-07 worktree cleanup: immediate answer, single flight, fewer git processes (lane WC)

Lane `goat2_worktree_cleanup_async`. Brief: [PRD](../worktree-cleanup-async.md). Base: origin/goat2 `6910655fb7a`.

## Findings at the base (beyond the PRD)

- The run already scans unprobed (`scan_with(.., probe=false)`, GOAT 1 #3757): git status runs only for
  worktrees a rule reaches. The per-worktree cost sits elsewhere:
  - `scan_with` runs `git worktree list` once per project root **and once per managed record**
    (`inventory.rs` managed_records loop), so it is O(managed worktrees) list calls, each rebuilding facts.
  - Each removal's pre-move check calls `scan_one` → `registered()`, which runs `git worktree list`
    for every project root until one matches (O(projects) per removal), and then probes status + rev-list
    whose results the check never reads.
  - Per reached candidate: `rev-list --count`, `for-each-ref --contains` (when ahead > 0), `status`,
    `ls-files --ignored` (any-local-files), `integrated_with_default` (`remote`, default branch, `merge-base`).
  - The removal core (`removal.rs` + `snapshot.rs`) makes about 15-20 git calls per actual removal
    (identity rev-parses, ls-files, snapshot add/write-tree/commit, update-ref, verify). R7 keeps it as is.
- `respond()` holds the run lock (`blocking_lock`) while it writes the preview file, so a confirm during a run
  waits for the whole run before it even answers.
- GOAT 1 (origin/dev `98ff572b9c2`, `storageCleanupWorker.ts`, `storageCleanup.ts:1078-1096`): a capacity-1
  worker; `runNow` shares one pending completion across callers but waits for the sweep; `requestSweep`
  coalesces to one queued sweep; confirm = runNow, a first seen = requestSweep.
- Phones never run cleanup (`phone.rs` denies run/respond/subscribe; `phonePolicy.ts` lists them
  desktop-only), so R8's phone clause has nothing to render.

## Plan

### S1 contract + host single flight + immediate answer + progress (R1-R3, R8)

Contract (additive; `crates/goat2-contracts/src/storage_cleanup.rs`, codegen, fixtures, v1 seam, fakeHost.ts):
- `StorageCleanupRun { runId, state: running|finished (open enum), trigger, startedAt, finishedAt?, checked,
  total, counts {removed, kept, failed}, error? }`.
- New host frame `storage_cleanup_run { subId, run }` on the existing `subscribe_storage_cleanup`. A separate
  frame keeps progress ticks from resending a report of up to 4 MiB, and older clients drop unknown frame types
  (`wire.ts:257`, `cli/client.rs:315`); the closed `storage_cleanup_report` frame is unchanged. On subscribe:
  the report frame first (as today), then the run frame when this host has started a run.
- `CommandValue.storageCleanupRun` (optional). `run_storage_cleanup` and `respond_worktree_cleanup_preview`
  answer with the latest finished report (unchanged field, may be absent) plus the accepted run.

Host (`goat2-host-worktree/src/worktree/storage.rs`, `goat2-host-core/src/worktree/cleanup_run.rs`,
`commands.rs`, `goat2-host-ws/src/ws/mod.rs`):
- `StorageCleanup` gains the run watch and a flight slot (`std::sync::Mutex<Option<Flight>>`: run id, a
  coalesced follow-up request, completion notify) and its own `preview_lock` for the preview file, so
  `respond()` no longer waits for a running pass.
- `start(host, trigger)` → the run snapshot. No flight: create one, publish `running`, spawn the run task
  (`host.track`), return. A flight: return its snapshot (join).
- The run task runs passes of today's `run()` body under the run lock. A confirm or first seen that
  **changed** the preview while a pass runs sets the follow-up flag (that pass may have gated before the
  confirm and remove nothing); the task then runs one more pass under the same run id, so one confirm is never
  lost and N confirms never queue N runs. Each pass publishes its report; the last one publishes `finished`.
  A pass error ends the run `finished` with `error` (no report change), and is logged.
- Schedule: an interval tick while a flight exists is skipped (G2); an explicit `request_sweep` wake (thread
  deleted/archived) during a flight sets the follow-up flag (GOAT 1 capacity-1 parity).
- Progress: `total` = managed candidates after the scan; `checked` counts each candidate once it has its final
  outcome (kept at plan, or after its removal); published at start, after planning, at most every 500 ms
  while running, and at the end. Final counts equal the report's counts.
- `run(host, trigger)` stays as start-or-join + await completion (tests, internal callers).

Client (coordinated with lane UX, thread thr_230178aeeca24b1d9ae19aa6d032a091):
- `client.ts` cleanup feed carries `run`; `worktreeCleanup.tsx`/`WorktreeCleanupPreviewPanel.tsx` show
  "Cleaning up… N of M checked" and disable "Clean up now" while `run.state === "running"`; the Storage page's
  run button (`storageSettingsHost.ts`) uses the same state. fakeHost.ts emits run frames.

Tests first (RED at the base): confirm answers before a pass that is blocked mid-plan finishes; five confirms →
one run id, one report; progress frames then a finished frame; confirm during a gated automatic pass gets
a follow-up pass that removes; tick during a flight is skipped. Existing host tests that read the report from
the command answer switch to awaiting the run.

### S2 batched repository facts + pre-filter + bounded heavy work (R4-R6, A2)

- Count git spawns through the runner: an optional shared counter on `Git` (`Git::counted`) and a host test
  hook that injects the run's `Git`; A2 test on a fixture repository set.
- `scan_with`: one `worktree list` per distinct main checkout (managed records grouped by `main_checkout`
  and skipped when that repository is already scanned).
- Per repository per run (cache inside the run): remotes, primary remote and default branch, project HEAD ref,
  and one `for-each-ref --merged=<default ref> refs/heads` answer for `worktree_unchanged`; a worktree whose
  HEAD is not a branch tip in that answer falls back to today's `merge-base --is-ancestor` (unknown → fallback,
  never a guess).
- Pre-move check: `scan_one` without the unused status/rev-list probe and with the run's cached
  root→repository map instead of a `worktree list` per project root; it still re-reads the worktree list
  and fails closed on any mismatch.
- Per-candidate checks (`with_ahead`, `saved_by`, `local_changes`, merged fallback) run with concurrency 2,
  1 when host pressure admission is constrained; removals stay sequential (R7). Every git goes through `Git`
  (NoConsoleWindow) with `plain_path` on cwd.
- A2 is reported as plan + pre-move checks (target ≤ 3 per repository + ≤ 4 per candidate) and the removal
  core per actual removal separately (unchanged, safety work).

### S3 measurements and devlog (A1-A7)

150 worktrees / 3 repositories under `~/.cache/goat2/scratch/wc/`: answer time, spawn counts before/after,
same removed/kept set; 50 loaded runs of the timing tests on this Mac mini (not juns-MacBook-Pro); Windows on
PC1 through a delegated task.

## Progress

- S0: PRD committed (`af646c85fb`); this plan sent for terra review.
