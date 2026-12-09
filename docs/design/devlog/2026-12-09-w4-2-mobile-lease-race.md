# W4-2: mobile connected-lease offline zombie and 150 ms speculative race on stale requests

Lane: Nightly .4 W4-2. Branch `goat2_w4_2_mobile_lease_race` from `origin/goat2` `ae6a3d309475`. Class C3 (shared
client-runtime connection supervisor used by mobile, web and desktop). Plan audit (A-Gate) and code review (C-Gate) by
codex `xai/grok-4.7` xhigh, per the coordinator's brief.

## Goal

A phone that loses its network while GOAT is in the foreground shows its machines as offline within about 3 s, and
reconnects as soon as the network returns. A Pen socket that stops answering a pending request is replaced by a
speculative socket raced against it after 150 ms, instead of waiting for the wire's silence watchdog. Neither change
opens more than one extra socket, leaks a socket, or delivers frames twice.

## Baseline and audit evidence

- Reported (Mobile .3 pre-release audit, branch `goat2_mobile3-hermes-guard`, devlog `2026-12-09-mobile-3-prerelease-audit.md`):
  P1, `connectedLease.ts` starts a 3 s probe on `NetworkChanged offline` and ignores its failure, so a Pen lease and its
  machine badge stay connected while the app is foregrounded until the socket silence timeout.
