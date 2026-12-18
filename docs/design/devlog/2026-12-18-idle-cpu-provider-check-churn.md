# Idle CPU and provider check-time churn across many machines

## Goal

A phone paired to about twenty machines stays near idle when nothing happens, and a desktop window or phone no
longer re-renders, re-decodes or rewrites its cached server configuration because providers were re-checked with
no visible change.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `63f13bd116` (2026-12-18).

Reported (owner, 2026-12-18, physical iPhone 15 Pro Max with 19 of 21 machines online): 123-185% CPU while idle,
1.79 GiB memory and 15 Jetsam terminations in two days. A Time Profiler capture of 6 s showed 279 samples in
JavaScript timer callbacks against 17 in the native Pen transport.

Inferred from reading code at the baseline:

1. `apps/mobile/src/state/threads.ts` built `environmentThreadShells` from the live
   `threadEnvironment.snapshotAtom`, so Home's subagent rows (`launchSubagentRowsAtom`), the decision inbox and
   every list reading `quietThreadShellsAtom` read the live shell of every enabled machine, past the
   `MAX_LIVE_MACHINES = 3` window that `steadyShells` keeps. The in-memory thread detail tail cache kept up to 200
   full snapshots, and with a page ordered newest first its eviction dropped the newest entries first.
2. `packages/client-runtime/src/rpc/protocol.ts` raced every socket pull against the silence deadline (two forked
   fibers per inbound batch), and Effect's pinger woke every ping interval beside the 5 s silence tick on every
   socket, busy or idle.
3. `packages/client-runtime/src/connection/connectedLease.ts`: a Pen relay session that always waits for a reply (a
   subscription still waiting for its first frame counts) made every upgrade probe end "busy", and a busy probe ran
   again at the same 30 s step: a second session dialed and 100 idle checks every 100 ms, forever.
4. Background: mobile never told the supervisors it went to the background, so a failing machine kept its backoff
   redials running there.
5. Providers: every probe rewrites `probe.checkedAt`. The host feed (`crates/goat2-host-ws/src/ws/feeds_status.rs`)
   sent the whole list for each one; the phone rebuilt and schema-decoded every provider
   (`packages/client-runtime/src/goat2/providersConfig.ts`), published a new server config and rewrote the whole
   cached config to SQLite (`serverConfigProjection.ts`, `serverConfigState.ts`); the desktop's
   `ProvidersProvider` (`apps/web/src/providers/context.tsx`) made a new context value for the whole app on every
   frame and parent render. A live session resending an unchanged catalog restamped its workspace snapshot and
   republished the list (`crates/goat2-host-engines/src/providers/entries.rs`).
6. `apps/mobile/src/connection/platform.ts`: the wake watch is built once through `Stream.share`, so it is one 5 s
   interval for the app, not one per machine. No change.

## Decisions

- Thread lists, point reads and the inbox on the phone read shells through the steady window; machines outside it
  show their last shown or cached snapshot until focused (owner directive).
- The kept thread detail cap is 16, the page read is capped to it, the newest entries are kept, and a memory warning
  drops every kept snapshot whose thread no screen shows.
- One reader pump fiber per connection hands batches to `pull` through `Effect.callback`; it reads at most one
  batch ahead. Keepalive pings go out from the silence tick only after a ping interval with no frame received;
  Effect's pinger is turned off with an infinite interval. The silence tick drains I/O only on ticks where a
  threshold can be crossed.
- A Pen upgrade probe that ends busy twice at one step moves on to the next step (the last step repeats).
- New wakeup reason `background` (sent by mobile on AppState background): no redial timer is armed or acted on, a
  failed connection waits for the foreground wakeup, and leases skip health checks and upgrade dials. Live sockets
  stay open, so a short app switch causes no reconnect wave.
- `probe.checkedAt` is treated as a volatile stamp: the host feed skips a list that moved only that stamp (a flush,
  which answers `refresh_providers`, always sends); the phone emits nothing for such frames and keeps unchanged
  provider objects; the projection keeps the previous provider and returns the previous projection when nothing
  else changed, so neither subscribers nor the SQLite cache see it. Workspace snapshot stamps are not volatile:
  clients use them for their five-minute freshness check.
