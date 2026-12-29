# A start date for routines (#7657)

## Goal

A routine can wait for a date. "Monday, January 18, once", asked for on December 28, runs on January 18 only and starts no
model on January 4 or 11. `startsAt` is the counterpart of `expiresAt` (#7172).

## Baseline & Audit Evidence

Baseline `6fb06edf28` (2026-12-28). Observed by reading the code:

- `compute_next_fixed_time_in_tz` (`crates/goat2-host-ports/src/scheduled_tasks/time.rs`) always takes the nearest weekday.
- `expiresAt` is on the stored record, the agent tools and `ScheduledTaskView`. The WebSocket create and update frames, the
  routine form and the phone apps do not have it. The agent tool catalog accepts it but does not list it (open PR #7667).
- `TaskRecord::live_at` is asked before every webhook, app, MCP and thread event start, and a webhook endpoint is held while
  it is false. Nothing but a routine write opened a held endpoint again.
- The failure retry (`quiet_endings::apply_failure_backoff`) moves the next run closer without asking the schedule.

## Decisions

| Id | Decision | Why |
|---|---|---|
| D1 | The routine may run in `[startsAt, expiresAt)`. A run due exactly at the start counts. `startsAt >= expiresAt` is refused, on create and against the stored value on update. | The end was already exclusive. "Start at 09:00" with a 09:00 schedule must not skip a week. |
| D2 | A start in the past is accepted. | It only says the routine has started. A past end is refused because such a routine could never run. |
| D3 | An interval first runs at its start. | That is what "every two hours from Monday 09:00" says. Without a start it still first runs one interval from now. |
| D4 | The slot itself must lie at or after the start, before the top-of-the-hour stagger is added. | Otherwise a 09:00 slot staggered to 09:03 would run for a start at 09:02. |
| D5 | Webhooks and events are held back as well. The ticker opens a webhook endpoint within five seconds of the start and tries again if that fails, which also covers a webhook that arrives from another computer after its start. A test event or a replay is refused before the start. | Same rule as the end. A test event stands for a real one, and a paused routine refuses it too. |
| D6 | A manual run of a timer works before the start. | A person or agent asked for that run, and a paused routine can be run by hand too. |
| D7 | A changed start moves the next run only when the old or the new start is still ahead. | Editing a start that is past must not restart an interval's count. |
| D8 | A start set while a run is under way counts at once: the claimed run does not start, an unconfirmed claim is not put back, and a failed run is not retried before it. | Each of these keeps a due time from before the change. |
| D9 | A routine with a start stays on its computer when its bot moves. | An older computer refuses an archive with an unknown field, as for the end. |
| D10 | The web app shows start and end and does not edit them. | It has no editor for the end either. Agents set both. |

## Review

Round 1 (`gpt-6.1-terra`, xhigh, on `eb7737cf9e`) reported four P1 and two P2 findings. Fixed with tests: a start set between
the claim and the dispatch, a start set between the claim and its release, an endpoint left held after a transfer, an endpoint
that failed to open and was not tried again, and a run by hand before the start that hid a one-time routine as completed. The
sixth, a webhook test request before the start, is refused on purpose and now says why.

Round 2 (same model, on `a4c7ebffc1`) reported one P1 and three P2 findings. Fixed with tests: a start set while a run waits for
the first provider list, and an endpoint left held when restoring a bot could not open it. Left as they are: a routine saved in
the very millisecond of its start waits for the next slot, and a run asked for in the terminal is dropped when its start is moved
later in the moment before it begins.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/routine-starts-at-7657` | everything above | see the pull request |

## Verification Proofs

The commands and results are in the pull request. Failing first: with the field stored but not yet used, the new scheduler tests
fail. Without the web change, the three new web tests fail.

## Open Gaps

- No date fields in the routine form, for the start or the end.
- PR #7667 changes the same lines of `schedule.json`. The second one to land needs a small merge.
