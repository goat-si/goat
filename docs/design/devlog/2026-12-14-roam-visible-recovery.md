# Roam visible recovery: a bounded follow-up experiment (roam1214 visible lane)

## Goal
Requested by the coordinating thread after the lease lane (`2026-12-14-roam-lease-continuity.md`, reviewed head
41fa0c973c, which stays untouched): cut the visible gaps and the work left after a roam, on a separate branch
`goat2_roam1214_visible` from 41fa0c973c. Scope: `packages/client-runtime/src/connection/**`, plus
`operations/{dispatch,resendAfterSocketLoss}.ts` and their tests. Keep a candidate only if offline, auth and long
resume stay truthful, requests stay idempotent with ambiguous results reported, nothing is sent twice or waits
stranded, and battery and the recovery tail are proven no worse. Explicit revocation is integration's; untouched.

## Starting point (41fa0c973c, simulator seeds 1-4)
- 23 visible interruptions (6/9/6/2), 7800 ms online-degraded: every one is an offline report followed by the 3 s
  offline check ending the lease; when the network returns the status shows offline/connecting until a full dial ends.
- 16 avoidable reconnects after an offline report (4/8/4/0): the socket survived the blip but the ended lease closed
  it, so the return dials a new one.
- 63 upgrade dials landing on a relay again (base 30): leases live longer, so their 30 s and 300 s probes fire.
- The rejected L4 (parking with the session still published) hazards: new requests went to a silent socket
  (`rpc/client.ts` `currentSession` only checks the session), dispatch's one-shot same-session check stranded a lost
  message for 10 minutes, the long-resume override was swallowed, a parked socket's close flashed connecting.

## Candidates
- V1 keep the socket through an offline spell, consumers as today: when the 3 s check finds a silent socket with the
  device offline (Pen targets only), the lease publishes no session and shows offline, exactly what consumers see on
  goat2, but keeps the socket inside the lease. The network's return races it like any wake: an answer to a probe sent
  after the return republishes the same session (no dial); silence dials a replacement beside it as today. The
  long-resume wake and Retry end it and dial (the goat2 override). A close while offline shows offline, not connecting.
  `dispatch.ts`: after its 5 s grace the pinned session counts whenever it is connected again (not only once).
- V2 remember a relay-confirmed upgrade across leases: an upgrade probe that landed on a relay at path-event count N
  tells the next lease at the same N to skip its 30 s probe (the 300 s step stays, and any path event or direct
  candidate resets it).

## Decisions
- V1 REJECTED after independent review and a paired measurement, and reverted (27ec4c5d87). Kept here for the record:
  a Pen lease whose socket went silent while offline published no session and showed offline but kept the socket; an
  answer after the network returned republished the same session; `dispatch.ts` watched for that session after
  its grace. It removed every avoidable reconnect in the roam scripts (16 -> 0) and 23 full dials, but:
  1. Recovery tail: in long offline spells where the socket died (new paired scenario, below) the kept socket first
     has to stay silent through the wake grace before a replacement dials, while an ended lease dials at once on the
     return: recovery p95 900 ms -> 1480-1840 ms, p50 250-900 -> 830-1270 ms, online-degraded 92.0 s -> 100.6 s,
     upgrade dials 2 -> 42. It fails the "recovery tail no worse" bar.
  2. Ambiguous results (Astra C P1): a command still waiting for its reply when the lease was kept outlived
     dispatch's 60 s timeout instead of failing as "result unknown" when the lease ended (`goat2/wire.ts`), and the
     mobile outbox treats that timeout as retryable (`apps/mobile/src/state/thread-outbox-model.ts`).
  3. A queued pre-move answer republished the kept session before the latest path was confirmed, and publication
     did not check suspension (Astra C P1).
  4. Consumers keyed on a new session never heard of the return (`state/environmentConnections.ts` session
     generation, failed thread visits, mobile list retries) and registry eviction saw "no session" before the kept
     socket was released (Astra C P2s); fixing those needs files outside this lane.
  A follow-up that wants the saving would need: parking declined while any unary request waits for a reply, a
  replacement dialed at once beside the kept socket on the network's return (so a dead socket recovers as fast as an
  ended lease's dial), a fresh session identity on republication (so reconnect listeners fire), and eviction waiting
  for the release. Each is a separate contract change; none is proven here.
