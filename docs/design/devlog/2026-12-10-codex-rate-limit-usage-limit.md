# Codex rate limits vs usage limits, and usage limits with an unknown reset

Issue: goat-si/goat#5084. Baseline: `origin/goat2` 3abf8a83db6 (2026-12-10).

## Goal

A transient Codex rate limit (`rateLimitExceeded`, any HTTP 429) is shown and timed as a provider
retry and never opens a `usage_limit` request. A real usage limit (`usageLimitExceeded`) takes its
reset from the Codex rate-limit snapshot, then from the reset time in Codex's error text, and when
neither is known it still expires on a bounded backoff so auto-resume can fire. No thread stays
blocked forever on a usage limit, and one whose reset is unknown or past due shows as needing a person.

## Baseline & Audit Evidence (inferred from reading code at 3abf8a83db6)

- `crates/goat2-engine-codex/src/retry.rs:104-110`, `:114-119`: `usageLimitExceeded`, `rateLimitExceeded`
  and any HTTP 429 all classify as `UsageLimit`. GOAT 1 @ 916b5ccc1b2 `CodexFailureClass.ts:38-47` also maps
  `rateLimitExceeded` (and 429 retry exhaustion) to `usage_limit`: this change departs from GOAT 1 on purpose
  (owner brief: only `usageLimitExceeded` is a usage limit).
- `crates/goat2-engine-codex/src/retry.rs:151,163`: `reset_at` / `retry_delay_ms` always `None`.
- `crates/goat2-engine-codex/src/engine/actor_notifications.rs:163-183` (terminal) and `:449-476` (retry) emit
  `UsageLimited` for every such failure; the reset comes only from the snapshot (`usage.rs:357`).
- `crates/goat2-host-core/src/core/actor/usage_limit.rs:183-219,265-271`: no explicit or snapshot reset →
  request opened with `expires_at: None`; `thread_actions/timers.rs:523-533` skips it; `finish.rs:383-389`
  keeps it across the failed run. Bot rows (`bot/watchdog/rows.rs:41-58,86-94`) show it `waiting_reset` forever.
- `crates/goat2-host-ports/src/core/provider_wait.rs:38,176-180`: the 10-minute budget of a non-connection
  retry ignores its announced delay.
- GOAT 1 reads the reset from the error text: `apps/server/src/provider/codexUsageLimits.ts:247-307`
  (`codexMessageResetAt`, Codex's local time zone, DST fall-back takes the later instant, a nonexistent
  local time is rejected, +1 minute because Codex drops the seconds) with tests in
  `codexMessageResetAt.test.ts`.

## Plan (P)

Failing tests first; each named test fails on 3abf8a83db6 and passes after the change.

| # | Layer | Change | Where |
|---|---|---|---|
| 1 | core | `rateLimitExceeded` / HTTP 429 → `ProviderError` (retryable); only `usageLimitExceeded` is `UsageLimit` | engine-codex `retry.rs` |
| 2 | core | `is_usage_limit` = `usageLimitExceeded` only: no `UsageLimited` for a terminal or retried rate limit | engine-codex `retry.rs`, `actor_notifications.rs` |
| 3 | core | reset text parser (GOAT 1 lift) + "try again in Ns" retry delay | engine-codex new `reset_text.rs` (jiff, already in the lockfile) |
| 4 | core | usage-limit reset: snapshot first, then the error text, on both paths | engine-codex `actor_notifications.rs` |
| 5 | core | non-connection retry deadline never ends before an announced retry plus a grace | host-ports `provider_wait.rs` |
| 6 | core | unknown reset → fallback `expires_at` = now + 5 min × 2^streak (cap 60 min), summary says "reset time unknown"; no snooze on a guess; streak resets on a completed run | host-core `usage_limit.rs`, `actor.rs`, `finish.rs` |
| 7 | core | a request without `expires_at` (older builds) is due at its `opened_at` + 5 min; auto-resume accepts it | host-core `timers.rs`, `usage_limit.rs`, `actor.rs` Msg |
| 8 | contract | no wire or schema change: `ProviderFailureClass` keeps its values; `code` still carries `rateLimitExceeded` | — |
| 9 | contract | `EngineEvent::UsageLimited` doc says `usageLimitExceeded` only | engine-api `lib.rs:959` |
| 10 | GUI | a provider retry shows through the existing `providerWait` banner (`provider_error` title) | no UI change |
| 11 | GUI/MCP | bot work row: usage limit with unknown or past-due reset → `waiting_for_you` (attention), no `resumeAt` | host-core `bot/watchdog/rows.rs` |
| 12 | CLI | none (no CLI surface reads the class) | — |
| 13 | defaults | auto-resume stays opt-in (`autoResumeLimitedThreads` default false); fallback only sets the expiry | — |
| 14 | docs | this devlog; GOAT 1 divergence noted in `retry.rs` module doc | devlog |
| 15 | skill | none | — |

