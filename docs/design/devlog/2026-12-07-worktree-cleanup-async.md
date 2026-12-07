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

## Plan review R1 (terra gpt-6.1-terra xhigh, thr_dae9b1655159bea37757318a9987deb4): BLOCK, resolved as follows

- P1 A2 scope: A2 counts **every** git process of the run through the runner (plan, pre-move checks,
  snapshot, removal core, expiry, every pass), broken down by phase. The removal core is trimmed only where a
  test proves equal safety (e.g. the three identity `rev-parse` calls answered by one). If the total still
  misses ≤ 3/repository + ≤ 4/removal candidate, the measured gap goes to the owner before A2 is claimed.
- P1 old-client semantics: the immediate answer is opt-in. `host_status.storageCleanupBackground` (capability)
  and an optional `background: true` on `run_storage_cleanup` and `respond_worktree_cleanup_preview`. A
  client sends it only when the host advertises it. Without it the host keeps today's meaning: the command
  waits for the run it started or joined and answers with that run's report or its error (single flight
  still applies, so repeated old confirms join one run instead of queueing).
- P1 synchronization: one `preview_lock` (std mutex) around every preview-file read-modify-write (`gate`
  and `respond`); a preview generation counter bumped by `respond` on a change under that lock, and each
  pass records the generation it gated with. Lock order: preview_lock is never held while taking the flight
  lock. `respond` writes, releases, then takes the flight lock: an active flight records the generation as
  a follow-up request; no flight starts one. The run task decides "another pass" vs "finished, slot
  cleared" in one flight-lock section, so a late change either lands before that decision (another pass) or
  finds no flight (new run). A drop guard clears the slot and publishes `finished` with an error if the task
  panics or is aborted; awaiters watch the run state and return an error when it ends without a report.
- One logical report per run, published once at the end: the last pass's entries plus the removed/failed
  entries of earlier passes; counts removed/failed summed, kept from the last pass. Progress `checked`/`total`
  are cumulative across passes (monotonic); `counts.kept` is the current pass's.
- P1 fresh authorization: the pre-move `scan_one` keeps its fresh `host_context` and fresh worktree list; the
  run's cached root→repository map only picks which registered root to re-verify, and that root is re-read
  fresh (one `worktree list`); any mismatch falls back to the full `registered()` walk. HEAD and
  conditional `local_changes` re-checks stay. Only the unread status/ahead probe goes.
- P2 batching: a positive batch answer only when the worktree HEAD equals the observed branch tip and the
  default ref is the one `integrated_with_default` resolves; everything else (detached, advanced HEAD,
  negative membership, no remotes, deleted default, detached project HEAD) uses the old per-worktree path.
  Managed records are grouped by canonical main checkout.
- P2 schedule: the loop never awaits the run. Tick arm: skip while a flight exists, else start. Wake arm:
  follow-up request on the active flight, else start. No backlog of delayed ticks.
- P2 phone: verify the phone denial with the existing `phone.rs` test rather than assert it; A4 includes
  progress during a blocked plan; A1 timing includes the preview fsync under load; S3 runs all A8 checks and
  PC1's console check.

## S1 (contract, single flight, background answers, progress, client): built

- Contract (`crates/goat2-contracts`): `StorageCleanupRun` (+ `CleanupRunId`, open `StorageCleanupRunState`), host
  frame `storage_cleanup_run {subId, run}`, `CommandValue.storageCleanupRun`, optional `background` on
  `run_storage_cleanup` / `respond_worktree_cleanup_preview` (closed deserializers updated),
  `host_status.storageCleanupBackground`; TS/schema regenerated, fixtures added.
- Host: `goat2-host-worktree/src/worktree/storage.rs` flight slot (begin / join / skip, generation-scoped follow-ups,
  id-scoped finish and abandon), preview lock + generation; `goat2-host-core/src/worktree/cleanup_run.rs` run task
  (passes, one merged report, drop guard, throttled progress with a 500 ms ticker), `respond` on the preview lock,
  `run_command` / `respond_and_publish` with opt-in background answers, non-awaiting schedule (tick skipped, sweep
  request = follow-up); `goat2-host-ws` feed sends the report then the run, each only on its own change.
