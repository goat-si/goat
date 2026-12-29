# Desktop/Web Electron P0/P1/P2 Performance Fixes

## Goal
Eliminate the five live-measured performance regressions observed on `goat2-v0.1.2-nightly.20261229.1` (`1ae79a83d9e`):
1. **P0**: 1.096 GB/79m WebSocket storm (416 KB/s) from full `subscribe_fleet` churn at 100 ms pace, loopback pure-TS `client_ws.zstd/1` compression/decompression overhead, and reference-inequality re-renders in `RailAccountMenu` and `hostLoad`.
2. **P1**: Idle memory reclaim starvation on multi-machine fleets (prior session reached 2.96 GiB with 0 full reclaims in 79m) caused by fleet-wide `busy` tracking and unbounded hidden+busy deferral.
3. **P1**: Dual 3s blind HTTP polls permanently mounted at app root (`phoneAccountAdmitsStore` + `phoneSignKeyBindsStore`, ~3,300+ empty GETs/79m).
4. **P1**: GPU `CVDisplayLink` thrash (11/10s) and `rAF` waste when the document is hidden or no subscribed slice changed, plus broad `client.subscribe` listeners that only watch connection state.
5. **P2**: Orphaned macOS `chrome_crashpad_handler` daemons surviving auto-update without a startup version sweep.

## Baseline & Audit Evidence
- Baseline branch/SHA: `origin/goat2` @ `52ab93e2ca1a681db721e3935e989062940937d4` (date: 2026-12-29).
- Reported live measurements (from lane packet, `1ae79a83d9e`): 1.096 GB/79m WS traffic (416 KB/s), 2.96 GiB Electron RSS with 0 full reclaims, 3,300+ empty GETs/79m, 11/10s `CVDisplayLink` wakes, orphaned `chrome_crashpad_handler` after auto-update.
- Code audit (observed directly):
  - `crates/goat2-host-ws/src/ws/feeds_fleet.rs`: `subscribe_fleet_summary` had 0 web consumers; full `subscribe_fleet` used `policy.pace().await` (100 ms from `set_push`).
  - `apps/web/src/host/transport.ts`: offered `client_ws.zstd/1` unconditionally even on `127.0.0.1` / `localhost` / `[::1]`.
  - `apps/web/src/RailAccountMenu.tsx` & `apps/web/src/hostLoad.ts`: notified listeners on every fleet frame without structural equality guards.
  - `apps/web/src/host/desktopIdleReclaim.ts` & `apps/web/src/app/workspaceParts.tsx`: set `busy` via `hasRunningThread(cards)` across all fleet machines; `apps/desktop/src/window/idleMemoryReclaim.ts` deferred full GC indefinitely while `hidden && busy`.
  - `apps/web/src/onboarding/{deferredAccountJoinDock.tsx,phoneAccountAdmitsStore.ts,phoneSignKeyBindsStore.ts}`: permanently mounted 3s `visibleInterval` HTTP polls.
  - `packages/goat2-client/src/hostClient/snapshot.ts`: called `requestAnimationFrame` even while `documentHidden()` was true or when no subscribed slice changed; 12+ connection-only listeners subscribed via broad `client.subscribe`.
  - `apps/desktop/src/mainQuit.ts` & `apps/desktop/src/main.ts`: quit-time crashpad cleanup ran after `installOnQuit()` with no startup stale-version sweep.

## Decisions
1. **Fleet WS Storm & Loopback Zstd**:
   - Added `FleetSummaryFeedController` (`packages/goat2-client/src/fleetSummaryFeed.ts`) and `HostClient.watchFleetSummary()` subscribing to `subscribe_fleet_summary` (`fleet_summary`/`fleet_delta`), with clean fallback to `subscribe_fleet` for older hosts refusing `subscribe_fleet_summary`.
   - Routed shell summary consumers (`sidebarStatusCounts.ts`, `sidebarLiveHeads.ts`, `RailAccountMenu.tsx`, `useThreadMux.tsx`, `fleetSnapshot.ts`, `browser/localMachineName.ts`, `artifacts/artifactMachines.ts`, `settings/settingsScope.tsx`) to `watchFleetSummary`.
   - Enforced `FULL_FLEET_MIN_PACE = 2s` on full `subscribe_fleet` in `crates/goat2-host-ws/src/ws/feeds_fleet.rs` when `set_push` is active, keeping `subscribe_fleet_summary` deltas fast.
   - Added `isLoopbackWsUrl()` in `apps/web/src/host/transport.ts` to skip `client_ws.zstd/1` (and avoid loading the lazy pure-TS zstd codec) on loopback URLs while preserving zstd on remote/Tailscale/relay links.
   - Added structural equality guards (`sameRailLocalMachine` in `RailAccountMenu.tsx`, `sameFleetLoadSnapshot` / shared single watcher in `hostLoad.ts`).
2. **Idle Memory Reclaim**:
   - Added `visibleReclaimThreadIds()` and `hasVisibleRunningThread()` in `apps/web/src/host/desktopIdleReclaim.ts` and wired `apps/web/src/app/workspaceParts.tsx` so `busy` tracks only the thread(s) currently open in this window.
   - Added bounded deferral ceilings (`maxDeferredHeapGrowthBytes = 128 MiB`, `maxDeferredHeapUsedBytes = 512 MiB`) to `decideReclaim()` in `apps/desktop/src/window/idleMemoryReclaim.ts`.
