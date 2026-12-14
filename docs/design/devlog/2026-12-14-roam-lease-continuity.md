# Roam lease continuity: Wi-Fi <-> cellular without avoidable reconnects (roam1214 lease lane)

## Goal
While a phone (iOS or Android) streams a Bot or Thread answer and moves between Wi-Fi and cellular, the connection
layer in `packages/client-runtime/src/connection/**` must not show or cause reconnects a working path could spare,
and must not dial sockets it does not need (battery, and every extra Pen dial competes with the working session on
the host). Hard failures stay truthful and interruptible. No wire changes; no timeout lowered on a hunch. Mobile path
events (`apps/mobile/src/connection/**`) and visible cache/replay belong to sibling lanes.

Base: `origin/goat2` 75f3f89691 (2026-12-14). Prior work read first: #5960 (devlog
`2026-12-14-mobile-resume-freeze-connection-layer.md`: R1 wake cutover, R9 race restart, R10 wake after tunnel
eviction), #5994 (Pen cancels abandoned mobile dials before they evict a working session), #6018 (lists and thread
work stay visible while reconnecting), #6027 (opt-in Rust Pen transport, same JS contract). GOAT 1 (v1
`packages/v1/client-runtime/src/connection/` before Stage 3 PR-4, now these files) had the same lease monitor; the
resume race and upgrade probe are GOAT 2 additions.

## Method: deterministic roam simulator (red baseline)
`roamSimulation.test.ts` (the simulator lives inside the test file) drives the real `EnvironmentSupervisor` and lease monitor with the fake Pen driver on
TestClock. A socket lives on an interface: one on a Wi-Fi the phone left is dead (silent, no close until a 90 s silence
watchdog), one on cellular keeps working after the phone joins Wi-Fi, a 1-6 s blip on the same network keeps its
sockets. Wi-Fi sessions are direct (250 ms dial, 40 ms RTT), cellular ones relay (900 ms dial, 220 ms RTT); a streamed
answer queues a probe reply 250 ms behind its frames. Each seed scripts 55 episodes 6-40 s apart: handoff through a brief
offline, handoff without one, back to Wi-Fi, blips, short and long foreground returns (some after a roam while away
with the foreground and network wakeups landing together, either order), duplicate network-changed wakeups (35%,
150-1200 ms apart) and VPN noise; half of it while streaming (pending reply, frames flowing).

Baseline at 75f3f89691 (seeds 1-4):

| metric | s1 | s2 | s3 | s4 |
|---|---|---|---|---|
| supervisor events | 110 | 114 | 123 | 101 |
| sockets dialed (full / replacement / upgrade) | 83 (7/63/13) | 84 (10/59/15) | 84 (7/69/8) | 90 (3/73/14) |
| dials that never carried the session | 48 | 50 | 53 | 56 |
| replacement dials beside a still-working socket | 42 | 35 | 37 | 39 |
| ready epochs dropped (left "connected") | 34 | 33 | 30 | 33 |
| of those, replacement already authenticated (handover) | 28 | 24 | 24 | 31 |
| session swaps / session cleared to none | 34/34 | 33/33 | 30/30 | 33/33 |
| avoidable reconnects | 34 | 33 | 30 | 33 |
| recovery p50 / p95 (ms) | 1714/3638 | 2444/3953 | 2171/4429 | 2300/4704 |

## Findings (baseline line numbers)
| id | sev | where | finding |
|---|---|---|---|
| L1 | P1 | `supervisor.ts:1169,1235`, `connectedLease.ts:742,595` | Every swap to a held replacement (resume race "replaced", upgrade "upgraded") ends the attempt through `ensuring(clearLease)`: the session goes to none (every thread/shell/config stream switches to empty, initial config reads none) and the next attempt reports "connecting" before it adopts the already-authenticated socket; it also queues for an establishment slot (`supervisor.ts:890`) behind other machines' cold dials. Proven: 24-31 handover drops per script. |
| L2 | P1 | `connectedLease.ts:705-721` | A network signal during a network-started wake race kills its replacement dial and starts over: NetworkChanged online then the network-changed wakeup of the same move (mobile sends it after eviction, <= 500 ms + forget), or a duplicate path event, each throw away a dial and delay recovery by its elapsed time. |
| L3 | P2 | `connectedLease.ts:213-217` | A working socket whose probe reply takes over 150 ms (relay RTT, reply queued behind a streamed answer) gets a replacement dialed beside it on every wake; when the dial wins, a working session is swapped. 35-42 per script. |
| L4 | P2 | `connectedLease.ts:569-577` | An offline spell over 3 s ends a lease whose socket would survive (the W4-2 offline probe). Truthful by design. Tried and dropped after C review round 1 (see Decisions); unchanged. |

