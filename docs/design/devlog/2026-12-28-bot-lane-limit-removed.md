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

- Released local work the bot has not started yet blocks a Hub export, as any start under way does, until
  the bot starts it or it is given up (see the note below).
- As before this change, a notice already in the bot's input queue cannot be withdrawn, and a notice
  imported by an interrupted Hub transfer can be delivered before the transfer resumes.

## 2026-12-28: work that never gets a worker leaves the ledger (#7631)

Base: `goat2` at `3c6c14aea3`.

**Problem.** Two kinds of local work stayed in the ledger as running for good: released work the bot never
started, and a start whose process died before it made the worker. Nothing waits behind them any more, but
the Tasks list showed them as working and a Hub export was refused (`unresolved local work admission`,
`crates/goat2-host-bot/src/bot/auto_hub/archive/ledger.rs`). `release_unstarted` needs a worker thread, so it
skipped both.

**Decision.** `expire_unstarted` (`crates/goat2-host-ports/src/bot/watchdog.rs`) drops such an entry after the
existing 20-minute stall window. There is no new setting and no limit.

- The bot gets one `NEVER_STARTED` notice with the stored task and its joined notes. A later call for the
  same title is an ordinary new start.
- A start whose call still runs in this process is kept, however long it takes (the machine can sleep in the
  middle of it). Otherwise its worker would run untracked.
- Released work is kept until its notice is delivered, and then while the bot is in a run or has messages it
  has not read. Otherwise a bot in a long turn could lose many released pieces at once, and asking for them
  again would count toward the fan-out pause.
- Work on another machine keeps its own silence bound.
- The notice is an optional field on the stored stall alert. A new alert kind would make an earlier version
  put the whole ledger file aside.

- A notice about work the bot started again meanwhile is dropped at delivery.

**Known behavior.** While a `NEVER_STARTED` notice waits for delivery, an older version refuses a Hub archive
that carries it (it reads only its own exact encoding). The next copy after the delivery is accepted. Before
this change the export itself was refused, for good.

**Review.** Claude Opus, read-only, on `ed18025e15`: no P0 or P1. The unread notice, the late notice, the test
gaps and this archive note come from it.

**Proof.** On the base, the four tests that existed for the missing timeout fail
(`crates/goat2-host-bot/src/bot/watchdog/unstarted_tests.rs` and
`work_that_never_started_does_not_block_a_move_for_good` in `auto_hub/archive/tests.rs`). The slow start test
passes there, because the base gives up nothing. Commands and results are in the PR body.
