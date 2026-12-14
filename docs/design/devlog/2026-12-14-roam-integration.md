# Mobile connection recovery across layers

## Final integration results

At code commit `5251f90023`, 20 silent swaps delivered all 40 new messages in order without a duplicate or a session gap. Four broader scripts cut socket opens from 341 to 171. They still recorded 23 visible interruptions totaling 7.8 seconds, unchanged from the baseline. These synthetic tests measure connection work and continuity. They do not measure battery life or predict a device-wide improvement.

## Scope and baseline

On 2026-12-14 the integration branch `goat2_roam1214_integration` started at `bb53137d1d4b`. It covers mobile connectivity only. The parent owns device runs and landing. Treat every switch here as a synthetic input and count work as a proxy for radio use.

Observed before merging. In `apps/mobile`, `vp test run --project unit --maxWorkers=2 src/connection/platform.test.ts src/connection/directReRace.test.ts` passed 28 tests. The focused bridge race tests also passed before the pending-dial changes.

Inferred from source. GOAT 1 at `bd37d35b333b`, `apps/mobile/src/connection/platform.ts:81-105,114-146`, forwards type changes and app wakes. It has no GOAT 2 thread cursor or Pen replacement session to test. At `bb53137d1d4b`, `packages/client-runtime/src/goat2/resumeRaceE2e.test.ts:107-173` injects wakeups through a queue and substitutes a socket. Mobile `apps/mobile/src/connection/platform.ts:245-296,326-355` owns separate connectivity and path observations. The integration test must drive both through their native callbacks.

## Plan and audit

- Verify the bridge's handshake cancellation with a loopback peer. Count failed fetches and replacement dials. Check upload safety and distinguish a canceled setup from a refusal.
- Inject Expo network and app events and synthetic Pen traffic. Exercise the production mobile socket, driver, supervisor and subscription. Track socket opens, commands at the transport boundary, cursor positions and rendered projection data. Withhold a command reply across replacement. Distinguish a silent path, genuine offline and an explicit removal.
- Count background work while advancing time and check for listener leaks at teardown. Exercise visible recovery logic where the delivered code provides a seam.

Observed red at `bb53137d1d4b`. A Go `-overlay` supplied only `apps/mobile/modules/goat-pen/go/session_pool_roam_test.go` from test commit `c85594f729`. From that package, `go test -overlay "$overlay" -p 2 -parallel 2 -count=1 -v -run '^TestTunnelPool(EvictedHandshake|StoppedExchange)$' .` failed both cases. All 12 requests failed, the peer saw close after 2.995 s with no replacement dial, and 12 pre-stopped operations started 12 dials.

Inferred at `bb53137d1d4b`. The mobile outbox passes `resendAfterSocketLoss: false` and parks an uncertain result (`apps/mobile/src/state/threadOutboxDelivery.ts:433-439`). Exercise `startThreadTurn` with those options and check the unknown outcome as well as the count of raw sends. A plain 4401 can be a restarting host. Use the explicit unlisted answer for the terminal test (`packages/client-runtime/src/goat2/sessionRemovedPhone.test.ts:185-223`).

Observed green with the same command, this time overlaying the four changed Go files from `142ed30811d` on `bb53137d1d4b`. No fetches failed, one replacement served the 12 callers, zero pre-stopped operations dialed, and the loopback peer saw close after 6.26 ms. These are single samples from `session_pool_roam_test.go:22-145`, not device timing. The pre-merge mobile typecheck passed, as did the five runtime suites for connected leases, the existing resume race, phone removal, real supervisor dispatch and command methods (67 tests).

## Integrated inputs and independent checks