- V2 REJECTED: remembering a relay-confirmed upgrade across leases changed no simulator metric (new relay leases nearly
  always start after a path event, so the remembered count never matches); reverted before commit.
- V3 RETAINED (8ac963e02f): a socket that closed under the 3 s offline check, with the device still reporting
  offline, published "connecting" for an instant before "offline" (`supervisor.ts` failed-probe branch). It now
  skips "connecting" while the device reports offline; the next loop shows offline and dials only once the network
  returns, as before. No change to dials, probes, timers or recovery (both simulator scenarios identical). Primary
  targets never report offline, so they are unchanged.
- Upgrade work examined, not changed: with V1 applied, 94 of its 98 upgrade dials in the roam scripts were the 2 s
  probe after a network-changed wakeup on a relay lease the race kept (54 on Wi-Fi, 40 on cellular); the retained head
  makes 86 upgrade dials (24/21/13/28), of the same kind: Part 8 TS-4. Client-runtime
  cannot tell cellular noise from a move that opened a direct route; the platform knows the interface type
  (`apps/mobile/src/connection`, sibling lane).
- The 23 visible interruptions on the roam scripts are real offline spells of over 3 s: offline is shown while the
  device is offline and until the new socket is up; no candidate here shortened them without the costs above.
- Recorded, not changed: a socket closed with a retry delay (for example over the socket cap) while the device is
  offline shows backoff rather than offline; showing offline there would drop the host's retry deadline.

## Verification Proofs
Paired long-offline scenario (`roamSimulation.test.ts` "long offline spells", printed; 40 spells of 3.5-8 s per
seed; over the 160 spells 79 killed the socket, and 42 of those moved to the other network), seeds 1-4:

| metric | 41fa0c973c (= retained head) | V1 (rejected) |
|---|---|---|
| sockets dialed | 42/42/42/43 | 31/33/36/32 |
| upgrade dials | 0/0/1/1 | 7/13/9/13 |
| avoidable reconnects | 19/23/15/24 | 0/0/0/0 |
| visible interruptions / online-degraded ms | 40 each, 92000 total | 36/35/38/36, 100600 total |
| recovery p50 (ms) | 250/250/250/900 | 830/1190/830/1270 |
| recovery p95 (ms) | 900/900/900/900 | 1480/1520/1520/1840 |

The roam scripts (`roamSimulation.test.ts` bound, baseline 75f3f89691) are unchanged by V3: 16 avoidable
reconnects, 171 dials, 23 visible interruptions, p95 2135/1990/1700/2420 ms, as on 41fa0c973c.

V3: `roamLease.test.ts` "shows offline, never connecting or backoff, when it closes N ms into the offline report"
fails at 41fa0c973c for 0, 1000 and 2999 ms ("expected [ 'connecting:1' ] to deeply equal []") and passes at the
retained head; the 5000 ms case (the lease already ended) passes at both.

Gates on the retained head (code of 8ac963e02f): `packages/client-runtime` 414 files / 4846 tests passed; `apps/mobile`
src/connection 45 files / 405 passed, 1 skipped; `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets` exit 0;
check-discipline from 41fa0c973c 0 findings. Net diff against 41fa0c973c: `supervisor.ts` (+6/-1), one focused test group,
the paired scenario.
NOT RUN: device or real network toggle, Release Hermes proof (no `apps/mobile` file changed), PR CI (no PR).

## Review
(filled in as the work moves)
- C round 1 on 4192e3eaa7 (V1), Codex `gpt-6.3-astra` high: BLOCK, P1s as listed under V1 (stale answer republished,
  outstanding command outliving its timeout, recovery tail unmeasured for dead parked sockets), P2s (session
  generation, registry eviction, backoff while offline). Disposition: V1 rejected and reverted; the paired measurement
  it asked for confirmed the recovery-tail regression.
- C round 2 on dda0f1dba3, Codex `gpt-6.3-astra` high: APPROVE, no P0/P1 (V1 fully reverted; the V3 change skips only
  the offline intermediate state; real dials still report progress; blocked and retry-after handling preserved). P3
  devlog figures corrected in the next commit.