Failing-test-first plan:

- engine-codex `retry.rs` unit: `rateLimitExceeded` and `httpConnectionFailed{429}` → `ProviderError`;
  `is_usage_limit` false for both; a usage-limit retry carries the text reset; a "try again in 6.5s" retry carries 6500 ms.
- engine-codex `reset_text.rs` unit: the GOAT 1 cases (same-day, dated, invalid, past, DST later instant, DST gap).
- engine-codex `tests/engine.rs`: a turn failing with `rateLimitExceeded` emits no `UsageLimited`; a turn
  failing with `usageLimitExceeded` and only the text reset emits `UsageLimited` with that reset.
- host-ports `provider_wait.rs` unit: an announced delay past the budget moves the deadline.
- host `core_behaviour/usage_limit.rs`: unknown reset → request with `expires_at` ≈ now + 5 min and the
  "reset time unknown" summary, thread not snoozed; a legacy request without `expires_at` opened long ago
  is auto-resumed when auto-resume is on.
- host-core `thread_actions/tests.rs`: tracker schedules a legacy request at `opened_at` + 5 min.
- host-core `bot/work_ledger_tests.rs`: a worker with a usage limit whose expiry is unknown or past due
  shows `waiting_for_you`.

## A-gate (2026-12-10)

Terra (high) pre-build audit of the plan above: GO-WITH-FIXES, five P1 and four P2, all folded:

- P1 guessed vs known reset: a fallback expiry carries a durable marker (`RequestOpened.context` =
  `USAGE_LIMIT_RESET_UNKNOWN_CONTEXT`); the summary is unchanged. Snooze uses only a known reset; bot rows
  show a marked or expiry-less usage limit as `waiting_for_you` with no `resumeAt`.
- P1 churn: a fallback request is opened only when no usage-limit request is open, so later notices of the
  same run (each retry emits `ProviderRetry` and `UsageLimited`) keep it; the streak steps once per opened
  request (once per limited run) and resets on a completed run. A known reset replaces a guess once.
- P1 terminal 429: a terminal rate limit (`rateLimitExceeded`, `httpConnectionFailed{429}`,
  `responseTooManyFailedAttempts{429}`) fails the run like any provider error (`TurnOutcome::Failed` with
  Codex's message); the finish path already drops a still-retrying wait, so no retrying banner stays. The
  person retries with the existing Retry. Host-side automatic retry of failed runs is a separate policy (not added).
- P1 reset order: engine session snapshot (GOAT 1 rule: every exhausted window must have a reset, else
  unknown) → this failure's error text → the host's latest usage snapshot (fed by the same engine's
  `ProviderUsage` or a probe). The text names this failure's own reset, so it ranks above the host's copy.
- P1 time zone: the text is read in the zone of the launched Codex process: the last `TZ` in the
  instance's launch environment, else this process's (`TZ`, else the system's); an unreadable `TZ` is UTC.
- P2 legacy fence: the timer hands the actor the stored expiry (`Option`) as the fence and a separate due
  time; the actor re-derives due itself; only a known reset is passed as the snooze to retire.
- P2 bot row timing: the row depends only on the stored request (marker / no expiry), not on the clock,
  so no extra publish timer is needed. Alerts and the doorbell still skip usage limits (unchanged).
- P2 deadline: an announced delay is capped at the retry budget, added with checked arithmetic plus a
  60 s grace, and a later notice never moves the deadline earlier.
- P2 restart: the streak is in memory; after a restart the first look is five minutes again (accepted
  limit). The first look is `HostOptions::usage_limit_recheck` (5 min, tests shorten it); the cap is 12×.

## C-gate round 1 (2026-12-10)

Terra (high) review of 637ba0cd933: NO-GO, two P1, one P2, one P3, all fixed:

- P1 the actor read the factory's options for `TZ`, but an instance's launch environment reaches only
  the `Launch`: the zone is now taken from the launch the session really starts
  (`engine/start.rs`) and kept on the actor; an engine test sets `TZ` through the instance launch.
- P1 the host's own snapshot fallback still took the latest of the exhausted windows that had a reset:
  it now follows the same all-windows rule (one exhausted window without a reset = unknown), with a host
  test.
- P2 the backoff assertions compared request timestamps with 100 ms tolerances; they now bound the
  expiry by wall-clock readings taken before and after the notice.
- P3 trailing blank line in this file.

## Fast CI on the first PR head (2026-12-10)

`Fast TypeScript checks` failed one ratchet on e029465c843: `host-core-src-lines` 152192 / 152090 (+102).
The pure usage-limit rules (request and retry-input ids, the active request, the summary, the
reset-unknown marker, the recheck backoff, the due time and the all-windows snapshot reset) moved to
`crates/goat2-host-ports/src/core/usage_limit.rs`, re-exported at their old `core::actor::usage_limit`
paths; the change is now net negative in host-core production lines. No cap was raised.