- Native `142ed30811d` merged at `7167ee7c16`. The independent Grok audit found no P0/P1. Its residual risks are a real timeout coinciding with eviction, a concurrent non-cancellation setup error reaching waiters, and a silent peer holding a slot after confirmation. In `apps/mobile/modules/goat-pen/go`, the race run below passed 69 cases including subtests with no skips. The 12 queued GETs used one replacement and had no failures. The two upload replay guards passed. `go vet -p 2 .` and `gofmt -l direct.go session_pool*.go` were clean.
- The separate loopback Pen tests in `pen` passed four top-level tests plus two subtests. Seed 20261204 exercised 8 handoffs, 6 cuts, 3 background transitions and 2 revocations. It counted 21 answers, 14 unknown and 5 unsent outcomes. The test checks for orphaned sessions and duplicate runs. It does not demonstrate delivery of unanswered commands.
- Chats `bea249a524` merged at `5fc955fa0a`. The 67-file selection in [the Chats devlog](2026-12-14-mobile-chat-roaming.md#checks), run locally with two workers, passed 621 tests, with no skips. This includes the mounted Bot and Thread components, tab selection, revoked access, pending sends and draft recovery.
- Wake `d83ef199bc` merged at `60470791f9`. At `7b8081e7a5` ten paired background changes over 30 virtual seconds added 30 network reads, 30 tailnet reads, ten relay resets and ten evictions. The first harness left optional subscriptions pending. Its extra wire probes included unrelated recovery work. At `4ae259a664` the host answers those subscriptions and the test checks that no requests are pending. The same ten changes add zero reads, resets, evictions, dials or writes.

```sh
# apps/mobile/modules/goat-pen/go
go test -race -p 2 -parallel 2 -count=1 -v -run 'Test(TunnelPool|EvictTunnelSessions|TheDefaultPool|CloseIdleForNode|CancelReleasesPendingPenHandshake|PreCanceled|FetchToSink|Upload|HTTPTunnel|RefusedOpen|ABusyOpen|OverCapOpen|ANotListedOpen|AnUnregisteredOpen)' .
# pen
go test -p 2 -parallel 2 -count=1 -race -v -run 'Test(CanceledWinnerLeavesFourPhoneSessionsAlive|DialAttemptCloseOnlyCancelsSetup|DialsShareOneRelayTunnelWhereTheRelayOffersIt|ASeededSimulationOfDropsForegroundSwitchesAndRevocationLeavesNoOrphansAndNoDuplicateRuns)$' ./mobile
```

## A new path after 24 seconds of flapping

Observed with `pnpm --filter @goat/mobile exec vp test run --project unit --maxWorkers=1 src/connection/roaming.integration.test.ts`. At `4ae259a664` the 60 paired Expo/native changes used three runs. The switch to a silent path three seconds later never started the fourth eviction in the test window. The two immediate runs and trailing debounce had consumed the one-minute budget. At `a552024733`, `apps/mobile/src/connection/directReRace.ts:162-176` keeps the second immediate run available while changes are still arriving within one debounce interval. The next move starts fresh, waits for the bounded eviction, then replaces the silent socket and resumes at the saved cursor. The change keeps the existing window and cooldown. It cannot guarantee immediate recovery for arbitrary sequences of separate bursts that exhaust both urgent runs.

## Coupled checks before the lease input

At `11223476b6`, `apps/mobile/src/connection/roaming.integration.test.ts:194-374` runs the actual platform streams, PenSocket, connection driver, supervisor, RPC session, thread adapter and thread batch reducer. Expo, the native Pen module and host are doubles. Time advances on the JS timer and Effect test clocks. The two clocks advance in steps, so the bounds are observations at checkpoints, not latency measurements.

- Lines 397–493. A healthy short wake and type change keep one socket and one subscription. Two separate silent switches resume after the last caught-up cursor. A duplicate assistant event does not duplicate the nine expected projected messages. A mobile turn whose reply was lost produces one raw send and an uncertain outbox action. The harness uses the mobile resend option, not a running on-device outbox worker.
- Lines 494–532 and 650–751. The thread retains history offline and writes the edited draft to an in-memory Expo file before the same-type recovery is checked. The mounted Bot draft-owner hook controls a DOM editor. The real Bot queue issues one channel ingest, holds an unconfirmed row after the connection closes and reconciles against a matching replayed client request ID. Neither the DOM editor nor the separate mounted component tests exercise native keyboard or scroll behavior.
- Lines 753–857. During a slow replacement the first projection stays present at 1.7 virtual seconds and the missed answer arrives after opening. In Android mode, 20 unvalidated standby notices over ten minutes yield only 20 solicited pongs, no extra opens, relay resets or evictions. A subsequent native-only split-tunnel VPN change recovers a silent session.
- Observed at `11223476b6`. Seven wake, tunnel and revocation test files passed 130 tests with two workers. Mobile typecheck and changed-file Oxlint passed. The integration test still exposed extra dials after explicit unlisting. The permission state reached the mobile presentation and the revocation handler deduplicated the wipe. The old supervisor treated a later path signal as a reason to redial. An additional test observed a second attempt after a replacement itself already reported unlisting.

NOT RUN: iOS and Android builds, devices, production handoffs, energy measurements, cold process restart, release or CI. The parent owns on-device evidence, including the paired Release Hermes screenshot.

## Refusal during handover

The provisional lease input `175ca18f75` merged at `704f867c1a`. The final lease removed offline parking. These are intermediate results.

Observed at `5889cf7d41`. Four of twelve coupled tests failed. A denied replacement retried on a fresh socket or left the supervisor showing offline. A direct upgrade that reported an explicit unlisting invoked the revocation wipe but left the relay marked connected. Inferred from `packages/client-runtime/src/connection/connectedLease.ts:329-362,374-388` and `supervisor.ts:1426-1431`: the monitor treated the refusal like any other failed dial, and the blocked supervisor accepted a path change as reason to retry.

At `34a26dda6d` the lease monitor propagates a Pen server credential refusal from either kind of dial. While blocked by that refusal the supervisor ignores passive path and app wakeups but accepts connect, disconnect, retry or credential changes. A restarting host still uses transient backoff. All 12 coupled tests and the 50-file client-runtime selection (671 tests) passed. The mobile startup graph on iOS and Android, launch metrics, splash coordination and mobile connection tests passed 489 cases with the opt-in fleet measurement skipped. The speed branch was not in this run. The connectivity diff leaves startup entrypoints, App and feed UI untouched.

## Final lease and handover checks

Merged `41fa0c973c` at `d313775999`. Before the long-wake follow-up, only the integration refusal handling differed from that input in client-runtime production code. The combined review covered the event counter added by `6b6f796f08`. At `7d87ce32e0` the supervisor counts a move before queuing the signal (`packages/client-runtime/src/connection/supervisor.ts:445-452`). The replacement records the last confirmed count. The next monitor checks the count again after publication (`connectedLease.ts:648-661`). A newer move starts a fresh probe even if the previous queue was drained. The new lease rechecks its candidate's close watcher and current route. Exiting an attempt without a valid handover releases the held session.

Observed on `7d87ce32e0`. In `apps/mobile/src/connection/roaming.integration.test.ts`, the pending Bot message stays in flight at 2,999 ms. At 3,000 ms of offline silence the supervisor clears the session and the queue reports a failed attempt. No injected socket close is needed. Replay confirms the same request ID after return without another send. An explicit refusal during replacement or upgrade closes the old session and blocks passive redials. The test separately exercises recovery by explicit retry. The combined suite also checks zero socket and listener leaks after each case.

### Simulation and wire measurements

Reproduced with the following command at the repository root. The three files passed all 23 tests, including the handover event, third path notification, closed candidates and revoked old session cases. Baseline counters are the recorded `75f3f896917` reference in `packages/client-runtime/src/connection/roamSimulation.test.ts:500-517` and the [lease devlog](2026-12-14-roam-lease-continuity.md#verification-proofs). The final counters are from the integrated run.

```sh
pnpm --filter @goat2/client-runtime exec vp test run --maxWorkers=2 --reporter=verbose --silent=false src/connection/roamSimulation.test.ts src/connection/roamLease.test.ts src/goat2/resumeRaceE2e.test.ts
```

| Four fixed seeds, 448 supervisor events | Recorded baseline | Integration |
| --- | ---: | ---: |
| Socket opens | 341 | 171 |
| Opens that never carried a session | 207 | 71 |
| Replacement dials beside a working socket | 153 | 6 |
| Upgrade dials that never carried a session | 30 | 63 |
| Avoidable reconnects | 130 | 16 |
| Avoidable with no offline report since the last swap | 71 | 0 |
| Avoidable with an offline report since the last swap | 59 | 16 |
| Session gaps | 130 | 23 |
| Zero-duration status drops | 107 | 0 |
| Visible interruptions while online | 23 | 23 |
| Time visibly degraded while online | 7.8 s | 7.8 s |
| Connected status over a dead or missing socket | 132.6 s | 105.8 s |

The 171 opens comprised 27 full dials, 58 replacements and 86 upgrade attempts. Upgrade attempts accounted for 63 of 71 unused opens. The 16 remaining avoidable reconnects all followed an offline report since the previous swap. That classification does not identify the exact cause of each reconnect. All 50 simulated recoveries finished. Recovery p95 was 2,135 / 1,990 / 1,700 / 2,420 ms for seeds 1–4. Median recovery got slower on three scripts, by up to 292 ms. The visible-status counters use 200 ms samples.

The separate 20-swap test used the real driver and wire with a synthetic host, 120 notices and 21 opens. It measured 100 probes during healthy bursts, 20 during swaps and 21 setup status frames. Healthy bursts triggered no reconnects. Each replacement subscribed from the last cursor. The longest swap took 150 virtual ms with an immediately answering replacement. The test observed no session gaps, transient status changes or degraded time. Its timing excludes real network and native scheduling delays.

## Checks before the final review at `7d87ce32e0`

The following selections ran with local doubles or loopback and at most two concurrent package test workers. The focused 12-case mobile test and 23-case metrics run are subsets of the package selections.

- Runtime passed 674 tests in 50 files. Mobile passed 1,110 tests in 116 files, with one skip. The existing opt-in fleet benchmark at `apps/mobile/src/connection/fleet-perf.test.tsx:438` was disabled. Both startup graph guards ran. Expo emitted missing-source warnings for dependency source maps.
- The two race-enabled Go commands above passed 75 cases including subtests, with no skips. The interrupted setup case delivered 12 of 12 responses over one new path dial. Bridge vet and formatting passed.
- Both package typechecks and changed-file Oxlint exited zero. Root ratchets, web catalog checks, discipline and whitespace checks passed. The first ratchet attempt on a filtered installation lacked the web compiler. A frozen offline workspace install supplied the dependency.
- `git merge-tree --write-tree HEAD b94c6df3df0fadf1dae616e5c79f262469f3e9af` returned a tree without conflicts. The speed branch remained separate. This establishes merge compatibility only.

```sh
pnpm --filter @goat2/client-runtime exec vp test run --maxWorkers=2 src/connection src/goat2/resumeRaceE2e.test.ts src/goat2/sessionRemovedPhone.test.ts src/goat2/commandMethod.test.ts src/operations/dispatch.realSupervisor.test.ts src/operations/dispatch.socketLoss.test.ts
pnpm --filter @goat/mobile exec vp test run --maxWorkers=2 src/connection src/startupModuleGraph.test.ts src/features/home/splash-screen-coordinator.test.tsx src/lib/startupMetrics.test.ts GoatBotScreen. GoatBotRouteScreen. useMobileBotRoster. useMobileGoatBotSession. MobileBotChatSwitcher.test mobileGoatBotEnsure.test ThreadRouteScreen.resolved-creation ThreadDetailScreen. thread-route-hydration threadOutbox thread-outbox. remote-environment-projections.test use-thread-composer-state. useOfflineSnapshotAge.idle PendingMessageWaitReason thread-route-fallback.test useKeptPerComputer mobileGoatBotEnvironment useMobileGoatBotHomeMode GoatBotComposer.test ThreadScreenHost.test
pnpm --filter @goat/mobile typecheck
pnpm --filter @goat2/client-runtime typecheck
pnpm lint:oxlint --threads=2 $(git diff --name-only bb53137d1d HEAD -- '*.ts' '*.tsx')
pnpm check:ratchets
pnpm check:i18n
node scripts/check-discipline.ts bb53137d1d HEAD
git diff --check bb53137d1d HEAD
```

NOT RUN: Fleet benchmark, full unfiltered package suites, a combined speed build, native app builds, physical path changes, device battery profiling, CI, PR or release.

## Combined review follow-up

Grok's first combined review passed the supervisor-wide path-event count, closed candidate handling, credential refusal and burst pacing. It identified one P1, accepted after tracing `connectedLease.ts:764-775,901-925` at `7d87ce32e0`. A long foreground return can arrive while the offline probe owns the lease. That monitor consumes the wake, so the supervisor never sees the instruction to retry past a potentially stale offline report. The fix must retain that one wake only through the current probe, leave its original three-second deadline intact, keep an answering session and never schedule repeated retries in a real outage. This preserves the final lease's decision to release silent offline sessions. A concurrent stop can still delay a refusal recorded by an already finishing race or upgrade. A later dial checks admission again.

At `92160f9338`, the new mobile case stayed offline at generation one, and the duplicate-wake case saw one session when it needed two. At `5251f90023` the lease keeps a single retry flag for the check already running. Each check starts with the flag cleared. A delayed foreground wake while the network still reports offline enables the supervisor's existing one-attempt override only if the probe stays silent. The mobile test holds tunnel eviction for 500 virtual ms, verifies no new dial at 2,999 ms and recovers the missed turn at the 3,000 ms probe boundary. The active socket survives a successful probe. Two wakes during a genuine outage yield one extra attempt and then a full minute without further dialing.

Observed at `5251f90023`. All 13 mobile roaming tests, 14 lease recovery tests and the broader 676-test client-runtime selection passed. Rerunning the four-seed simulation and 20-swap test produced the same counters as above. Both package typechecks, changed-file Oxlint, discipline and whitespace checks passed.

The broader mobile selection at `5251f90023` passed 1,111 tests across 116 files with only the opt-in fleet benchmark skipped. Root ratchets and the web i18n check also passed. No CI or device evidence was generated.

## Intermediate build interruption test

The coordinator reported testing `3cf94598073` separately on the iPhone 17e Simulator and Android 15 emulator. Only the isolated Replay host was paused for 135 seconds in each run. Thread on iOS retained its reply and one-character draft. Bot on Android retained the Korean draft and previous reply. After each resume, one new fixture reply appeared exactly once. The test exercised a host interruption. It did not switch radios. Android Phone Use returned `target_covered` and `unimplemented` on the pairing button, so the coordinator used one adb tap to pair the scratch device.

This evidence predates the catalog, compiler and Bot draft recovery fixes. The later candidate needs its own device verification.

## Final candidate and CI

The early identity regression was reproduced on `dadf8fc12d1` with the original test filenames. Six mounted tests lost the local attachment lease on refusal. The installed resolver test also failed. All seven passed on `da5de698747`, along with 104 focused tests. The initial draft proof now starts against the admitted route. Re-admission still requires a separate live check. Permanent removal, logout and identity changes invalidate pending recovery. This fix followed the second review round.

At `dee61ec8ac7`, the integration run reported 10,637 mobile and 4,848 client-runtime tests passing with no skips. The coordinator repeated 287 mobile and 42 runtime tests. The iPhone 17e Release Hermes Dev build retained a draft and the prior answer through a 135-second pause of the isolated host. The next Replay answer arrived once after resume. This exercised host loss, not cellular handover.

PR #6049 run 49324227538 failed the first mobile roaming test before any frame was sent. A temporary 150 ms delay in the initial mock open reproduced the same connecting state with zero writes. The previous 2,000 fiber yields could expire before asynchronous setup finished. Waiting for the predicate against a real deadline passed the delayed probe without advancing fake time. Removed the injected delay. `pnpm --filter @goat/mobile test --maxWorkers=2 roaming.integration.test.ts platform.test.ts directReRace.test.ts` passed 52 tests. Mobile typecheck and focused Oxlint passed. No production timing changed.
