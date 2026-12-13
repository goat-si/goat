# Mobile warm-resume freeze: JS connection layer (ResumeFreeze-L2)

## Goal
A real iPhone opens fast from a cold launch, but a return from another app or a screen unlock leaves the app stuck for
10-15 s. This lane audits and fixes the JS connection, socket governor, resync and persistence paths that run on
`AppState` background/inactive -> active (`apps/mobile/src/connection/**`, `apps/mobile/src/persistence/**`,
`packages/client-runtime/**`). Native modules and Rust (L1) and the app shell, state and features (L3) are other lanes.

## Baseline & Audit Evidence
Baseline `origin/goat2` ee3d6f25e56 (2026-12-14). Earlier work: `2026-12-10-mobile-foreground-resume-freeze.md`
(Go tunnel close on Expo's shared queue) and `2026-12-10-mobile-freeze-exhaustive-audit.md`.

Line numbers below are at the baseline.

| id | sev | where | finding | state |
|---|---|---|---|---|
| R1 | P0 | `packages/client-runtime/src/connection/connectedLease.ts:160,267,649` | Inferred from code, proven by test: a Pen resume race gives the old socket the route's probe budget, 15 s on a relay path for `application-active-probe` (a background under 10 s) and `network-changed`. When the replacement dial fails right after the wake (radio still attaching, socket limit), the race waits that whole budget (`settle(oldResult ?? join(oldProbe))`) before the lease ends, and only then does the supervisor redial: 15 s on a dead socket. | fixed |
| R2 | P0 | `apps/mobile/src/connection/one-hop-demand-loop.ts:257` (wired at `runtime.ts:797-808`) | Inferred from code (RN iOS `RCTTiming` restarts timers on `UIApplicationWillEnterForegroundNotification`, before `RCTAppState` sends "active" on `DidBecomeActive`): the 10 s background peer-release `setTimeout` is overdue after any suspension and fires at the moment of the return, before the "active" listener clears it. `releasePeer` drops registry demand for the machine on screen (`registry.ts:1289-1320` disconnects it), and "active" asks for it again moments later: a full teardown and cold redial (Pen dial, auth, shell and thread resubscribes) of the viewed machine on every return after 10 s. That is the warm-resume symptom; a cold launch dials once in boot order. | fixed |
| R3 | P1 | `apps/mobile/src/connection/mobile-socket-governor.ts:247-258` | Same late-timer pattern: the 30 s background close of the focused Direct socket ran on the return and cleared focus (`closeSlot` with "background"). Behind `EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP=1` (off by default). | fixed |
| R4 | P2 | `apps/mobile/src/connection/runtime.ts:670-672` | On every "active", `cache.flushPending()` submits every held-back baseline write at once; each saved write does a synchronous KV index read/parse/write on the JS thread (`conversation-cache.ts:143-157,205-215`) and the native calls share Expo's queue with the resume's cached reads and dials. Rapid inactive/active bounces (Face ID, Control Center) each started a burst. | fixed (deferred, coalesced) |
| R5 | P2 | `packages/client-runtime/src/connection/connectedLease.ts:166-189,92` | Non-Pen targets (hub proxy, cloud relay) hold a 5 s `QUIET_RESUME_MS` before replacing a silent socket, and a failed `application-active-probe` probe does not end the lease. Pinned by an explicit test ("enforces the QUIET_RESUME_MS (5 s) hold even after a long resume") and shared with desktop focus probes. Mobile machines are Pen targets. | recorded, unchanged |
| R6 | P2 | `packages/client-runtime/src/state/threads.ts:939-942,1138-1142` | A long wake (`application-active-long`) resubscribes every live thread subscription at once (shells are staggered, `shell.ts:200-240`). The number of live threads is the mounted screens, so a small burst; a replaced Pen session resubscribes again on the new session. Coalescing it with the resume race needs a design. | recorded |
| R7 | — | `apps/mobile/src/connection/platform.ts:395-510`, `cursor-persistence.ts:111-150`, `penHttpTunnel.ts:263-283`, `background-activity.ts` | Checked: resume notifications coalesce within 1 s, the wake-watch interval stops while away, the cursor sync flush runs on leaving the foreground (small values), `resetPenHttpAfterResume` cancels only fetches started before the background and fires the native eviction without awaiting it, and presence reports are queued, debounced and time-limited. | no change |
| R8 | P0 | `packages/client-runtime/src/goat2/session.ts:1390`, `goat2/wire.ts:141-149`, `@goat2/client` `silenceWatchdog.ts:65` | Found by the Gemini review. After a sleep past the 90 s silence timeout, `wire.responsive` (wall clock) is false while the watchdog's own `setTimeout` has not run (Android's JS timers use a clock that stops in deep sleep). `session.probe` failed at once without closing anything, so the resume race settled "closing" and the lease waited for a close event that came only with that timer, up to 90 s. | fixed |
| R9 | P1 | `packages/client-runtime/src/connection/connectedLease.ts:665-676` | Found by the Gemini review. A network change arriving while a wake race dials (a roam while asleep: "active" first, the path change a moment later) was dropped, so the race waited out its stale replacement dial (15 s open timeout). | fixed |
| R10 | P1 | `apps/mobile/src/connection/platform.ts:330-338,460-486`, `penHttpTunnel.ts:263-283` | Raised by ResumeFreeze-L1. Pen socket dials open their stream over the relay's multiplexed tunnels (`modules/goat-pen/go/socket.go` OpenSocket -> `dial`; `session_pool.go` `EvictTunnelSessions` -> `RetireTunnels`). The resume and network-change wakeups went out in the same tick as the fire-and-forget eviction, so a replacement or redial could ride a tunnel that died in the suspension. | fixed |

