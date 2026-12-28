# Bot work starts at once: the lane limit is removed

Base: `goat2` at `0ead223485d`.

## Problem

A bot ran at most 4 pieces of delegated work at the same time. The fifth `task.create` or
`thread.start` of a bot answered `QUEUED` with a position, and it waited until one of the four ended.
The limit was `DEFAULT_MAX_LANES = 4` in `crates/goat2-host-ports/src/bot/work_ledger/mod.rs`, counted
per bot over all its conversations and over work on other machines. No setting changed it.

It came with the bot work ledger in `357d3c2ee71` (2026-12-05), whose purpose is supervision: stalled and
silently dead workers, duplicate starts, work the person stopped, and runaway fan-out. GOAT 1 had no
such queue (the module comment said so). The general child cap had already gone from 4 to 32 in
`5508ca1828a` (2026-12-02).

## Decision (owner, 2026-12-28)

Remove the limit. No new number and no setting.

- Every admitted piece of work starts. A lane stays as the ledger's record of running work.
- The `QUEUED` answer, the per-bot limit and promotion into a freed lane are deleted.
- Work an older version left queued is released when the host starts, right after the update, and on
  each watchdog round (a Hub transfer from an older machine can still bring some). A release makes the
  entry unclaimed running work and wakes the bot once. Its next call for the key claims the entry, so
  the work starts once. The notice id comes from the entry, so a release repeated after a crash uses
  the same `clientRequestId`.
- Only work of a registered, unarchived bot is released, because the notice of any other bot is dropped.
  A bot of a Hub transfer waits until the transfer's receipt is written: an interrupted transfer is
  compared with the ledger when it resumes.
- A notice is dropped at delivery when its piece already ended, so a late one starts nothing again. While
  the piece runs the notice still goes: the stored task reaches the bot and its call joins the worker.
- A released piece does not expire or stall before its notice is delivered.
- The Hub transfer keeps its `lanes` field, always empty, because older machines require it.
- The unused contract constant `MAX_CHILDREN_PER_BOT = 4` is deleted. Only tests read it.

## Limits that stay

| Limit | Value | Where | Effect on a bot |
|---|---|---|---|
| Runaway fan-out | 12 new pieces in 10 minutes | `work_ledger/mod.rs` `DEFAULT_FANOUT_LIMIT` | the 13th is refused and automatic delegation pauses for 30 minutes |
| Busy children per conversation | 32 | `core/mod.rs` `DEFAULT_MAX_CHILDREN_PER_PARENT` | the 33rd is refused |
| Engine starts at the same moment | 2 | `limits.rs` `MAX_CONCURRENT_STARTS` | starts are staggered, running work does not count |
| Host pressure | critical CPU, memory or disk | `core/sched.rs` | new runs wait until it clears |
| Child depth | 1 for a task worker, 5 for nested launches | `core/commands/create.rs`, `remote_dispatch/local_depth.rs` | a deeper start is refused |

## Proof

- `parallel_bot_starts_all_run_at_once` (`goat2-host`, `core_behaviour`) starts 8 tasks in parallel and sees 8 running.
  On the base sources it fails with `"admission":"QUEUED"` for the fifth.
- `work_queued_by_an_earlier_version_is_released_and_starts_once` and
  `the_first_round_after_an_update_wakes_the_bot_for_its_queued_work` cover a stored queue.
- `an_interrupted_activation_resumes_before_queued_work_is_released` covers the Hub transfer.

## Open

- Released local work the bot has not started yet blocks a Hub export until the bot starts it, as any
  start under way does.
- As before this change, a notice already in the bot's input queue cannot be withdrawn, and a notice
  imported by an interrupted Hub transfer can be delivered before the transfer resumes.
