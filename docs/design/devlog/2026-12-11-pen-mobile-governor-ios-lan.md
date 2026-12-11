# Pen mobile governor, wakeup storm, upgrade probe and iOS LAN discovery

## Goal

Companion Pen hardening PR #2 (TS and Swift only; Go under `pen/` and `apps/mobile/modules/goat-pen/go/` and Rust
under `crates/` belong to other lanes). A phone with several paired machines wakes its connections once per app or
network event, a Wi-Fi switch sends one `network-changed` after the relay winners are forgotten, a Pen session that
landed on a relay moves to a direct path when one becomes reachable, iOS LAN discovery survives network switches and
says when Local Network access is denied, and Settings › machine › Direct connection names why no direct path exists.

## Baseline & Audit Evidence

Baseline `df1717c909` (2026-12-11). Findings from reading code at that commit:

- `apps/mobile/src/connection/platform.ts`: `layerConnectivity` and `layerWakeups` were cold `Stream.callback`s.
  Each supervisor and the registry subscribe both (`packages/v1/client-runtime/src/connection/supervisor.ts`
  `connectivity.changes` / `wakeups.changes`, `registry.ts` `connectivity.changes`), so app-state, expo-network and
  native path listeners, tunnel eviction and the direct re-race ran once per subscriber. Observed in a RED test: 8
  app-state listeners for 3 machines plus the registry, where 2 are needed.
- Same file: a connection type change called `networkChanged()` at once (before any `forgetRelayWinners`), and
  `startMobileDirectReRace` sent `network-changed` again after its 1.5 s debounce (RED test: `["network-changed"]`
  before the forget).
- `packages/v1/client-runtime/src/connection/connectedLease.ts`: no better-route check for Pen targets, Pen routes
  rank as `public` (`routes.ts` `connectionRouteKind`), and a resume race keeps any socket that answers within 150 ms,
  so a session on a relay stayed there.
- `apps/mobile/src/connection/penRelays.ts`: saved relays are `wss://` origins (`normalizeRelayOrigin`); Go's list is
  `https://` (`pen/internal/relays`) and `pen/mobile/direct_addrs.go` `DialRelays` dedupes the node's https hints
  with the saved list as plain text, so each relay was dialed in both spellings.
- `apps/mobile/modules/goat-pen/index.ts` `closeSocket`: messages queued for a socket the app closed before
  listening (a race loser, a pairing probe) and its close event stayed in `pendingMessages` / `pendingCloses`.
- `apps/mobile/modules/goat-pen/ios/PenLANDiscovery.swift`: `.waiting` ended a resolution at once, addresses and the
  browser survived network switches, resolution forced IPv4, and a denied Local Network prompt was indistinguishable
  from "nothing found".

## Decisions

- Shared streams: both layers are `Layer.effect` over `Stream.share(..., { capacity: "unbounded" })`: listeners start
  with the first subscriber and stop after the last (lead, 2026-12-11).
- One network-change path: a type change calls the re-race's new `urgent()`; `createDirectReRace.observe` takes
  `urgent` (runs at once, folds the armed debounce, skips the budget). Every run forgets relay winners (bounded 3 s)
  before `network-changed` (lead).
- Relay spelling: `dialPenRelays` hands Go the compiled list's spelling at dial time; saved targets keep `wss://`
  origins so pairing storage and comparisons do not change (lead).
- Upgrade probe (`connectedLease.ts` `PEN_UPGRADE_*`): only for a Pen lease whose socket reports `relay`; schedule
  30 s then 300 s, then stop until a reset; a network change or a new LAN candidate probes after 2 s; a foreground
  return restarts the schedule; delays jittered ±20 %; one probe at a time, stopped before a resume race; adopted only
  when the new session is ready (authenticated) and reports `direct`. A direct Pen lease counts as `lan` for probe
  timeouts. The mobile upgrade dial forgets the node's relay winner first, is refused while the app is in the
  background, and a failed upgrade dial leaves the node's reconnect backoff alone (lead).
- Fallback-relay detection is not in this PR: native `socketPath` reports only `direct` / `relay`, not which relay;
  telling the primary relay from a fallback needs a Go change owned by PR #5180. The probe treats any relay session as
  upgradable, which covers the fallback case (lead).