- Client: `apps/web/src/host/client.ts` feed carries `run`; with the capability a confirm / Delete now asks for a
  background answer and then follows that run id on the feed to its end (its report or error), so every screen keeps
  "answered = done" without a long request; older hosts keep the retained request. Panel shows
  "Cleaning up: N of M worktrees checked" (9 catalogs) and stays disabled while the host reports a run; Storage's
  Delete now shows Deleting… for any running run. fakeHost: `serveCleanupRuns({hold})`, `finishCleanupRun()`.

Proof (Mac mini, kache, base `b8d59b7c54`):
- RED at the base: `five_confirms_while_a_pass_runs_join_one_run` (old wire) failed, `left: 0, right: 2` (a repeated
  confirm ran its own run after the first removed both). GREEN after S1.
- `cargo test -p goat2-host-core worktree::` 67 passed (new: background answers < 1 s each while a pass waits, one run
  id for five, progress → finished with the report's counts; confirm after the gate → one more pass that removes;
  tick skipped + sweep request = one more pass); `cargo test -p goat2-host-worktree` (flight unit tests) passed;
  `cargo test -p goat2-host --test inbox_frames --test remote_panels --test worktree_threads --test worktree_restore
  --test admission` passed; `cargo test -p goat2-contracts` passed; `cargo test -p goat2-host-ws` 242 passed;
  `cargo clippy -p goat2-contracts -p goat2-host-worktree -p goat2-host-core -p goat2-host-ws -p goat2-host-ports
  -p goat2-host --all-targets -D warnings` clean; `cargo fmt --check` clean.
- Web: `vitest --project unit` storageCleanup / lateMutations / worktreeCleanup / storageSettings 35 passed;
  `vitest --project browser` worktreeCleanup + WorktreeSettingsSection 11 passed; `tsc -p apps/web` clean;
  `pnpm check:ratchets` pass; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN (S1): loaded 50-run proof (S3, A6), Windows (S3, A7), Playwright e2e.

### S1 code review R1 (terra, BLOCK) and fixes

- P1 lost run end: the host's run feed (`storage.rs` `RunFeed`) keeps the latest state and the last 8 ended runs with
  publish sequence numbers; the ws feed sends every state after the last one it sent (subscribe replays the kept ends),
  so a run's end is never coalesced away by the next run; the client keeps ended runs by id (last 32).
- P1 waiter on refusal/close before the first report: the waiter judges the state after it registered and settles
  `unknown_outcome` when the feed is not ready with no subscription (refused or closed). RED on the S1 client
  (`settles when the connection drops before the cleanup feed's first report` timed out at 5 s), GREEN now.
- P1 abort before first poll: the run's guard is built before the task is spawned and moved into it, so dropping
  the unpolled task ends the run, frees the slot and drops `done`. RED with the guard armed only on first poll
  (`a_run_aborted_before_it_ran_still_ends_and_frees_the_slot`: slot stayed held), GREEN now.
- P2 report before end: the ws feed re-checks the report before sending any ended run
  (`storage_cleanup_feed_tests::a_run_end_is_sent_before_the_next_run_and_after_its_report`: late subscriber and
  coalesced updates both give report, run a finished, run b running). A joined run that already ended answers with
  that end (error included) on the client and is looked up in the ended runs on the host.
- UX light check (lane UX, APPROVE at `ae86d73430`): ru progress string without the plural noun (P3 1). P3 2 (toast
  title for a run that failed mid-way) and 3 (`aria-describedby`) fix forward.
- Unrelated flake seen once under parallel load: `carried_checkout_retries_failed_setup_without_reusing_consumed_ref`
  ("Git exited while something it started still held its output open" in snapshot capture); 5/5 alone.

### S1 code review R2 (terra, BLOCK) and fixes; narrow recheck requested

