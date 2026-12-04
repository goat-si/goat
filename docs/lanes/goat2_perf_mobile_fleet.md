# Lane goat2_perf_mobile_fleet

Owner report (2026-12-04): past 20 linked machines the GOAT 2 phone stutters. Target: smooth with 25 machines, 150+
threads, 10+ running. TS only (client-runtime + mobile), class C2, light check.

## Fixture

- packages/v1/client-runtime/src/goat2/testing/fleetFixture.ts: one home host forwarding every machine's cards
  (subscribe_cards includeRemote), 8 threads per machine, running threads changing their card once a second with
  400-char excerpts, the whole-fleet frame on each reading (home 5 s, peers 15 s; pen_links STATUS_REFRESH_INTERVAL),
  the summary feed with deltas only on a summary change (ws/mod.rs summary_eq_for_delta), host_status every 5 s,
  inbox every 30 s, on a simulated clock. Two caught_up models: "sync" (the host today: a live cards_caught_up only
  when a machine syncs, joins or leaves, ws/mod.rs RemoteSide::on_event; measured by goat2_perf_host_push as 2 per 39
  changes) and "change" (one 50 ms after each change, as push/1 will send one per flush).
- apps/mobile/src/connection/fleet-perf.test.tsx drives the frames through the phone's real code: makeGoat2Wire,
  subscribeGoat2Shell with the phone's cursor persistence (createMobileGoat2CursorPersistence), the shell reducer
  (applyShellStreamEvents, as state/shell.ts applyItems), steady-shell and thread-shell atoms (as state/threads.ts),
  FleetInterestSession with the session's fleet feed, and the real useFleetMachines hook, rendered with React into
  jsdom under Profiler (Home: navigation shells with memo rows; a thread screen: one remote thread's shell; the
  machines list: useFleetMachines). Rows are stand-ins (a div), so React time is a floor, not the device's.
- Two count-only budget tests run in CI (both caught_up models). GOAT2_FLEET_PERF=1 runs the measuring pass
  (GOAT2_FLEET_PERF_SECONDS, _MACHINES, _CAUGHT_UP, _MEMORY, _OUT, _PROFILE for a CPU profile,
  GOAT2_FLEET_PERF_WHOLE_FEED to replay the old fleet feed).

## What grew with machines (before, 25 machines, 300 simulated s)

| Path | Today's host | push/1-like caught_up | Growth |
|---|---|---|---|
| Machines list (useFleetMachines): presented every thread of the home environment on every card change, re-rendered the machine pill on every change and every fleet frame | 5.3 commits/s | 8.8 commits/s | O(threads) per change, x changes |
| Whole-fleet frame (session.ts subscribe_fleet), resent per reading of any machine | 28.6 kB/s | 28.6 kB/s | machines x machines |
| cards_caught_up flushed the 250 ms card batch at once | - | Home 7.0 commits/s | O(changes) |
| Baseline (cursor + every card) encoded on every cursor move, dropped past 512 KiB (PERF-P0-08 note) | 0/s (cursor goes stale) | 14 calls/s | O(cards) x changes |
| Remote card projection walked every card and inbox item per remote card | in flush | in flush | O(cards) per card |
| Sockets / subscriptions / interest frames | 1 / 5 / 8 on connect | same | constant |
| host_status / usage polling per machine | none (one host_status sub) | none | constant |
| Heap over 10 simulated minutes | 161.3 -> 164.0 MB, flat after minute 1 | | none |

Not on the phone: per-machine sockets (MAX_ACTIVE_MOBILE_SOCKETS = 2) and Pen tunnel sessions (mobile transport lane).
GOAT 1 (916b5ccc1b2) has the same HomeRouteScreen, steadyShells and environment cache; it has one environment per
machine, so a machine's change recomputes only its own rows. GOAT 2 folds every machine into the home host's one
environment, which is why per-change O(threads) work grew with the fleet. GOAT 1 has no useFleetMachines.

## Fixes

1. shellMethod.ts: a live cards_caught_up no longer ends the 250 ms batch; the pending flush saves the cursor with the
   cards it emits (a socket lost before it leaves the older cursor, which replays them). Remote cards are scoped per
   machine once per flush (shellLive.ts makeRemoteMachineScope). The baseline is written at once, then at most every
   2 s (shellLive.ts makePersistThrottle), and the waiting one on close.