- Inferred from reading code at `ae6a3d309475`:
  - `packages/v1/client-runtime/src/connection/connectedLease.ts` monitor loop: the `Probe` event only clears
    `probeUnanswered` on success; a failure falls through to `continue`. The offline signal path starts that probe.
  - The silence that finally ends the lease is 90 s for Pen sessions (`packages/goat2-client/src/wire.ts`
    `HOST_SILENCE_TIMEOUT_MS`, used by `goat2/wire.ts`) and 300 s for rpc WebSocket targets
    (`rpc/protocol.ts` `SOCKET_SILENCE_TIMEOUT`).
  - On a Pen target, `RequestUnanswered` (a pending request with no inbound frame over two check ticks, 31.5 s to 63 s at
    mobile's 45 s ping cadence) starts only a lone 15 s in-band probe whose failure is also ignored; the 150 ms
    `resumeRace` runs only on wakeups and `NetworkChanged online`.
  - After a lease ends, the supervisor run loop parks in the offline state when `intent.network === "offline"` and
    `ignoreOffline` is false; `ignoreOffline` becomes true when the lease returned `resetRetry: true` (`replacing`).
    Primary targets map device offline to `unknown` (`supervisor.ts` `targetNetwork`).
  - The Tailnet direct vs relay path race happens inside one Pen dial (Go `pen/internal/pathrace`: direct candidates
    first, relays 100 ms later; TS-4 forgets relay winners on a network change). The JS race is old socket vs one
    replacement dial (`openReplacement`, governor racer slot cap + 1).
  - Frames after promotion: `goat2/wire.ts` `dispose` finishes the wire and removes its listeners before closing the
    socket, and the supervisor closes the old lease scope (`clearLease`) before the next attempt adopts the held
    replacement (`takeReplacement`), so no frame of the loser reaches a subscriber after the winner is published.

## Plan

1. Offline zombie (`connectedLease.ts`): `NetworkChanged offline` on an active socket of a non-primary target starts a
   dedicated offline probe (3 s, loopback budget), kept apart from the other probe so a later focus or resume probe
   cannot cancel it. `NetworkChanged online` cancels it. If it fails and the device still reports offline and the socket
   is still active, the monitor returns `false` (lease ends without `resetRetry`, so the run loop parks in offline and
   does not redial until the network returns). A probe that answers keeps the lease (expo-network false offline).
   Primary targets keep today's behaviour (offline means unknown for them).
2. Stale-request race (`connectedLease.ts`): on a Pen target, `RequestUnanswered` (online, active) starts the existing
   `resumeRace` (15 s probe budget) instead of a lone probe, unless a race already runs. Outcomes as today: kept,
   replaced (adopted, no second dial), dead (lease ends and reconnects), closing (close event decides).
3. Tests (red first, `@effect/vitest` with `TestClock`):
   a. offline while foregrounded: Pen lease leaves `connected` within 3 s, stays parked (no dial) while offline,
      reconnects once on online; an answering socket stays connected; a primary target is unchanged.
   b. stale request on Pen: a race starts 150 ms after the stale-request probe; a faster replacement is promoted (one
      replacement, no third dial, old session released before the new one is published, at most 2 open); an old socket
      that answers first keeps the lease and the replacement closes.
   c. seeded rapid foreground/background/offline/online flaps on a Pen target: never more than 2 open sessions, no held
      replacement leaked, offline ends with the lease parked, online ends with exactly one live session, disconnect ends
      with zero.
4. Gates: `packages/v1/client-runtime` tests and `tsc`, `apps/mobile` tests and `tsc --noEmit`, `pnpm check:ratchets`,
   `v1-lift --check`, `check-discipline`.

Out of scope (other lanes): `packages/goat2-client/`, `apps/mobile/src/screens/SettingsEnvironmentDetailRouteScreen.tsx`,
`apps/mobile/src/hermesRuntimeSafety.test.ts`, host `pen/` Windows direct defaults.

## Audit (A-Gate, codex xai/grok-4.7 xhigh)

CHANGES, folded in before the build was committed:

- P1: a resume race already in flight when the device goes offline could still end the lease with `resetRetry: true`
  (`replaced` or `dead`), which sets `replacing` and so `ignoreOffline`, and dials while offline. Fix: the offline
  arm interrupts and awaits the race (its release closes a replacement not yet handed off; one already handed off is
  adopted, so that outcome still resets and no new socket is dialed), and `dead` while offline returns false.
- P2: a probe that failed because the socket is closing must not park (the close event and its code decide): the offline
  probe now reports answered / failed / silent and only silent parks.
- P2: a focus wakeup while offline started a second in-band probe whose failure is ignored: no generic probe starts while
  the offline probe runs.
- P2: prove the loser's frames are not processed: `goat2/wire.test.ts` delivers a ping and a subscription frame on a
  socket after its wire's scope closed and checks neither is counted nor answered.
- Confirmed: excluding only `PrimaryConnectionTarget` is right; GOAT 1 (`origin/dev`
  `packages/client-runtime/src/connection/connectedLease.ts:186`) also ignores the failed probe and has no Pen race.

## Build

- `4c5208c945` red tests (`packages/v1/client-runtime/src/connection/leaseRecovery.test.ts`).
- `3ee4016370` fix in `packages/v1/client-runtime/src/connection/connectedLease.ts` plus the A-Gate test and the wire
  test; `360b7e0b16` routes the TestClock delays through one `virtualDelay` helper with a `discipline-allow` reason.

## Check (observed on this branch)

- Red first: at `4c5208c945` (no fix) 6 of the 10 new tests failed: offline cases stayed `connected`, stale-request
  cases dialed no replacement, the silent-socket case never ended its lease, the flap test failed at cycle 0 offline.
  The A-Gate race test fails (2 open sessions instead of 1) with the race interrupt removed, passes with it.
- `packages/v1/client-runtime`: `vp test run` 465 files, 5186 tests passed; `tsc --noEmit` exit 0.
- `apps/mobile`: `tsc --noEmit` exit 0.
- `apps/mobile`: `vp test run --project unit --project react` 842 files, 8087 passed, 1 skipped (existing skip; no mobile
  file changed).
- `pnpm check:ratchets` exit 0; `scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD`
  0 findings.
- Hermes: the change adds no Intl, structuredClone or other API missing on Hermes (plain Effect fibers and refs).

## Review (C-Gate, codex xai/grok-4.7 xhigh)

Round 1 on `e7f08a838b`: CHANGES.

- P1: a race that handed off its winner as the device went offline returns true; the next lease adopts the winner while
  offline and never arms the offline probe (its `NetworkChanged offline` was consumed, or dropped by the run loop's
  `Queue.clear`). Fixed: the monitor arms the offline probe when it starts on a device that already reports offline.
  The same arm covers a lease a long resume opened while the device reports offline. Test: "a lease that starts while
  the device reports offline is checked at once and parks when silent" fails with the arm removed, passes with it.
- P2 (kept as designed): an rpc probe that fails with an error reply does not park; an error reply proves the host reads
  the socket, so only a silent probe parks.
- Confirmed: no leak around the race interrupt and handoff; the A-Gate items are in place.
- After the fix: `packages/v1/client-runtime` 465 files, 5187 tests passed, `tsc` exit 0; `apps/mobile` `tsc` exit 0.

Round 2 on `e862a28c6b`: APPROVE, no new P0/P1 (the startup offline probe covers adopted winners and long resumes,
a second `NetworkChanged offline` does not start another, primary targets are skipped).

NOT RUN: physical device or simulator run with real network loss.