- Desktop: the context value is memoized; identical lists keep the shown array; a list that only moved stamps is
  shown at most once a minute (never dropped), and at once when this window asked for the refresh (the Providers
  screen's "checked" label).
- Host: an identical live catalog report of the same session within 60 s keeps the snapshot's stamp and publishes
  nothing.
- Review round 1 (independent, read-only) found a P1: the first reader pump checked for a buffered batch in one step
  and registered its waiter in the next, and Effect can yield a fiber between them, leaving a batch buffered and the
  reader waiting. Both sides now check and register inside one callback registration; a sweep over the yield point
  (spin counts 2000-2100) is the regression test. Fixed in the same round: a foreground wake still waiting on tunnel
  eviction is dropped when the app went back to the background; a frame is compared only with the last frame whose
  rows all converted (a corrected malformed stamp shows); the desktop keeps its feed state object when only its list
  changed, and a refresh this window runs shows its lists at once until the call settles; a connected machine without
  a decision feed is counted from its live shell; a machine whose kept snapshots were all pushed out reads its page
  again; a repeated live catalog report still moves its workspace to the newest end. The tail cache moved to
  `apps/mobile/src/state/threadTailCache.ts` (re-exported from `threads.ts`), which keeps `threads.ts` under the
  1000-line ratchet.
- Wire schema unchanged. Removing the skills and commands repeated across workspace snapshots needs a contract
  change (current clients read a snapshot's own lists, and a missing snapshot makes the composer request a rescan),
  so it is left for a separate change.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/6d28f2ab` | idle CPU lane | this entry | see the pull request |

## Verification Proofs

Each new test failed on the baseline file and passes with the change (observed 2026-12-18):

- `packages/client-runtime/src/rpc/protocol.test.ts`: "hands inbound frames ... without forking fibers per frame"
  (baseline: frames forked per pull; 205 forks in the 200-frame variant), "runs one timer per socket" (baseline: 26
  timer sleeps in 60 s, now at most 13).
- `packages/client-runtime/src/state/serverConfigState.checkStamps.test.ts`: baseline published every re-check.
- `packages/client-runtime/src/goat2/providersConfig.test.ts`: "emits nothing for providers frames that only move
  check stamps" (baseline: the re-check was the next event).
- `packages/client-runtime/src/connection/penUpgrade.test.ts`: "a relay session that never goes idle backs its
  upgrade probes off" (baseline: 44 dials in 30 minutes, now at most 10).
- `packages/client-runtime/src/connection/supervisor.background.test.ts`: baseline redialed 12 times in 10
  background minutes, now none; a connected socket stays open.
- `apps/mobile/src/state/threads.test.ts`: "Home's subagent rows and thread lists read live shells for at most
  MAX_LIVE_MACHINES machines" (baseline: all 21 machines).
- `apps/web/src/providers/context.checkStamps.test.tsx`: baseline re-rendered on identical lists and on every
  re-check.
- `crates/goat2-host-ws/src/ws/feeds_status_providers_tests.rs` and `entries.rs` `live_catalog_restamp_tests`.

Gate results are listed in the pull request.

Review round 1 (2026-12-18): REQUEST CHANGES with 1 P1, 6 P2 and 1 P3, all addressed above with tests that fail on
the reviewed head where the behavior was observable.

Review round 2 (2026-12-18): the reader P1 is fixed; a new P1 in `providersConfig.ts`: a filter ahead of the
conversion compared a whole burst of frames with the frame before it and dropped a revert that followed a change. The
comparison, conversion and remembered frame are now one sequential step per frame; regression test "applies every
frame of a burst in order". No third round (repository rule: at most two). Open P2 from round 2 is listed below.

## Open Gaps

1. Measure the idle CPU on the same 21-machine phone with this change (owner device run).
2. A wire option to stop repeating identical skills and commands across workspace snapshots (contract change).
3. `wire.ts` counts a subscription waiting for its first frame as a pending reply; the upgrade back-off bounds the
   cost, but the counting itself is unchanged.
4. The host no longer sends lists that only moved `probe.checkedAt`, so a passive "checked N ago" label on the
   desktop shows the last list sent until a real change or an explicit refresh.
5. P2 (review round 2): `apps/mobile/src/features/agent-awareness/mobileNotificationDismissRuntime.ts` reads the
   steady thread shells and combines them with live shell status, so for a machine outside the live window it reads
   cached rows next to a live status. It needs its own live source like the decision inbox; that file is outside this
   change.