2. fleetFeed.ts + session.ts: the phone reads subscribe_fleet_summary (one list, deltas only when a machine's
   membership, state or counts change), sorted by node id like the host's list, so the same 8 peers stay "visible";
   a host that refuses it or answers nothing in 5 s gets the whole-fleet feed. fleetInterest.ts republishes only when
   a machine's id, name or state changes.
3. useFleetMachines.ts: each source row is presented once (WeakMap), and the bounded state is kept when no thread
   changed what a machine summary shows (machine, waiting, working).

## After (same fixture, 300 simulated s)

| 25 machines | Today's host before -> after | push/1-like before -> after |
|---|---|---|
| JS ms per simulated s (x86 VM, JIT) | 10.1 -> 6.4 | 18.6 -> 6.9 |
| inbound kB/s | 43.0 -> 14.5 | 59.9 -> 31.4 |
| machines-list commits/s | 5.3 -> 0 | 8.8 -> 0 |
| Home commits/s (rows re-rendered/s) | 3.5 -> 3.5 (12 -> 12) | 7.0 -> 3.5 (12 -> 12) |
| thread screen commits/s (idle remote thread) | 0 -> 0 | 0 -> 0 |
| persistence calls/s | 0 -> 0 | 14 -> 1 |

| JS ms per simulated s, today's host | 5 machines | 10 | 25 |
|---|---|---|---|
| before | 1.65 | 4.2 | 10.1 |
| after | 0.81 | 2.8 | 6.4 |

Red-first: shellMethod.liveBatch.test.ts failed on goat2 (5 batches for 5 changes, 11 baseline writes for 10 cursor
moves); fleet-perf.test.tsx budgets failed on goat2 (subscribe_fleet opened). fleetFeed.test.ts covers summary,
deltas, refusal and the silent older host.

Light check round 1 (gpt-6.1-terra, 8063cc6a348): P1, a machine-scoped cards_reset that removes no card saved the
cursor store while a batch waited, so an afterSequence resume could start past a card the consumer never got. Fixed:
saveCursorStore emits a waiting live batch first, for every save path (red-first test in shellMethod.liveBatch.test.ts).

## Left for other lanes

- goat2_perf_host_push (sent 2026-12-04): today's host leaves the phone's cursor stale (a reconnect replays every
  change since subscribe); push/1 sends one cards_caught_up per flush with a remotes delta and batches card_changed.
  Card frames are 14.4 kB/s at 25 machines. When push/1 lands behind its capability, subscribeGoat2Shell consumes
  cards_changed as one flush.
- Home still recomputes the whole navigation list per batch (O(threads), ~2 ms/s here). goat2_perf_mobile_memory
  measured split view: 12 renders/s with 3 live environments flushing out of phase, and 6 navigation-atom
  notifications per snapshot set; next slice of this lane.

## Slice 2: phone consumes push/1 (stacked on goat2_perf_host_push@9cd23e6f867; lands after its squash)

- goat2/push.ts: when phone_hello advertises push/1, the shell sends set_push {coalesceMs: 300} once per connection;
  mergeCardCursor merges a delta cards_caught_up (replace or insert by nodeId, sorted; a host sends a whole cursor
  whenever a machine leaves).
- shellMethod.ts: cards_changed takes each card by the card_changed rules (one takeCard for both). Under push/1 a
  live cards_caught_up ends one host batch: the pending cards go out at once with that cursor (no extra 250 ms phone
  timer); without push/1 the slice-1 behaviour stays. The initial burst still comes as card_changed (only live changes
  are held), so the one-shot cards readers (usageMethods readLocalCardsSnapshot, botMethods bootstrap) are unchanged.
- Fixture caughtUp "push": the host double advertises push/1 and, after set_push, sends one cards_changed per window
  with changes plus one delta caught_up.

| 25 machines, 300 simulated s | today's host (sync) | push/1 |
|---|---|---|
| card frames/s | 12 | 3.33 |
| caught_up kB/s (cursor kept current) | 0 (cursor stale) | 1.1 (vs 16.9 for one per change) |
| Home commits/s | 3.5 | 3.33 |
| persistence calls/s | 0 | 1.0 |
| JS ms per simulated s | 6.9 | 7.3 |

Each running card in this fixture changes once a second, so push/1 saves few card bytes here; its byte savings come from
several changes of one card in a window and from foldLaunched, which the phone does not ask for yet (it needs a
launch_fold row first). known needs a persisted compact card index (the baseline is dropped past 512 KiB).
Red-first: shellMethod.push.test.ts failed on the previous shellMethod (no set_push, cards_changed ignored).