- P1 eviction: `StorageCleanupRun.number` (1, 2, ... per host start; runs never overlap). The client keeps the highest
  number it saw (reset whenever the feed closes, is refused or is dropped) and settles a waiter `unknown_outcome` once a
  higher-numbered run arrives without its run's end. RED on the R1 client
  (`answers unknown_outcome when a later run shows up without this run's end` timed out at 5 s), GREEN now; explicit
  refusal before the first report is tested too.
- P2 report pairing: `StorageCleanupReport.runId` (optional, additive); the client attaches a report to a run's answer
  only when it names that run (the accepted-time report is dropped from a background answer). The ws test now also
  covers two runs that both ended before a late subscriber (latest report, then every kept end in order).
- Proof: `cargo test -p goat2-host-worktree storage` 4, `-p goat2-host-ws storage_cleanup_feed` 1,
  `-p goat2-host-core removal_tests::` 32, `-p goat2-contracts` all, clippy (6 crates) clean; web unit 40,
  browser worktreeCleanup 7, `tsc -p apps/web` clean, ratchets pass, discipline 0.

### S1 load proof (A6, S1 tests)

Mac mini (10 cores, not juns-MacBook-Pro), head `43ca38fea8`: `~/.cache/goat2/scratch/wc/load.sh` ran the five cleanup
timing tests (`removal_tests::five_confirms`, `background_confirms`, `a_confirm_after_the_gate`, `a_tick_during`,
`a_run_aborted`) 50 times (2 parallel copies x 25, `RUST_TEST_THREADS=4`) with a `yes` busy loop on every core:
50/50 passed (load average 26 at the end); every busy loop reaped (`pgrep -l -x yes` 0). terra narrow recheck of R2:
APPROVE at `43ca38fea8`.

## S1 landed

`7a1e9798c6` (#4189), squash with fast checks green on `8815dc453d` (Fast Rust, Fast TypeScript, PR Fast Gate, Windows,
Repo Hygiene, UI screenshot, v1 packages).

## S2 (batched repository facts, pre-filter, bounded heavy work): built

- Counting (A2): `goat2-host-worktree` `git::spawn_log` (feature `test-support`) records every git `Git::run` starts,
  by folder, operation and subcommand.
