# #6113 · Drain stranded idle queues and log why a send was queued

Closes #6113 (host part). Mobile Send now landed in #6137. #6141 (`4f69d9ef5f`, devlog
`docs/design/devlog/2026-12-16-fix-6113-idle-bot-queue.md`) fixed the false rejection at the immediate
permit, added the first idle retry and typed reject codes. This entry covers the host gaps that were
still open on `goat2` at `ab65a85801`.

## Audit at ab65a85801

- **The idle retry gave up.** `crates/goat2-host-kit/src/stranded_queue.rs` allowed three attempts per
  queue head and then returned false for good. A refusal that lasted three idle ticks (a Hub write
  refusal, a busy scheduler) left the input queued until some other event reached the thread, which
  was the original symptom.
- **The idle timer could stop.** In the `Msg::IdleCheck` arm of
  `crates/goat2-host-core/src/core/actor/handle_permits.rs`, the only re-arm came from
  `reclaim_idle_engine` or `arm_idle`. `IdleVerdict::Keep` (an engine that cannot resume) arms nothing,
  and a live unfinished subagent arms nothing, so no further IdleCheck fired while the queue waited.
- **Holds were only partly explicit.** The retry checked the Stop hold (`held`, also set by a paused
  queue) and relied on `maybe_start` for the rest. An open approval or question did not stop it.
- **No reason for a queued send.** `send_input timing` (`crates/goat2-host-mesh/src/send_trace.rs`)
  logged reject codes after #6141, but an accepted input that did not start (`input.accepted
  startsRun=false` or a later `input.changed startsRun=false`) carried no reason. That was the
  confusing part of the incident log.
- GOAT 1 at `916b5ccc1b2`: `apps/server/src/orchestration-v2/Orchestrator.ts:2035-2060`
  (`resumeQueuedRuns`) visits every thread that `canStartQueuedRun` and starts its next queued run. It
  has no per-head give-up.

## Change

- `StrandedQueue` keeps retrying the same head. The first three attempts run on consecutive idle
  ticks. After that the delay is 60 s, doubling to a 5 min cap. `due(fold, held, now)` treats a held
  queue, an open request (`fold.open_requests`) or an active run as "nothing stranded", so those spend
  no attempts and reset the budget. `retry_in` never returns less than `RETRY_FLOOR` (30 s), so a hold
  that `maybe_start` honours without spending an attempt (usage-limit retry, disk retry, held resend
  inputs, frozen Hub writes) cannot turn the timer into a busy loop.
- The IdleCheck arm treats `held || session_requests` as held. After reclaim, if the thread is still
  idle, no new timer was armed in this message and a head is stranded, it arms `retry_in`. The
  refused-IdleCheck branch in `Writes::enter` (`bot_write.rs`) uses the same rules.
- `Actor::admits_start` (`actor/writes.rs`) names the first reason a send does not start (`held`,
  `run_active`, `older_queued`, `scheduler_full`, `start_slot_busy`, `usage_limit_open`, ...). It
  records the reason through `send_trace::queued`, and `maybe_start` records `permit_wait` and
  `workspace_restore` when it withdraws the traced start. `send_input timing` gains `queuedReason`
  only when one was recorded. Labels are static and allowlisted, the first one wins, and no text or id
  is logged. Desktop and phone both finish the trace in `ws_host.rs`.
- `pending_in` and `resend_blocked_in` (pure fold helpers) moved from `actor/support.rs` to
  `goat2-host-kit::stranded_queue`, re-exported at the old path. This keeps `goat2-host-core` within
  its line ceiling (91,490 / 91,495) and `accept.rs` under 1,000 lines.

## Verification

Red first: `stranded_queue::tests::retry_does_not_give_up_on_same_head` failed on the base
implementation with `same head must eventually be retried`. It passes after the change.

New and updated tests:

- `stranded_queue::tests` covers the backoff, the floor, holds and open requests.
- `bot_write::tests::idle_check_starts_stranded_queue_and_respects_holds`: a held queue and an open
  approval do not start or spend attempts. A head past its backoff starts again. An idle tick that
  leaves a stranded head keeps a timer. Frozen admission keeps re-arming instead of giving up.
- `bot_write::tests::idle_bot_ws_sends_start_without_queue_reason`: after a completed run with the engine
  idle, Steer and Followup sends over the WebSocket path start (`startsRun=true`) with no
  `command_rejected` stage and no `queuedReason`. This is a regression guard for the #6141 fix.
- `ui_send_ack_does_not_wait_for_protected_turn_completion` now asserts `queuedReason=run_active` and
  no message text in the log.
- `send_trace::tests::queued_reason_is_allowlisted_and_first_known_reason_wins` checks the allowlist
  and the first-wins rule.

Gate results on the final head are listed in the PR.

## Review

Codex `gpt-6.1-terra` (high) reviewed `db68da6558` locally in one round with no P0 or P1 findings.
It confirmed that `admits_start` matches the base boolean, that reasons are allowlisted, and that no
test uses a fixed sleep for a fake child.

Its P2, left for a follow-up as the review rules allow: the retry timer is armed only when the
message armed no other timer. A sessionless actor's `evict` (`spawn.rs`) then replaces it with
`actor_idle_retention` while the queue keeps the actor busy, and `reclaim_idle_engine` can choose a
later deadline. So the effective retry cadence is the actor's idle cadence (60 s by default,
at most the reclaim delay), and the backoff spacing works as a minimum rather than an exact
schedule. The queue still drains on the next tick in every case. Keeping the earliest of the
retry, reclaim and eviction deadlines under one generation, with a test through the full mailbox
loop, is the follow-up. The reviewer also noted that GOAT 1 sweeps every queued thread from the
store (`resumeQueuedRuns`), while this slice keeps a timer per actor.

NOT RUN: an actor-level red run of the timer re-arm on the base tree (only the kit test was run red),
Windows smoke, live reproduction on the reporter's host, and the opt-in CI suites (the owner asked
for fast CI only during the `20261216.2` freeze).