3. **Phone Account Admits & Sign-Key Binds WS Push**:
   - Extended `HostFrame::HostStatus` (`crates/goat2-contracts/src/account_join.rs`, `subscribe/host_frame_status.rs`) with LocalUiOnly optional fields (`phoneAccountAdmitsPush`, `phoneAccountAdmits`, `phoneSignKeyBindsPush`, `phoneSignKeyBinds`) and blessed generated TS/JSON schema artifacts.
   - Added `Phones::watch_sign_key_binds()` in `crates/goat2-host-mesh/src/phones.rs` and `PhoneAdmitsWatch` (Pen UDS `phone.account.watch`) in `crates/goat2-host-ws/src/ws/phone_admits_watch.rs`, wired into `feeds_status.rs` without touching `crates/goat2-host-core/src` (`+0L`).
   - Added `phoneAccountAdmitsStoreFor(client)` and `phoneSignKeyBindsStoreFor(client)` driven by `client.watchHostStatus`, eliminating permanent 3s HTTP polling when the host advertises WS push while keeping safe HTTP fallback for older hosts.
4. **GPU `CVDisplayLink` / `rAF` Waste & Narrow Subscribes**:
   - Updated `packages/goat2-client/src/hostClient/snapshot.ts` to skip `requestAnimationFrame` when `documentHidden()` (coalescing via `queueMicrotask`), when a `set()` patch changes no fields, or when no subscribed listener is interested in the changed slice (advancing diff baselines cleanly).
   - Narrowed connection-only `client.subscribe` listeners across 12+ web modules (`AppRoot`, `appearanceHostSync`, `generalSnoozePrefs`, `RailAccountMenu`, `hostLoad`, `fleetFeedStore`, `WorktreeTableSection`, `connection/catalog`, `composerSkillCatalogFeed`, `computerUseTargetsFeed`, `providerOrder`, `connectStatus`, `livePictureSource`) to `subscribeConnection`, and `FleetScreen` cards to `subscribeCards`.
5. **Crashpad Startup Sweep**:
   - Added `findStaleCrashpadPids()` and `sweepStaleMacCrashpadHandlers()` in `apps/desktop/src/mainQuit.ts` (strictly matching `chrome_crashpad_handler` + `--database=<dataDir>/crashes` + present `--annotation=_version != currentVersion`, failing closed if `_version` is absent) and scheduled it via `afterFirstPaint` in `apps/desktop/src/main.ts`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/0b1afd41` | C3 Perf Fix Lane | Desktop/Web Electron P0/P1/P2 perf fixes | Pending final commit (2026-12-29) |

## Verification Proofs
- `pnpm --filter @goat2/client typecheck` -> PASS (0 errors)
- `pnpm --filter @goat2/web typecheck` -> PASS (0 errors)
- `pnpm --filter @goat2/desktop typecheck` -> PASS (0 errors)
- `pnpm --filter @goat2/client exec vitest run src/fleetSummaryFeed.test.ts src/hostClient/cardPublishAndCache.test.ts src/hostClient/core.test.ts` -> PASS (3 files, 66 tests)
- `pnpm --filter @goat2/web exec vitest run src/fleet/localMachine.test.ts src/hostLoad.test.ts src/hostLoad.hook.test.ts src/RailAccountMenu.test.tsx src/sidebar/sidebarStatusCounts.test.tsx src/sidebar/sidebarLiveHeads.test.tsx src/threads/thread-mode/useThreadMux.test.tsx src/browser/localMachineName.test.ts src/host/transport.test.ts src/host/desktopIdleReclaim.test.ts src/onboarding/phoneStoresWsPush.test.ts src/onboarding/accountJoinDock.test.tsx src/settings/ActiveWebSessionsCard.test.tsx src/perf/idleWork.test.tsx` -> PASS (17 files, 164 tests)
- `node --test apps/desktop/src/window/idleMemoryReclaim.test.ts apps/desktop/src/mainQuit.test.ts` -> PASS (36 tests)
- `cargo test -p goat2-host-ws -j 2 --lib -- fleet_sends_the_latest_snapshot_once_per_window full_fleet_enforces_minimum_pace_when_push_window_is_100ms parses_valid_phone_account_admits phone_status_feed_hides_account_join_approvals subscribe_fleet_summary_30_machines_delta_removal_and_zero_churn_on_telemetry` -> PASS (5 tests)
- `cargo test -p goat2-contracts -j 2 --test generated --test dev_import --test pr_card_state` -> PASS (13 tests)
- `pnpm check:parity` -> PASS (0 findings)
- `pnpm check:ratchets` -> PASS (0 regressions, including `audit-unwired-seams`, `perf-guards`, `regex-linear`, `file-lines-over-1000`, `non-null-assertions`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (0 findings)
- `git diff --stat origin/goat2 HEAD -- crates/goat2-host-core/src` -> empty (`+0L`)
- Round 1 C-Gate Review fixes:
  - `apps/web/src/fleet/localMachine.ts`: reject bound remote peers (`enabled != null`) from `localCandidates` so offline/switched-off/unprobed remote peers sorting before `this_device` in `fleet_summary` are never misidentified as local.
  - `packages/goat2-client/src/fleetSummaryFeed.ts` & `hostClient/session.ts`: purge cached fleet summary snapshot on `onRefusal` / `retire()` and on subscription access-denial error codes (`permission_denied`, `unauthenticated`, `access_denied`, `forbidden`) per P1-01.5.
  - `apps/web/src/hostLoad.ts`: compare `directRoute` structurally via `sameJsonValue` instead of object identity.
- `NOT RUN:` Live macOS Electron RSS/WS byte telemetry re-measurement (Linux build host; covered by focused unit/integration regression tests).

## Open Gaps
- Live Electron RSS/WS byte telemetry re-measurement after landing in Nightly (`NOT RUN:` on Linux build host; verified via focused unit/integration regression tests).
