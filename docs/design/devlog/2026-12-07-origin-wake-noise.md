# Origin wakes: one completion notice per launched thread's work

## Goal

A thread launched with `thread.launch` or remote `task.create` (a `$loop` lane, a worker) wakes the
thread that launched it once, when its work is done:

- A turn that ends while the lane still waits on its own children, workers or an active goal sends
  nothing.
- A run that already delivered `origin.report(completed|failed)` sends no second "completed
  (observed by GOAT)" wake.
- Failures, questions and failed workspace preparations still wake at once.

This is the same on this machine and over Pen 2.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `046485fd11` (2026-12-07).
- Reported (owner, 2026-12-07): launched loop lanes woke their origin at the end of every
  intermediate turn (10+ per lane). Each `origin.report(completed)` was followed a few seconds
  later by a second "completed (observed by GOAT)" wake for the same run (8/8 lanes, coordinator
  thread).
- Observed (code at `046485fd11`):
  - `crates/goat2-host-core/src/mcp/remote_dispatch.rs` `spawn_remote_completion_watcher` and
    `spawn_local_completion_watcher` wake the origin for every `LogEvent::RunFinished`, with no
    check for running children, goals, or a report the worker already delivered.
  - `origin_report` leaves no mark that the watcher reads (Defects A and B).
  - The local watcher had no needs-input wake (the remote one had).
- Observed (log scan of finished lanes on one lane machine):
  - Lanes register their local `task.create` workers as children (`child.started`).
  - None of them had a `goal.updated`.
  - One lane ended two turns with children still running, then sent two terminal
    `origin.report`s before its last run end. Today that gives 3 GOAT-observed wakes plus the
    reports; with this change it gives the reports only.
- Observed (GOAT 1, `origin/dev` `98ff572b9c`):
  - `apps/server/src/mcp/launchWatch.ts` `discoverRuns`/`wentOn` report a launched thread each
    time it goes idle and skip a run the thread went straight on from. They do not hold for
    children or goals.
  - `apps/server/src/remoteReports/RemoteDispatchCoordinator.ts:566-585` sends agent terminal
    reports to the inbox (only `needs_input` wakes), so GOAT 1 had no report plus run-end pair.

## Decisions

- **New default, no contract option (lane OW, owner requirement 3 allows either).** A completed
  run end is held while the thread is busy. Busy means any of:
  - an active run, or inputs queued or starting
  - `Fold.runningChildIds` not empty
  - an active provider goal (on the card)
  - a launch or remote dispatch of its own that asked for a wake and has not reported a
    completed or failed result
  
  The held wake (one per thread, the newest run) is sent once the thread is idle. A run that
  delivered a terminal `origin.report` is settled and sends nothing more. Failed, interrupted and
  unknown run ends, questions and failed preparations are unchanged and wake at once.
- **A watcher that is behind the log judges an older run end by the log as it stood then.**
  - It counts children still unreported at that point and the goal status at that point.
  - A run end is intermediate when the next run carries an input accepted before it ended
    (GOAT 1 `wentOn`).
  - A run started by a message that arrived after the thread went idle does not make the earlier
    run end intermediate, so a replay after a restart still reports it
    (`delegation_delivery::a_replayed_remote_run_end_carries_that_runs_own_report`).
  - When the watcher has caught up, the current fold is the state at that run end.
  - A held run end is released only after the watcher has read the whole log.
- **Awaited results are bounded.**
  - The origin settles an awaited dispatch only after the result's wake is in its log.
  - A local launch counts only while its thread exists.
  - Every awaited result stops counting after 24 h, the remote delivery deadline.
  - Bindings are never removed, so a worker that vanished must not hold its launcher's wake
    forever.
- **The local watcher now wakes the launcher on `request.opened` while it is still open**, as the
  remote watcher already did (owner requirement 4: both watchers behave the same).
- **State is saved additively in the dispatch state file**: `completionGates` and
  `awaitedResults` maps with serde defaults. A restart resumes from `completionSeq`, re-decides
  what it catches up on and releases a held run end once idle. Wakes it skipped are not sent again.
- **Coordinated with lane AT** (agent attachments, Mac Studio) before touching
  `remote_dispatch.rs`: no overlapping hunks; AT rebases onto this branch if this lands first.

