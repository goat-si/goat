# omo and Pi engines that still wait for background work

## Goal

An omo thread that ends its turn with "I will continue when the monitor wakes me" keeps its engine until the wake
arrives (goat-si/goat2-releases#4). An engine with nothing left to wait for is reclaimed after the same 30 s as before.
When the engine has to end anyway, the thread says that its background work ended with it.

## Baseline & Audit Evidence

Baseline `06c5e249e6` (`goat2`, 2026-12-27). omo's source and RPC docs read at `code-yeongyu/senpi` `7df911e57b`. Its published
engine `2026.12.27-8` observed in `--mode rpc` with a scripted local model and a throwaway folder.

- The host already keeps an engine that reports background work (`goat2-host-kit/src/idle_reclaim.rs`). The Pi driver reported only
  `background_set`, and the engine leaves a monitor out of it (observed: the set stays empty).
- `get_state` carries `lifecycle` and `quiescence`. The `session_lifecycle` event carries only `lifecycle`.
- A turn that ends by asking the person something answers `waiting_human`, `quiet: false`, blocker `question`, for as long as
  nobody replies (observed). Keeping the engine for every `quiet: false` would keep ordinary idle engines.
- When a monitor fires, the engine says `done` and `quiet: true` at once and starts the wake's turn 2 s later (observed). The
  delay is its setting `coalesceWindowMs`, 2 s unless set and 60 s at most.

## Decisions

- **One reader.** `goat2-engine-sdk/src/pi/session/lifecycle.rs` holds everything GOAT takes from `get_state` and
  `session_lifecycle`. The old check on `isStreaming` and `pendingMessageCount` stood twice in the pump. It is now one function there
  and answers only whether a turn is over.
- **What keeps the engine.** Counted background or child work under any state, `running`, restoring, and every quiescence blocker that
  is not on the list of waits for a person. A blocker GOAT does not know keeps it. `retry` stops counting once a failed run's
  retry time has passed.
- **Asked at the idle check.** `EngineSession::background_work_now` reads the state within 2 s. Two idle checks in a row without an
  answer keep the engine. After that the last state it reported decides, so an engine that hangs is still stopped.
- **Time for the wake.** Work that ended, in a turn or after it, keeps the engine until the wake's turn starts, for 60 s at most.
- **Notice.** `EngineSession::take_dropped_work_notice` answers once. The host writes the sentence as a `user.notified` notice when it lets
  go of the session, for every way it does, and at host shutdown. Bot threads get none, as their view does not show these.
- **A replaced program** no longer restarts an engine that still has work. The restart comes with the first turn after that work ended.
- **Unanswered prompt.** After 30 s without an acknowledgement the engine is asked for its state. While it reports a run, a queued
  message or a restore, GOAT waits another round. Otherwise the run ends as before.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/pi-omo-idle-reclaim-waiting-background` | `goat2-engine-sdk`, `goat2-engine-api`, `goat2-host-kit`, `goat2-host-core` | see the pull request |

## Verification Proofs

- `goat2-host-core` `idle_reclaim_omo_tests` (host actor, Pi driver, scripted omo process): on the baseline the engine was stopped
  while it waited, and the ordinary reclaim passed. All three pass on the branch.
- The issue's scenario with the published engine, the default 30 s and a monitor of 75 s: "WAITING", then "WOKE" as a second completed run
  at 81 s, reclaimed 30 s after it, no notice. Run once, before the review fixes, with a temporary test that is not
  in the branch.
- `goat2-engine-sdk` `tests/omo_background_waits.rs`: 17 engine states, events, order at the start, unanswered reads, the notice for a stop
  and a forced stop, a replaced program.
- The plan audit failed twice. Its findings on the retirement path, unanswered reads, expired retries and the notice changed the design.
- The first code review found two P1. The time for the wake was lost when the work ended inside a turn, and at host shutdown the notices
  were written one after another before any engine was stopped. The second round found that a slow notice could make the shutdown
  signal a process group that had already ended. All three are fixed.
- The shutdown fix needed two more looks at that one block: the first found a store read left in the stop loop, the last found nothing.
- On `50d93a88bb`: `cargo test` for the four crates 2157 passed, clippy with `-D warnings`, fmt, ratchets (no maximum raised) and discipline
  pass. The two new suites passed 52 runs each, four copies at a time beside busy loops, at a load above 30 on 16 cores.
- NOT RUN: omo on Windows and Linux, a real provider, the reported "delivery is unknown" with an old omo version. That case is covered
  by a driver test with a scripted engine.

## Open Gaps

1. A stop inside the seconds between the end of the work and the wake's turn leaves no notice.
2. An engine whose background work never ends is kept for as long as it runs, like every other engine with background work.
3. A notice still waiting for the store when the shutdown budget ends is not written.
4. While only the wake of ended work is awaited, the machine is not kept awake for it.