## Decisions
- R1: a wake race (`startsResumeRace`: a foreground return or a network change) waits for a silent old socket on its
  own at most `RESUME_SILENT_CUTOVER_MS` = 2 s from the race's start, once the replacement failed or could not be
  dialed. While a replacement still dials, the old socket keeps the route's budget, so a live but slow socket still
  wins (review round 1 P2). A pending-unanswered-request race keeps the route's budget. The penUpgrade test that pinned
  the old 15 s on a relay wake now asserts the cutover on both paths, and a new test keeps the direct-as-LAN budget
  (3 s against 15 s) of the pending-request race covered.
- R2/R3: the background release (10 s) and the background close (30 s) confirm once, `MOBILE_RESUME_SETTLE_MS` (3 s)
  after their deadline, before they act; the "active" event cancels the release (one-hop) or re-arms the idle timer
  (governor). A real background stay releases or closes 3 s later than before. A first version only deferred timers
  that ran more than 2 s late; a return 10-12 s in (the timer only 1 s late, still before "active") slipped through,
  so every run now confirms once (found while tracing the Gemini review; the test covers an 11 s return). Defer once
  per background stay (review round 1 P2). Android's native background marks are unchanged.
- R4: `createResumeDeferredRunner` runs the retry 1.5 s after the app settles in "active", folds bounces into one run
  and cancels when the app leaves again (the background flush hook covers that path).
- R8: `wire.expireIfSilent()` ends the wire as the watchdog would; `session.probe` calls it when it finds the wire
  past its deadline, so the close reaches the lease at once.
- R9: a network change (or a wake arriving during a request race) stops the race in flight, with the same handoff
  check as the offline path (a replacement already handed off is adopted), and starts a wake race on the current path.
- R10: resume and network-change wakeups go out once the eviction they started settled, at most
  `PEN_TUNNEL_EVICTION_WAIT_MS` (500 ms) later; the eviction no longer waits on the network after L1's Go fix.

## Verification Proofs
- RED at the baseline logic: `resumeRace.test.ts` (3 wake reasons) "expected { ... } to match object { phase:
  'connected', generation: 2 }"; `one-hop-demand.registry.test.ts` "expected null not to be null"; governor
  "expected [ 'direct-m1' ] to deeply equal []". All GREEN with the fix.
- `vp test run` in `packages/client-runtime` -> 409 files, 4777 tests passed.
- `vp test run src/connection src/persistence` in `apps/mobile` -> 53 files, 445 passed, 1 skipped.
- Full gates: see the PR description for the final head.
- NOT RUN: on-device resume repro (needs a device build).

## Open Gaps
1. R5 and R6 above.
2. Review round 1 P2, open: a replacement dial that stalls (instead of failing) still keeps a dead lease connected up
   to `REPLACEMENT_OPEN_TIMEOUT` (15 s, `connectedLease.ts`). A fresh supervisor dial would go through the same
   native dial path, so bounding it needs evidence of which stage stalls (L1 owns the native dial).
3. Confirm on a device: lock the screen 30 s+ on a peer machine's thread, unlock, and check the thread stays live
   without a reconnecting state.
4. Gemini review P2s, recorded: iOS `GoatBackgroundQuiesceModule` can deliver an overdue background mark before its
   foreground cancel (hybrid cap only; native, L1); `flushGoat2CursorPersistenceSync` runs the background flush hooks
   on every "inactive" bounce (kept: iOS goes inactive before background, and those writes must land before a
   suspension); `waitForEstablishmentInterrupt` (`supervisor.ts:785-828`) does not interrupt a cold dial in flight on
   `Wakeup "network-changed"`.

## Review
- Round 1, Codex `anthropic/claude-opus-5-5` xhigh on 60c61002011: APPROVE, no P0/P1; it confirmed the R2 premise in
  React Native's source (RCTTiming restarts on WillEnterForeground, RCTAppState reports "active" on DidBecomeActive).
  P2s fixed in the next commit: slow live socket vs cutover, defer once, direct-as-LAN test. P2 stalled replacement:
  open gap 2.
- Round 1, Antigravity `gemini-4-neon` xhigh on 26e25d5efd: BLOCK with R8 (P0) and R9 (P1), both fixed with tests
  that fail on the previous code (`session.test.ts` "a probe past the silence deadline...": TimeoutError 1 s;
  `resumeRace.test.ts` "a network change during a wake race...": replacementCount 1, not 2). Its P2 on the unanswered
  request test is fixed (it now asserts the race started). R10's test (`platform.test.ts`) fails on the previous code
  with the wakeup sent before the eviction settled.
- Round 2 (C-gate) on 1c4f308606: Opus 5.5 APPROVE, Gemini 4 Neon APPROVE, no P0/P1. Opus P2 (fix forward): an
  interrupt landing inside the uninterruptible handoff loses the "replaced" exit at a race restart, as in the existing
  offline stop; a tiny window with no leak.
- Full gates on 1c4f308606: `apps/mobile` 1084 files / 10060 passed, 1 skipped; `packages/client-runtime` 409 files /
  4781 passed; `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets` exit 0; check-discipline 0 findings.
- NOT RUN: Release Hermes simulator evidence (AGENTS.md section 8): the build Mac has no Xcode.