- **Review round 1** (terra xhigh, [Review r1](goat-thread://v1/thr_637ad544a2bed4b642b0ed766b12cf41)) at `d922cae603`: CHANGES, 4 P1 and 1 P2.
  - Fixed: a held run end with no further log line was checked only on new lines. While it holds
    one, a watcher now rechecks every 60 s (deleted launch, 24 h expiry, refused local wake).
  - Fixed: a launch result received through `thread.wait` did not settle the awaited entry. It
    now does.
  - Fixed: a run that delivered a terminal `origin.report` and then failed woke twice. A terminal
    report now settles its run whatever the outcome.
  - Rebutted: a held release racing a new run's `origin.report`, and marking the report only
    after delivery. The race needs a new run to start and deliver a report between an idle check
    and the send that follows it at once; the worst case is one extra wake about the previous run.
    Marking only after delivery is deliberate: marking before would turn a failed delivery into a
    lost notice. Duplicate is preferred over loss.
  - P2 fixed forward: the restart test now reopens the host from its data folder.

- **Review round 2** (same reviewer) at `690734a189`: CHANGES, 2 P1. The round-1 fixes and
  the P2 downgrade of the release/report race were accepted. Both new P1s concern a watcher
  behind the log. Fixed at the next commit:
  - Each awaited result now records the waiting thread's log position when it started and when
    its result's wake was appended (`sinceSeq`, `settledSeq`).
  - A lagging watcher asks whether the result was pending at that run end, so a result that
    settled after run 1 no longer makes run 1 look idle. Settled entries are kept up to 48 h for
    this, then pruned.
  - The gate keeps up to 64 self-reported runs instead of one, so two reports before a catch-up
    each settle their own run.
  - Failing first: with the old rules (pending judged by the current state, only the newest
    reported run counted), the two new catch-up tests failed with exactly the duplicates the
    review described: `[await-1, await-2]` and `[rpt-1, rpt-3]`. With the fix they pass.
  - Two rounds is the cap (AGENTS.md review rules), so no third round; these two fixes are
    verified here.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_origin_wake_noise` | lane OW | completion gate, watchers, docs, tests | see PR (2026-12-07) |

## Verification Proofs

- Failing first, on base code with only the new tests (`cargo test -p goat2-host --test remote_dispatch_pen2 origin_wake_gate`): 6 failed, 3 passed.
  - Failed: A1 child local and remote, A2 report local and remote, remote worker, local question.
  - Passed: failed turn local and remote, remote question. These keep current behavior.
- Branch: same command, 9 passed.
- `cargo test -p goat2-host-core --lib mcp::remote_dispatch` after round 1: 27 passed, including the gate rule unit tests and these two:
  - `a_held_run_end_survives_a_host_restart_and_wakes_once_when_the_goal_ends`: the host is reopened from its data folder.
  - `a_held_run_end_is_sent_when_what_it_waited_on_expires_without_a_log_line`.
- `cargo test -p goat2-host --test remote_dispatch_pen2` after round 1: 86 passed.
- Full touched crates at `d922cae603` (`--no-fail-fast`): 2692 passed, 4 failed.
  - One was this branch's (the replay test). It is fixed above.
  - Three are settings key counts, 37 against 36. They fail the same way at base `046485fd11`:
    `settings_schema_matches_host_settings_and_control_allowlist` and
    `cli_controls_running_host_without_leaking_credentials` were run there. The third,
    `environment_settings_schema_covers_all_host_settings_and_filters`, was not run at base; it
    checks the same settings schema.
- NOT RUN: full CI `lane=full` (batch-only); macOS post-merge host run.

## Open Gaps

- Defect C is fixed in its own slice (branch `goat2_fix_origin_wake_defect_c`, section below).
- A dispatch or launch the lane re-engages with `thread.send` after it reported is not counted
  as awaited again. The worst case is one extra wake, never a lost one.
- A held wake whose only remaining blocker is an awaited result past 24 h is released on the
  thread's next log line, not by a timer.

## Defect C: opting out of completion wakes kept failures silent

- Baseline: `origin/goat2` `6a58c05b5a` (2026-12-07). Checked first: no landed commit since
  #4182 and no open PR changed these wakes. Lane AT's #4199 and #4231 add attachments only; open
  #4228 and #4220 touch `remote_dispatch.rs` but not wakes.
- Observed: every watcher spawn site (launch, remote launch, both restores) ran only when
  `notifyOnCompletion && reportDelivery == wake`. A launch that opted out got no wake at all: a
  crashed run, an open question and a failed workspace preparation were all silent. The origin
  also dropped every report for a dispatch with `reportDelivery` other than `wake`.
- GOAT 1: with `notifyOnCompletion: false` a local question still reaches the launcher, with no
  completion-watch wake (`docs/parity/child-wake.md` scenario `local_question_opt_out`,
  `apps/server/src/orchestration-v2/Orchestrator.ts:5511`).
- Decisions:
  - Every launch is watched, on this machine and on another one. `notifyOnCompletion: false` or
    `reportDelivery` other than `wake` drops only completed run ends. Failed, interrupted and
    unknown run ends, questions and failed workspace preparations still wake the launcher.
  - The origin takes a report for a dispatch with `reportDelivery` `none` only when it comes
    from GOAT, not the agent, and is `failed` or `needs_input`. The agent's own reports stay
    suppressed.
  - A terminal `origin.report` settles its run only when it was delivered as a wake. A report
    that `reportDelivery: none` swallowed no longer hides a failed run end after it.
  - A launch on this machine now also wakes its launcher for a failed workspace preparation
    (key `local-preparation:<correlation>:<run>`). The remote watcher already did; the bundled
    guide already promised it.
  - Restart: an opted-out binding saved before this change has no `completionSeq`, so its
    watcher starts at the log's end and does not replay old run ends. From then on it saves its
    position like any other watcher.
  - Contract: no new field, no new required input. `watching` in the launch result still means
    completion wakes are on (its value is unchanged). `task.create` has no `notifyOnCompletion`
    and always wakes, so it is unchanged.
- Failing first, on `6a58c05b5a` with only the new tests:
  - `cargo test -p goat2-host --test remote_dispatch_pen2 origin_wake_gate`: 9 failed (failure,
    question and preparation wakes with `notifyOnCompletion: false`, local and remote; failure
    with `reportDelivery: none`, local and remote; question with `reportDelivery: none`,
    remote), 9 passed.
  - `cargo test -p goat2-host-core --lib an_opted_out_launch`: failed (no watcher after a
    restart).
  - With only the `origin.report` settle change reverted, the two
    `undelivered_terminal_report` tests fail.
- Branch: the same commands pass: `origin_wake_gate` 20 passed (11 new), `completion_gate` 7
  passed (1 new). Full touched crates (`cargo test -p goat2-host-core -p goat2-host
  --no-fail-fast`): 2747 passed, 0 failed, 9 ignored. `cargo fmt --check` and `cargo clippy
  -p goat2-host-core -p goat2-host --all-targets -- -D warnings` clean.
- NOT RUN: full CI `lane=full` (batch-only); macOS post-merge host run; a cross-version
  two-host test.

## Gate tests flaked under load (after #4290)

- Reported: full CI on `goat2` `6054981ab4` (run 47843720893, host-it-1-of-3) timed out in
  `origin_wake_gate::local_terminal_origin_report_is_its_runs_only_delivery` waiting for the
  follow-up turn.
- Reproduced on `80fddd10c9` (lane VM, 4 cores, `RUST_TEST_THREADS=4`, one busy loop per core,
  one copy at a time): 20 of 50 module runs failed. Failures were in that test and in the two
  local `..._still_wakes_on_failure` tests, which have the same pattern.
- Cause (test race): the lane ends a turn with `FakeEngine::finish_turn`, and the test sends
  it a message before the host has settled that run. The host steers the message into the turn
  that already ended, and the fake engine accepts every steer, so no new turn starts. A logged
  run showed it in all 9 failures: the follow-up text was among the fake's steer inputs. A real
  engine refuses that steer and the host queues the input, so the product does not lose it.
- Fix: `finish_and_settle` ends the turn and waits (bounded, 10 s) until the thread's card has
  no active run. It is used wherever a lane gets input right after a turn ends: a send, or a
  child's or remote worker's result.
- After: 0 of 50 failed under the same load. `cargo fmt --check` and
  `cargo clippy -p goat2-host --tests -- -D warnings` are clean.
- Review round 1 (terra xhigh, [Review r1](goat-thread://v1/thr_480768dbb9760ec2cae27b28a92d4629))
  at `be9b9ee97c`: CHANGES, 2 P1. Both rebutted with evidence:
  - Mixed versions: a new remote with an old origin still loses a failure for a
    `reportDelivery: none` launch (the old origin suppresses it and answers ok), and an old
    remote never watches an opted-out launch. Neither is a regression: both setups sent nothing
    before this change. `notifyOnCompletion: false` with `wake` delivery, the common case, works
    against an old origin. Recorded under Open Gaps; a capability handshake is a separate slice.
  - A successful `thread.report_result` followed by a failed run reaching an opted-out origin as
    completed: cannot happen. `thread.report_result` refuses a thread that is not a worker
    (`not_a_worker`, shown by a test written for it and then dropped), and the only remote work
    with workers, `task.create`, has no opt-out (always `notifyOnCompletion: true`, `wake`).
- Review round 2 (same reviewer) at `cbff2d8e21`: APPROVE, both P1s withdrawn.
- Open gaps from Defect C:
  - Mixed-version peers, as above: both sides must run this change for a
    `reportDelivery: none` launch on another machine.
  - The preparation failure text says "its run end is reported then"; with completion wakes off a
    completed run end after a Retry is not reported.