- Battery (notes relayed from the mbp-hub agent thread, 2026-12-11): LAN browsing runs in 15 s windows opened by a
  dial, a foreground return or a path change, and pauses on `didEnterBackground`; upgrade probes are jittered and never
  dial in the background. Second note: a wifi/cellular network event while the app is in the background no longer
  reaches the account rooms (`pen/mobile/account_room.go` `UpdateNetworkState` unpauses on any state but offline and
  background); offline still does. Both accepted as in scope after reading the code.
- Independent review (Codex gpt-6.1-terra, high, 2026-12-11) on `205bc5d840`: 0 P0/P1, three P2s fixed forward in
  `746bad93b3`: browse again after a path change once the window ended (not while paused), a
  ready browser clears a stale "denied", a candidate during an upgrade probes again after 2 s.
- iOS discovery: resolution tries any family first and retries once over IPv4 when the reached address is one Go would
  not dial (link-local, zoned or global IPv6; IPv4 link-local); `.waiting` waits out the 3 s timeout unless it is
  `.dns(-65570)` (PolicyDenied, reported as permission denied); `-65555` (NoAuth) is not treated as the permission.
- Diagnostics: `zeroDirectCause` returns `lan_mode_off`, `permission_denied`, `timeout` or `mdns_not_found` from the
  host's direct mode and `lanDiscoveryStatus`; the view shows the message, the code, the active path and the relay hosts.
  Android has no `lanDiscoveryStatus` yet, so only `lan_mode_off` shows there.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| this lane's GOAT worktree branch | Companion PR #2 lead (macbookair) | TS + Swift as above | commits `3bb7c6c911`..`a1ac9a299a` plus this entry (2026-12-11) |

## Verification Proofs

Observed on this branch (2026-12-11), before and after each fix:

- RED then GREEN: `apps/mobile/src/connection/platform.test.ts` (shared listeners, one network-changed after forget),
  `packages/goat2-client/src/directReRace.test.ts` (urgent observe), `apps/mobile/src/connection/penRelays.test.ts`
  (dial spelling), `apps/mobile/modules/goat-pen/index.test.ts` (app-closed queues), `packages/v1/client-runtime/src/
  connection/penUpgrade.test.ts` (upgrade, backoff, candidate, race interplay, LAN timeout, jitter),
  `apps/mobile/src/connection/penSocket.path.test.ts` (path read, direct-first dial, background refusal, backoff),
  `apps/mobile/modules/goat-pen/tests/swift/main.swift` (PolicyDenied, usable addresses, status, debounced event,
  path change, bounded window, pause; run with `tests/swift/run.sh` and the macOS 26.5 SDK),
  `apps/mobile/src/connection/zeroDirectCause.test.ts`, `apps/mobile/src/features/settings/DirectConnectionView.test.tsx`.
- Final head `881de51095` (origin/goat2 merged in): `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0;
  `pnpm check:parity` 0 findings; `pnpm check:i18n` 0 missing keys, 0 problems; `node scripts/check-discipline.ts`
  0 findings; `packages/goat2-client` 199 files / 1935 tests passed; `packages/v1/client-runtime` 442 files / 4887
  tests passed; `apps/mobile` connection, modules, settings and i18n suites 99 files, 883 passed with the two
  failures below; Swift `tests/swift/run.sh` ok.
- Full `apps/mobile` `pnpm test` (before the merge): 923 of 926 files passed. Failing, in files this branch does not
  touch and failing the same on the merged goat2 tip: `src/lib/threadActivity.test.ts` (image_gen `mediaGen` field)
  and `src/features/threads/thread-settings-sheet-state.test.ts` (`expo` mock lacks `Platform` for `expo-clipboard`).
  `src/hermesRuntimeSafety.test.ts` timed out under full-suite load and passes alone.

NOT RUN: Xcode / iOS Simulator build of `GoatPenModule.swift` (this machine has Command Line Tools only, no iOS SDK);
iOS Simulator screenshot of the Direct connection screen; Android build (no Kotlin change); device test of the
upgrade probe on a real LAN switch.

## Open Gaps

1. P2: primary-versus-fallback relay is not visible to JS; needs `socketPath` (or a sibling) to name the relay in Go
   (PR #5180's area). Next: ask that lane for a relay name in the path answer.
2. P2: Android has no LAN discovery status or candidate event; the diagnostics there stop at `lan_mode_off`.
3. P3: iOS Simulator screenshot and a Release Hermes boot for the PR Evidence check, by the coordinator on a Mac with
   Xcode.
