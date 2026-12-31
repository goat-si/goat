# Three CI flakes: settings save, stall monitor, force stop

## Goal
Three tests stop failing pull requests that did not break anything, and still fail when what they protect breaks.

## Baseline & Audit Evidence
Baseline `c848569e7cc`. Observed on 2026-12-31 on a 4-core Linux machine, unmodified code. "Load" is 12 busy loops.

| Test | Condition | Failed |
| --- | --- | --- |
| `a_parked_settings_save_holds_up_nothing_else` | load | 1 of 40 |
| `host_stall_monitor_wakes_idle_member_on_unanswered_instruction_and_caps_at_three` | load | 12 of 12 |
| `force_stop_answers_when_the_engine_never_stops` | load | 0 of 40 |
| `force_stop_answers_when_the_engine_never_stops` | `git` wrapped to answer later | 24 of 24, `pending` instead of `stopped` |

- Settings save: the test looked at the providers state once. Another task may hold it for a moment.
- Stall monitor, a production defect: a woken member counted as idle until its run started. After the alert interval the next
  alerts were spent, on ordinary threads by joining the wake already queued, so the cap was reached before the member had a turn.
- Force stop: the test stopped the run as soon as `run.started` was logged. The start still waits on real `git` processes
  then, and the paused Tokio clock runs through the stop's deadlines. That slow `git` is also the trigger on the loaded macOS
  runners is inferred, not observed.

## Decisions
- The monitor holds alerts and the cap back while its target has queued input. Dormancy after inactivity is unchanged, so a
  queue that never starts does not keep a board awake. Counting a queued member as working would have done that.
- The monitor reads the queue before the card, so a run that starts between the two reads shows up in one of them.
- A longer alert interval in the test was rejected: slower, still a matter of timing, and the defect would stay.
- The coordinator approved the production change on 2026-12-31.

## Active Branches/SHAs
| Branch | Scope | Tip |
| --- | --- | --- |
| `fix/ci-flakes-settings-board-force-stop` | the three fixes | `b0cc3e8b31` (code) |

## Verification Proofs
On `b0cc3e8b31`, Linux, same load as the baseline:

- 50 of 50 passes for each of the three tests under load.
- Force stop with `git` delayed by 0, 0.05, 0.3 and 1 s: 12 of 12 each, and 20 of 20 with 0.3 s under load.
- The settings save test fails 3 of 3 when the save is changed to hold the state. With another task holding the state for
  50 ms, the old check finds it busy 5 of 5 times and the new test passes 5 of 5.
- The monitor unit test fails when the queue rule is removed.
- Suites: `board_actor_wake` 36, `goat2-host-mcp-dispatch` lib 962, `goat2-host-core` lib 853, `goat2-board` all pass.
- `cargo fmt --check`, `cargo clippy --lib --tests -- -D warnings` on the four crates, `check-discipline` (0 findings) and
  `check-ratchets` pass.

NOT RUN: macOS and Windows, `cargo test --workspace`.

## Open Gaps
- The unit test sets the queue flag by hand. The line in the monitor loop that reads the real queue is covered only by the host
  stall test, and only when the start of a turn is slow. Next step: a host test that holds a start past the alert interval.
- The force stop tests now begin after the engine has the turn. Stopping a run during its start is not covered in that file.
- Another sender can still queue a wake between the monitor's read and its hand-over. That alert joins the queued wake, as before.