- Plan in two steps (`cleanup_run.rs` `plan_facts`): step 1 decides every rule that needs no git (R5: pinned, live,
  shared, project checkout, fresh, age/settled/archive/keep-recent); step 2 reads each repository once (`RepoFacts`:
  branch tips, remote-tracking tips, and with remotes one `rev-list --stdin` naming the HEADs with commits on no
  remote) and checks each reached worktree at most two at once, one under host pressure (R6). `commits_saved` answers
  from those facts only when they decide (every commit on a remote; HEAD is another branch's tip) and otherwise makes the
  same per-worktree call as before; `worktree_unchanged` reads its compare ref once per repository and keeps one exact
  `merge-base --is-ancestor` per worktree. `status` is read only when a snapshot does not cover local changes (it was
  read and ignored before).
- `inventory::scan_with` lists each main checkout once (it listed once per managed record).
- Pre-move check: `inventory::still_listed` (fresh context and worktree list; the registered root that is the
  worktree's repository re-read; any other case or a mismatch takes the full registration check; no unread probe).
- Removal core: the three identity `rev-parse` calls are one call printing the same three lines.
- `Git::run` hands git the plain form of its working folder (verbatim `\\?\` paths on Windows, R6).

Measured (`cleanup_measure_150_worktrees_in_3_repositories`, ignored test run by hand; 3 repositories x 50 worktrees under
`~/.cache/goat2/scratch/wc/a1`: per 10, one with a commit only it has, one with uncommitted changes, one fresh, seven
clean and old; preview on, rule "no thread uses it", snapshots on; Mac mini):

| | before S2 (S1 code) | after S2 |
|---|---|---|
| confirm answer (A1) | 20 ms | 21 ms |
| preview run, git processes | 410 | 41 |
| confirmed run, git processes | 9042 | 7944 |
| confirmed run, time | 59.7 s | 54.5 s |
| removed / kept | 120 / 30 | 120 / 30 (same reasons; the set is fixed by the fixture's names) |

Preview-run breakdown after: per repository 1 `worktree list` + 2 `for-each-ref` (tips, remote tips), plus one
`for-each-ref --contains` for each of the 15 worktrees whose commit no other branch has as tip, plus per-pass constants
(snapshot/trash expiry, settings). That meets A2's shape (<= 3 per repository + <= 4 per candidate) for everything up to
the removal. The confirmed run still spends about 66 git processes per removed worktree, almost all in the removal core
(snapshot capture, `verify`, the move and the re-hash: ls-files 16, rev-parse 19, write-tree 7, commit-tree 6, add 4
per removal). R7 keeps that work; trimming it is not a one-for-one rewrite, so A2's per-removal target is missed there
and goes to the owner with these numbers.

Proof: RED on the S1 plan code, `the_plan_reads_each_repository_once` spent 24 cleanup git calls for 8 worktrees (a
`rev-list`, a `for-each-ref` and a `status` each), GREEN now with 4. `repository_facts_answer_as_the_per_worktree_checks_do`
(with and without a remote: on a remote, another branch's tip, contained, alone, detached; the default-branch check with
a remote default, the project branch, a detached project HEAD) and `still_listed_matches_scan_one_with_fewer_git_calls`
(2 git calls against at least 5; hint not a project and project gone from the context take the full check).

## S2 review (terra, full): APPROVE at `319fc028e1`

No P0/P1. P2 handled in S3: `spawn_log` now records a git once it started (it counted attempts); the saved-commit facts
are read at planning (remote and branch tips), and the check right before the move re-reads the worktree, its HEAD,
ownership and live threads but not those refs. That plan-to-move window existed before S2 (the per-worktree
`for-each-ref --contains` ran at planning too); batching makes it as long as the pass. It is not claimed to be
re-validated at the move. Load proof on `319fc028e1`: 50/50 (the five S1 timing tests plus
`the_plan_reads_each_repository_once`, busy loop on every core, Mac mini).

## Owner decision on A2 (coordinator, 2026-12-07)

(a) for S2/S3: A2 is met for everything up to the removal (preview run 410 -> 41 git for 150 worktrees in 3 repositories:
3 per repository + 1 per worktree whose commit no other branch has as tip); the removal core stays as measured, about 66
git per removed worktree (per removal: ls-files 16, rev-parse 19, write-tree 7, commit-tree 6, add 4, config 3, diff 3,
for-each-ref 3, status 1, read-tree 1, update-ref 1, worktree 2). After S3: one narrow slice (b') de-duplicates identical
read-only git calls inside one removal, keeping write-tree/commit-tree/add, the verify step and the move as they are,
proven by byte-identical snapshot commits/trees on the dirty, untracked, ignored, submodule and symlink fixtures and a
before/after count; stop and report if it saves under 30 % of the core.

## S3: acceptance

| | result | evidence |
|---|---|---|
| A1 | confirm answers in 21 ms with 150 worktrees in 3 repositories; the run completes; removed/kept 120/30 with the same reasons before and after S2 | `cleanup_measure_150_worktrees_in_3_repositories` (by hand); `background_confirms_answer_at_once_and_progress_ends_with_the_report` (< 1 s per answer while a pass waits) |
| A2 | planning met (3 per repository + 1 per unresolved candidate); removal core missed, owner decision (a) above | `the_plan_reads_each_repository_once` (RED 24 on S1 code, GREEN 4); measurement table in S2 |
| A3 | five confirms: one run, one report, one run id | `five_confirms_while_a_pass_runs_join_one_run` (old wire, RED on base), `background_confirms_answer_at_once_and_progress_ends_with_the_report` |
| A4 | progress while running, then a finished state with the report's counts, report before the run's end | same test; `storage_cleanup_feed_tests`; `inbox_frames` |
| A5 | snapshot before move; kept without snapshots; a thread that turns live mid-run keeps its worktree; unreadable status keeps; restore works | `storage_cleanup_previews_first_then_removes_after_confirm`, `scheduled_storage_cleanup_respects_preview_and_keeps_dirty_without_snapshot` (worktree_threads), `a_thread_that_turns_live_mid_run_keeps_its_worktree` (new), `unknown_keep_when_policy_fails_closed_as_any_local_files`, `cleanup_then_status_and_restore_from_snapshot` (worktree_restore) |
| A6 | 50/50 under a busy loop on every core, `RUST_TEST_THREADS=4`, twice (S1 head, S2 head) | load script under `~/.cache/goat2/scratch/wc/` |
| A7 | Windows PC1 (desktop-7ita50e) at `319fc028e1`: storage 4/4, removal 1/1, `worktree::cleanup_run` 6/6 (incl. the repository-facts, still_listed, fail-closed, trash and folder-age tests), `storage_cleanup_feed` 1/1, contracts 659/659, `inbox_frames` 7/7; no visible console window in any step (window-show hook). `worktree_threads` 13/19 fails identically at the pre-lane base `815bd9294f` (Unix `find`, setup scripts, managed identity: pre-existing Windows gaps). `worktree_restore` 4/9 vs 6/7 at base: two extra failures are OS error 32 (file in use) on the test's own `remove_dir_all`, a kind the base also shows once. Rerun 5x each, serially: base `815bd9294f` 3/5 and 1/5 passes, `319fc028e1` 4/5 and 0/5 (4/10 both), all failures the same OS error 32: a Windows flake that predates the lane | delegated task `thr_c2e0666f8a134772ad690fb0f92aad6f` |
| A8 | cargo test of touched crates, `pnpm -r typecheck`, `pnpm check:ratchets`, web/desktop panel tests | S1 and S2 sections; fast CI green on both PRs |

GOAT 1 (origin/dev `98ff572b9c2`, `storageCleanupWorker.ts:14-59`, `storageCleanup.ts:1078-1095`): a capacity-1 worker; a
confirm awaits the whole sweep (`runNow`) and a seen queues one (`requestSweep`); no progress and no immediate answer.
GOAT 2 keeps the coalescing (one run, a sweep request = one more pass) and adds the opt-in immediate answer, the progress
feed and per-repository reads. GOAT 1 parity gaps that predate this lane and stay open (terra, `storageCleanup.ts:650-665,
696-728`): other-home bindings, linked-worktree/branch change and settlement grace checks, and `shipped()`/PR merge state
for `worktree_on_merge`.

What did not improve (LOOP-PESSIMIST): the confirmed run over 150 worktrees still takes about a minute and about 66 git
processes per removal; the answer and the UI no longer wait for it, but the machine still pays it. The hypothesis that
per-worktree reads dominated died for the removal path (they dominated only planning). Evidence that would refute the
direction: a removal-core trim (b') that cannot keep snapshots byte-identical.

## b' (dedupe read-only git inside one removal): stopped under the 30 % bar

Trace of one cleanup removal of a dirty worktree (by-hand `cleanup_trace_one_removal`, full git argument lines, not
landed): 63 git calls in the removal core (plus 6 for planning and 9 from the host's own background probes). The core
runs the snapshot capture sequence (about 16 calls: `--absolute-git-dir`, `for-each-ref refs/worktree refs/bisect`,
`ls-files -u`, `ls-files -s -v`, `ls-files --debug`, `diff --name-only HEAD`, `ls-files --others`,
`rev-parse HEAD^{commit}`, `write-tree`, `commit-tree`, `--git-path index`, `config core.sparseCheckout`, `add -A`,
`ls-files -s`, `write-tree`, `commit-tree`) three times: the capture, the snapshot store's check after writing the ref,
and the removal's verify right before the move. The repeated reads of the index, diff, untracked files and HEAD are what
the two verifications are made of (they prove nothing changed since the snapshot), so they cannot be computed once without
changing the verify step. Only invariant reads can: `--absolute-git-dir`, `--git-path index`, `core.sparseCheckout` and
the `refs/worktree refs/bisect` listing, 3 runs each, at most 8 calls saved of 63 (12.7 %). That is under the
coordinator's 30 % bar, so b' is not built; reported instead. A larger cut would need dropping one of the two back-to-back
verifications, which the decision keeps as they are.
