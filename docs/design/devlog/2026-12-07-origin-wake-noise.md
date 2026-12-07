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
- **Decisions are made from the log, not from the thread's state at read time.**
  - A run end with a later `run.started` in the log is never the last word.
  - A held run end is released only after the watcher has read the whole log.
  - Without these, a lagging watcher sent a stale intermediate wake (seen in the first test run).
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

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_origin_wake_noise` | lane OW | completion gate, watchers, docs, tests | see PR (2026-12-07) |

## Verification Proofs

- Failing first, on base code with only the new tests (`cargo test -p goat2-host --test remote_dispatch_pen2 origin_wake_gate`): 6 failed, 3 passed.
  - Failed: A1 child local and remote, A2 report local and remote, remote worker, local question.
  - Passed: failed turn local and remote, remote question. These keep current behavior.
- Branch: same command, 9 passed.
- `cargo test -p goat2-host-core --lib mcp::remote_dispatch`: 26 passed, including the gate rule unit tests and the restart and goal test `a_held_run_end_survives_a_restart_and_wakes_once_when_the_goal_ends`.

## Open Gaps

- Defect C (`notifyOnCompletion: false` also drops failure wakes) is unchanged and documented in
  the bundled guide. Next step: run the watcher whenever `reportDelivery` is `wake` and drop only
  completed wakes when notify is off. That changes `watching` in launch results, so it gets its
  own slice.
- A dispatch or launch the lane re-engages with `thread.send` after it reported is not counted
  as awaited again. The worst case is one extra wake, never a lost one.
- A held wake whose only remaining blocker is an awaited result past 24 h is released on the
  thread's next log line, not by a timer.