| L5 | P2 | `connectedLease.ts:213-217` (fixed 150 ms grace) | Found while measuring: an idle relay socket answering in 220 ms can never answer inside the grace, so every wake dials a replacement beside it (the simulator's 27-52 replacements beside a working socket after L1-L4 were almost all this). |
| L6 | P3 | `connectedLease.ts:733-736` | A return to the foreground restarts the upgrade schedule even after a probe on the same path already landed on a relay again. |

## Plan (after the A review)
1. L1 handover in place (`supervisor.ts`): an attempt whose lease ended for a held replacement (resume race "replaced",
   upgrade "upgraded"), while the connection is still wanted, not suspended and the route still usable, publishes
   the replacement in place of the old session while the old socket is still open, then the old scope closes; the
   next attempt adopts it with no "connecting", no prepared reset, no setup slot and no setup sample. Anything else
   takes the clear path (session none, connecting, dial). An upgrade's direct session that closes during its idle
   wait is never handed over.
2. L2 path-event generations (`connectedLease.ts`): each path event (network back online, the network-changed
   wakeup) counts. A race a path event started keeps its replacement dial across later path events; the first such
   event arms one restart at `RESUME_SILENT_CUTOVER_MS` that later events never move. A "kept" answer or a
   replacement dial older than the newest event must answer a probe sent after it before it settles the race.
   Foreground-started (R9) and request races keep the immediate restart.
3. L3 frames: a wake race defers its dial one grace step at a time while the old socket keeps receiving frames,
   never past the wake cutover from the race's start. The probe stays authoritative on its own deadline. Request races
   unchanged.
4. L5 learned grace: twice the last wake-probe answer time on the same path kind (direct, relay), kept by the
   supervisor across leases, between 150 ms and `RESUME_PROBE_GRACE_MAX_MS` (1 s). GOAT 1 waited an RTT-based
   quiet period before switching (v1 `connectedLease.ts:88-104` @ origin/dev bd37d35b33).
5. L4: tried as "parking" (show offline, keep the socket, resume it on the network's return) and dropped after C
   review round 1; the lease ends at the 3 s offline probe as on goat2.
6. L6: a foreground return does not restart the upgrade schedule once a probe on this path landed on a relay again;
   a path event or a direct candidate does.
7. Simulator accounting per the A review: per-socket release, a probe reply needs the socket alive when it lands,
   recovery from the network's return, "connected" over a released or missing session counts as false, zero-length
   transitions apart from visible interruptions, the headline defined once (`avoidableReconnects`: a swap of a
   still-working socket to no better a path, or a swap through session none and a status drop with its replacement
   already authenticated). The 4-slot gate contention case is a focused test.

## Decisions
- L1 changes one consumer-visible order: subscribers see the replacement published while the silent socket is
  still open (it closes at the same instant). `leaseRecovery.test.ts` pinned the old order (released before
  published); it now pins old -> new with no none in between. The real-session E2E showed why: with the old socket
  closed first, the thread stream lost its transport before the new session appeared.
- L4 parking was dropped. It made every avoidable reconnect go away in the simulator, but it needs consumers outside
  this lane to change first: `operations/dispatch.ts:94-125` checks the same session once, 5 s after a lost
  reply, and otherwise waits only for a different session, so a command lost while parked waited up to its 10 minute
  bound when the same socket resumed (Astra C P1-4); and a parked lease swallowed the `application-active-long`
  override that dials past a stale offline report (Astra C P1-3, Neon C P1-3), and a parked socket's later close
  showed connecting or backoff while offline (Neon C P1-4). The 16 avoidable reconnects left in the simulator are all
  of this kind. A follow-up that wants them needs dispatch and resend to recover on the same session after "offline",
  then parking can return with the long-resume override.
- A held replacement is adopted only through a committed handover: every other end of an attempt closes it (before,
  a replacement handed over as the old session's close won, or as the host revoked the pairing, stayed open behind a
  blocked or backoff state and was adopted later). A candidate's close is watched from the moment it authenticates;
  one that closed is never confirmed, handed over, published or adopted.
- Confirmation against path events: a replacement dialed before a later path event must answer a probe sent after
  the newest event; a further event during that probe needs another answer, all within one cutover from the first
  confirmation, and the generation is checked again inside the uninterruptible handover.
- The restart deadline is a timer fiber joined by the monitor loop (no queue token to go stale or be lost), and each
  race or upgrade carries a hand-off flag set inside its uninterruptible handover, so stopping it right after the
  handover still ends the lease (Neon C P1-1/P1-2).
- An upgrade whose path reads unknown counts as a failed probe, not as relay confirmed (L6 only reacts to a relay).
- Path events are counted by the supervisor as they are signalled (`supervisor.ts` `pathEvents`), not by each lease
  monitor: the run loop drains the signal queue between two leases, so a move that landed during a handover was lost
  and the adopted socket was never probed on the new path. Each handed-over candidate carries the count it was proven
  fresh against; a lease that starts on a candidate with an older count starts a wake race at once (Astra C round 2).
- L2 trades the immediate restart on a duplicate path event (which threw the dial away) for a restart at most the
  cutover later when the dial really hangs.
- L5 slows a dead socket's replacement on a slow path: the dial starts at twice the last answer time (at most 1 s)
  instead of 150 ms. Recovery p95 still improves in every script (the dial is no longer thrown away).
- Not changed: upgrade probes after a path event (Part 8 TS-4: a move can open a direct path); in the simulator they
  are most of the remaining unused dials (9-28 per script) because cellular never offers a direct path.

## Verification Proofs
Simulator, same scripts and classification, base 75f3f89691 vs this branch (seeds 1-4, 101-123 supervisor events
each, 55 episodes):

| metric | base s1/s2/s3/s4 | branch s1/s2/s3/s4 | total base -> branch |
|---|---|---|---|
| avoidable reconnects | 34/33/30/33 | 4/8/4/0 | 130 -> 16 (8.1x) |
| of those, with the network up | 20/17/15/19 | 0/0/0/0 | 71 -> 0 |
| of those, after the device reported offline since the last swap | 14/16/15/14 | 4/8/4/0 | 59 -> 16 |
| session gaps (all subscriptions torn down) | 34/33/30/33 | 6/9/6/2 | 130 -> 23 |
| zero-length status drops | 28/24/24/31 | 0/0/0/0 | 107 -> 0 |
| visible interruptions (online) / ms | 6/9/6/2, 7800 ms | 6/9/6/2, 7800 ms | same (offline spells) |
| sockets dialed | 83/84/84/90 | 43/44/35/49 | 341 -> 171 |
| dials that never carried the session | 48/50/53/56 | 18/16/8/29 | 207 -> 71 |
| replacements beside a working socket | 42/35/37/39 | 2/1/0/3 | 153 -> 6 |
| upgrade dials landing on a relay again | 6/8/4/12 | 16/14/8/25 | 30 -> 63 |
| recovery p95 (ms) | 2196/2117/2402/2582 | 2135/1990/1700/2420 | each lower |
| recovery p50 (ms) | 1250/1491/1319/1298 | 1542/1480/1480/1299 | +292 ms worst |
| "connected" over a dead socket (ms) | 132600 total | 105800 total | lower |

`goat2/resumeRaceE2e.test.ts` (real driver, Pen session and wire over the host double; 20 cycles of 5 healthy
network-changed notices then one silent drop with 2 new messages, requested by the coordinating thread):

| | base | branch |
|---|---|---|
| notices / silent swaps / opens | 120 / 20 / 21 | 120 / 20 / 21 |
| probes on swaps / on healthy bursts / setup status frames | 20 / 100 / 21 | 20 / 100 / 21 |
| reconnects on healthy bursts | 0 | 0 |
| transient status / zero-length / visible / degraded ms | 20 / 20 / 0 / 0 | 0 / 0 / 0 / 0 |
| session gaps | 20 | 0 |
| messages received / lost / repeated | 40 / 0 / 0 | 40 / 0 / 0 |
| each resubscription after epoch ep-1 and the last seen seq | yes | yes |

RED: `roamLease.test.ts` 13 of 18 fail at base 75f3f89691, and 3 (closed replacement, closed upgrade before its
first idle check, third path event during confirmation) fail at the round-1 head 175ca18f75. The guards that pass at
base: disconnect during a dial, a truly gone host, frames without a reply still dial, a revoked old session leaves no
socket while blocked, and the interrupt-at-handover sweep (an offline signal at every millisecond 440-460 ms: never
more than two sockets, one session after recovery; TestClock does not reach the window inside the uninterruptible
handover, so the hand-off flag fix rests on reading the code). The simulator bound fails at base ("expected 130 to be
less than or equal to 13"); the E2E fails at base on transient status and session gaps.

Gates on the final head (see Review for the SHA): `vp test run` in `packages/client-runtime` (4 workers),
`vp test run src/connection` in `apps/mobile`, `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm check:ratchets`,
`node scripts/check-discipline.ts 75f3f89691` - results in the Review section.
NOT RUN: a real device or a real network toggle (not asked; the simulator and the host-double E2E stand in), the
Release Hermes simulator proof (no `apps/mobile` production file changed), CI on a PR (no PR opened, as asked).

## Review
- A (plan audit), Codex `gpt-6.3-astra` high on f18ce5d513: BLOCK, three P1s, all taken into the plan above:
  L1 publish before the old scope closes, guard the upgrade candidate's close, keep explicit teardown and close
  codes; L2 a queued pre-move answer must not settle "kept" (fresh probe, non-sliding deadline); L3 bound the frame
  deferral from the wake. P2s taken: split zero-length transitions from visible interruptions and avoidable
  reconnects, fix recovery and lifetime accounting, slot contention case, real hard failures (revoked, gone host,
  disconnect). It also checked the consumers: durable subscriptions switch on session identity
  (`rpc/client.ts:531-545`), registry eviction waits for none on disconnect (`registry.ts:1304-1314`).
- C round 1 on 175ca18f75: Codex `gpt-6.3-astra` high BLOCK (P1: third path event during the confirmation
  probe; closed or orphaned candidate published or held; parking loses the long-resume override; parking strands a
  lost command up to 10 min via dispatch's one-shot same-session check), Antigravity `gemini-4-neon` high BLOCK
  (P1: a race or upgrade stopped right after its uninterruptible handover loses the "handed over" result and can open
  a third socket; the restart notice queue can go stale or be lost in raceAllFirst; the two parking P1s). All fixed
  or removed in 0f47b53b0c (Decisions). P2s taken: restart ownership (timer fiber), unknown upgrade path, simulator
  bounds on visible interruptions and the offline split. P2 recorded: the simulator drops every reply after a socket
  dies, so queued replies across path changes are covered by focused tests, not by the simulator.
- C round 2 on f5e2c61efe: Antigravity `gemini-4-neon` APPROVE (all round-1 P1s verified; P3 fix forward: the
  learned grace records answers queued behind a stream without decay, capped at 1 s). Codex `gpt-6.3-astra` BLOCK
  with one P1: a path event between the race's last check and the next lease's monitor was drained with the old
  queue, so the adopted socket was never probed on the new path. Fixed after the last allowed round in 6b6f796f08
  (Decisions, supervisor-scope path-event count), with a test that fails at f5e2c61efe ("expected 2 to be 3") and
  passes after; not re-reviewed (two rounds max). Its P2s taken: the simulator's offline-split metric is relabelled to
  what it measures (an offline report since the last swap), and the handover publication reads disconnect and
  suspension after the route check yields.
- Gates on 3dd30603d1 (code identical to the pushed head; the next commit only adds this line): `packages/client-runtime`
  414 files / 4841 tests passed; `apps/mobile` src/connection 45 files / 405 passed, 1 skipped; `pnpm -r typecheck`,
  `pnpm lint:oxlint`, `pnpm check:ratchets` exit 0; check-discipline 0 findings. Simulator and E2E numbers as in
  the tables above.
