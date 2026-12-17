# Mobile 20+ Machine 10x Performance & Battery Drain Overhaul (Wave 1) · 17 December 2026

- **Base:** `origin/goat2` @ `e75a058c83d`
- **Scope:** Wave 1 vertical slice across `crates/goat2-client-core`, `crates/goat2-mobile-transport`, `crates/goat2-client-ffi` (internal private call sites, zero UniFFI ABI change), `pen/mobile`, `packages/goat2-client`, `packages/client-runtime`, and `apps/mobile/src`.

## Problem Statement

Connecting 20–30+ machines (including headless remote Cloud Compute VMs over relay/tailnet paths with zero LAN reachability) caused severe UI stutter and heavy mobile battery drain even with `MAX_ACTIVE_MOBILE_SOCKETS = 2` and one-hop demand enabled.

## Root Causes Verified at `e75a058c83d`

1. **Demand-gating bypass & idle broadcast storm (`packages/client-runtime/src/connection/`):** `hubProxyDiscovery.ts` mounted watchers on every enabled Pen/SSH/HubProxy entry; `registry.ts` (`installEntryLocked`) created supervisors outside the demand set; `setActiveDemand` re-signaled already-disconnected supervisors; and `supervisor.ts` (`clearLease`) unconditionally published `SubscriptionRef` updates for `session` and `prepared` even when already `Option.none()`, while `Wakeup` signals woke idle supervisors.
2. **Watchdog & keepalive wakeup storms (`goat2/session.ts`, `connectedLease.ts`, `platform.ts`, `pen/client.rs`, `pen/mobile/`):**
   - `makeGoat2RpcSession` omitted `pingInterval`, leaving `connectedLease.ts` ticking every **3.5 s** (17.1 wakeups/min/socket instead of 1.9/min on mobile's 45 s cadence) and risking spurious dead-socket probes on slow remote commands.
   - `FOREGROUND_WAKE_WATCH_INTERVAL_MS = 2_000` woke JS 30×/min for a 10 s jump detector.
   - `DirectAddrCache` capped at 32 nodes (`pathrace.rs`, `direct_addrs.go`), triggering LRU eviction above 32 machines; relay-only cloud wins lacked a refresh cooldown and re-dialed a throwaway `RelayWinnerCache` `addrs` session every 30 s; `resolve_magicdns_quad100` dropped valid IPv4 answers when IPv6 timed out; Android rebuilt `rustls::ClientConfig` per dial; and outer 30 s pings were unaligned across sockets.
   - Go `AccountRoomSub` re-sorted, JSON-marshaled, and emitted the full N-node roster per replay frame (`O(N²)`) and tore down/reconnected infinitely at `>= 64` snapshots.
3. **O(N)/O(N²)/O(T²) fleet, shell, and atom cascades (`packages/goat2-client`, `packages/client-runtime`):**
   - `applyFleetSummaryFrame` (`fleet.ts`) re-sorted and re-projected all N machines per 1-machine `fleet_delta` (2,500 fresh allocations / 0% reuse over 100 deltas at N=25).
   - Brief iOS `inactive` peeks (Control Center / Face ID) called `setMobileFleetHidden(true)`, emitting 2 × M `set_machine_interest` commands per peek (90 commands across 3 bounces at N=25).
   - `takeCards` called `dirtyLauncherChange` inside the per-card loop (`O(B × T)`); `shellReducer.ts` used slow `Schema.toEquivalence`; `markedUnreadCompletionAt` value churn defeated `STREAMING_SHELL_IGNORED_KEYS`; `childThreadInputsAtomFamily` built an `O(V × T)` map per mounted row; `decisionInbox.ts` scanned `connected.includes` in `O(T × N)` without memoizing `connectedAtom`; and `state/fleet.ts` did an `O(N²)` `environments.find` scan.
4. **Always-mounted mobile coordinators & synchronous SQLite thrashing (`apps/mobile/src/`):**
   - `penLiveActivityBridge.ts` checked `requiresImmediateLiveActivityFlush` without transition tracking, so any recently completed/failed thread stayed in the top 4 for 10 minutes and bypassed the 2 s / Low Power Mode coalesce window on every tick (40 sync native ActivityKit reads + 20 updates in 10 s).
   - `mobileNotificationDismissRuntime.ts` mounted 2N redundant per-env feed/shell watchers and ran uncoalesced `syncAuthoritativeNow()` + native `getPresentedNotificationsAsync()` per burst; `notificationNavigation.ts` tore down handlers and broadcast `sendPresence` to all N connected machines on every route change.
   - `mobileCloudSession.ts` re-emitted on `lastSeenMs`-only presence ticks, paused the Account Room on brief `inactive`, and allocated `new TextEncoder()` per character in `splitUtf8`.
   - `hot-shell-store.ts` lacked an L0 read cache and `flushBatchSync` (causing 25 autocommit `runSync` statements + 50 warm SQLite SELECTs); `runtime.ts` double-serialized <= 256 cards and looped on `over-cap`.
   - `composer-attachment-uploads.ts` lacked an empty short-circuit; `permissionUpdateNotice.ts` lacked array equality; `state/fleet.ts` subscribed to raw `threadShellsAtom` instead of `quietThreadShellsAtom`.

## Wave 1 Changes

- **Rust (`crates/goat2-client-core`, `crates/goat2-mobile-transport`, `crates/goat2-client-ffi`):**
  - Added isolated core building blocks `CoalescedFrameBatcher` (`src/batcher.rs`, per-`(socket_id, generation)` bounded FIFO batching with immediate control-frame barrier flush) and `FleetDeltaProjector` (`src/fleet_projector.rs`, keyed dirty-bitmask delta projector suppressing no-op deltas) with 25-machine and 1,000-frame tests (`tests/mobile_20_machines_perf.rs`); native/FFI wiring lands in Wave 2.
  - Raised `DirectAddrCache` `CACHE_NODES` `32 → 256` (`pathrace.rs`); preserved valid IPv4 answers in `resolve_magicdns_quad100` while still poisoning on non-tailnet records even after class-mismatch records; passed a detached read-only `RelayWinnerCache::snapshot()` into `fetch_direct_answer` via internal FFI call sites (`pen_transport_ffi.rs`, `pen_direct_hints_ffi.rs`, zero ABI change); cached Android `rustls::ClientConfig` via `OnceLock`; aligned outer `"ping"` intervals onto one shared monotonic grid with `MissedTickBehavior::Skip` (relay idle timeout resets only on text `"ping"`, so per-link pings are preserved and aligned).
- **Go (`pen/mobile/` — minimal bug fixes aligned with Go→Rust Phase 1 consolidation):**
  - Raised in-memory `directCacheMaxNodes` `32 → 256` while capping durable v1 JSON persistence at the 32 newest entries (`directCachePersistMaxNodes = 32`) for clean rollback safety, added relay-win empty-answer cooldown backoff, and dropped stale raced candidates before the cooling check (`direct_addrs.go`, `direct_addrs_share.go`).
  - Raised `accountRoomMaxEarlyFrames` `64 → 256`, cached `cipher.AEAD` per key, and coalesced `earlyFrames` replay into a single `snapshotJSONLocked()` + `emitPresence` call (`account_room.go`).
- **Shared TS (`packages/goat2-client`, `packages/client-runtime`):**
  - Incremental structural-sharing `FleetSummaryState` (`fleet.ts`).
  - Threaded `pingInterval` from `ConnectionDriver` into `makeGoat2RpcSession` (`driver.ts`, `goat2/session.ts`).
  - Fixed demand-gating and broadcast storms in `hubProxyDiscovery.ts`, `registry.ts`, and `supervisor.ts`.
  - Batched `dirtyLauncherChange` out of `takeCards` loop, skipped empty `cards_caught_up` map clones and zero-touch `inbox` flushes (`shellMethod.ts`, `shellLive.ts`); replaced `Schema.toEquivalence` with structural equality in `shellReducer.ts`; stabilized `markedUnreadCompletionAt` value churn while preserving set↔unset transitions and hoisted `subagentChildrenByParentAtom` (`threadShell.ts`); memoized `connectedAtom` and used `Set` in `decisionInbox.ts`; replaced `O(N²)` `.find()` with `Map` in `state/fleet.ts`.
- **Mobile (`apps/mobile/src/`):**
  - Raised `FOREGROUND_WAKE_WATCH_INTERVAL_MS` `2_000 → 5_000`; gated `setMobileFleetHidden` to `background`/`active` (`platform.ts`); transition-only immediate flush + cached handle + consistent `lastSubmittedUrgentKey` updates on every submission in `penLiveActivityBridge.ts`; synchronous in-flight scan invalidation + 250 ms coalesced authoritative sync + connected-only feed/shell readiness atom in `mobileNotificationDismissRuntime.ts` / `notificationDismissSync.ts`; decoupled static lifecycle effect, settled-only per-env presence diffing, and reconnect/voice presence resync in `notificationNavigation.ts`; diffed presence + `background`-only Account Room pause + zero-alloc UTF-8 sizing in `mobileCloudSession.ts`; empty short-circuit in `composer-attachment-uploads.ts`; memoized `permissionUpdateNotice.ts`; `quietThreadShellsAtom` in `state/fleet.ts`; byte-bounded/epoch-fenced L0 KV read cache + single-statement `flushBatchSync` forwarded through `defaultHotShellKvStore` and `createCoalescedHotShellKvStore` in `hot-shell-store.ts` / `cursor-persistence.ts`; `<= 100` cold-index fast path + cooldown-bounded `over-cap` latch in `connection/runtime.ts`.

## Measured Before vs After (N = 25 Mixed Remote Machines)

### Wired Wave 1 Production Paths

| Metric | Before (`e75a058c83d`) | After (Wave 1) | Improvement |
|---|---:|---:|---:|
| Fleet delta fresh objects (100 deltas × 25 machines) | 2,500 (0% reused) | **100** (96% reused) | **25×** |
| Brief `inactive` bounces × 3 (`set_machine_interest` RPCs) | 90 | **0** | **100% eliminated** |
| Unanswered-request watchdog cadence (mobile 45 s) | 17.1/min (3.5 s) | **1.9/min** (31.5 s) | **9×** |
| Foreground wake-watch timer cadence | 30/min (2 s) | **12/min** (5 s) | **2.5×** |
| Live Activity native reads / updates (20 ticks / 10 s w/ completed row) | 40 reads / 20 updates | **5 reads / 5 updates** | **8× reads / 4× updates** |
| Production `defaultHotShellKvStore` sync flush (25 dirty keys) & warm reads (50 reads) | 25 `runSync` / 50 SELECTs | **1 `runSync` / 0 SELECTs** | **25× writes / 100% cache hit** |
| Go `AccountRoomSub` replay (30 / 100 / 256 early frames) | 30 emits (465 records) / loop @ 64 | **1 emit** / stable @ 256 | **30×–256×** |

### Isolated Rust Core Components (Wired to Native/FFI in Wave 2)

| Component Benchmark | Unbatched / Unprojected Baseline | Wave 1 Core Component | Improvement |
|---|---:|---:|---:|
| Rust `CoalescedFrameBatcher` (1,000 streaming frames) | 1,000 callbacks | **16 batches** | **62.5×** |
| Rust `FleetDeltaProjector` (25 machines, 100 deltas + 50 no-ops) | 2,500 projections | **100 dirty / 0 no-op** | **25×** |

## Verification & Open Gaps

- Verified fresh on final local head: `cargo test --locked -p goat2-client-core -p goat2-mobile-transport`, `cargo test --locked -p goat2-client-ffi --test raw_ingress --test pen_transport_ffi`, `(cd pen && go test ./mobile/...)`, `@goat2/client` (`src/fleet.test.ts`), `@goat2/client-runtime` targeted suite, `apps/mobile` targeted + `mobile-20-machines-bench.test.ts` + `fleet-perf.test.tsx` + `mobileNotificationDismissRuntime.test.ts` + `hermesRuntimeSafety.test.ts` + `reactCompilerCoverage.test.ts` (2,118/2,118), `typecheck` across `@goat2/client`, `@goat2/client-runtime`, `@goat/mobile`, `oxlint` (0 warnings / 0 errors), `pnpm check:ratchets`, `scripts/check-discipline.ts`.
- Independent review: Dual independent review passed with **0 P0 / 0 P1** across both reviewers (`8d6092e85d5` and `a01ce8bc2b3` after fixing all Round 1/2 P1s and P2s: synchronous `authoritativeDirty` invalidation across reconciliation/WS/silent-push sweeps, `statusAtom` tuple memoization, durable v1 32-node rollback cap with 256-node RAM cap, `defaultHotShellKvStore.flushBatchSync` forwarding + byte/epoch/monotonic-version L0 cache fencing, `LiveActivity` `lastSubmittedUrgentKey` consistency, presence `A->B->A` / reconnect resync, and `fitsLegacy` over-cap latch clear).
- `NOT RUN:` physical iOS/Android device energy/MetricKit profiling, Android cross-compile (`OnceLock` `rustls::ClientConfig` path), iOS/Android Release Hermes simulator boot/screenshot (local commit only; not pushed or opened as a PR; required before any `apps/mobile` PR opens), full 1,100-file mobile test suite, and Wave 2 UniFFI/native bridge activation (sequenced with Go→Rust Phase 1 consolidation).

---

## Wave 2: Sync UniFFI Batching, Fleet Filtering & Native Pipeline Wiring (`goat2_mobile_perf_wave2`)

- **Stacked Base:** Wave 1 Draft PR `#6232` (`c27f8077976` on `origin/goat2` `55386c18590`).
- **Conflict Isolation:** Zero edits to `pen_transport_ffi.rs`, `pen_direct_hints_ffi.rs`, or `GoatPenTransportBridge.ensureManager()` to stay cleanly composable with concurrent Go→Rust Phase 1 (`#6227`).

### Wave 2 Changes
- **Rust Core (`crates/goat2-client-core`):**
  - Added zero-allocation `extract_frame_type`, idle-first 0 ms fast path (`CoalescedFrameBatcher::with_idle_fast_path`), `push_raw` (unknown/malformed JSON fail-safe as barriers), `next_deadline_ms`, `finish_socket`, and `flush_all` (`batcher.rs`).
  - Added `metadata_hash` canonical digest support, `FleetProjectorStats`, `apply_delta_frame`, `machine_count`, and `reset` (`fleet_projector.rs`).
- **Sync UniFFI 0.33 (`crates/goat2-client-ffi`):**
  - Added `batcher_ffi.rs` (`FrameBatcherHandle`, `default_frame_batcher_config`, `FfiFrameBatch`, `FfiBatcherConfig`, `FfiBatcherStats` — 8 methods / 32 exported staticlib symbols, strictly synchronous).
  - Added `fleet_ffi.rs` (`FleetProjectorHandle`, `FfiFleetApplyOutcome`, `FfiFleetProjectorStats` — 3 methods / 12 exported staticlib symbols, strictly synchronous, canonical non-mutating FNV-1a digest over all fields except `lastSeenAt`/`readings`, bounded at `MAX_TRACKED_FLEET_MACHINES = 1024`, resetting local state on oversized/malformed bypass so later restores are never suppressed).
  - Added `tests/wave2_perf_ffi.rs` (13 FFI tests covering 1,000-frame burst batching, barrier FIFO, oversized/malformed bypass reset, escaped `"type"`, and 1,024-machine fail-open bound).
- **Native iOS & Android (`apps/mobile/modules/goat-pen-rs`):**
  - Added `GoatPenFramePipeline.swift` / `.kt` (per-`(socketId, generation)` `FleetProjectorHandle` + Rust `FrameBatcherHandle` + single coalesced deadline timer with Kotlin token fencing + iOS `NativeSuspension` background flush that never re-arms timers while backgrounded and stays quiescent).
  - Wired `GoatPenTransportBridge.swift` / `.kt` to emit batched `"onPenSocketMessages"` events, flush buffered text via `flushSocket` before `"onPenSocketBinary"` and via `finishSocket` strictly before `"onPenSocketClose"`, shut down `PenTransportManager` BEFORE `pipeline.destroy()` so terminal close callbacks run safely, and report batcher/fleet counters inside existing `penTransportStats` (zero unwired Expo methods).
  - Extended `scripts/generate-bindings.sh --check` with staticlib export assertions and Swift 6 `ios/tests/Wave2Smoke.swift` executed against compiled `libgoat2_client_ffi.dylib`.
- **Mobile TypeScript (`apps/mobile/src/connection/`):**
  - Wired `"onPenSocketMessages"` batch delivery in `penTransportBridge.ts` (preserving backwards-compatible `"onPenSocketMessage"`, generation fencing, FIFO order, and mid-batch early-buffer overflow handling) + 8/8 tests in `penTransportBridge.test.ts`.

### Wave 2 Verified Measurements (Synthetic Stress Proofs on Compiled Rust + Swift 6 Smoke + TS Bridge)
- **Synthetic 1,000-frame same-window burst (native→JS bridge crossings):** 1,000 `onPenSocketMessage` events → **16–17 `onPenSocketMessages` batches** (**58×–62.5× fewer bridge events**, with **0 ms** idle fast-path latency on single frames spaced ≥ 8 ms apart).
- **Synthetic 25-machine redundant `fleet_delta` chatter (50 `lastSeenAt`-only deltas; defense-in-depth for older hosts/replays — current `goat2-host-ws` `summary_eq_for_delta` already omits `lastSeenAt`):** 50 deliveries → **0** (**50/50 suppressed in Rust before crossing bridge**).
- **Synthetic 25-machine partial `fleet_delta` (2 dirty / 23 unchanged):** 25 entries → **2 entries** in `filtered_json` (**12.5× smaller JSON payload**).
- **Background suspension quiesce (`NativeSuspension`):** `didEnterBackground` drains pending batches, cancels the deadline timer, refuses timer re-arming while backgrounded, and reports `isQuiescent == true` (no file handles or locks).
- **Verification:** `cargo test --locked -p goat2-client-core` (112/0), `cargo test --locked -p goat2-client-ffi --test wave2_perf_ffi --test raw_ingress --test pen_transport_ffi` (44/0), `generate-bindings.sh --check` (deterministic bindings, 3× Apple dep checks, staticlib exports 32 batcher + 12 fleet symbols, Swift 6 `Wave2Smoke.swift` PASS, zero `async`/`suspend fun`), mobile `typecheck`, `penTransportBridge.test.ts` (8/8), `mobile-20-machines-bench.test.ts`, `fleet-perf.test.tsx`, `hermesRuntimeSafety.test.ts`, `oxlint` (0/0), `pnpm check:ratchets`, `check-discipline.ts` (0 findings).
- **`NOT RUN:`** Kotlin/Gradle Android compile (no `kotlinc`/Android SDK in this local pass — Kotlin verified against generated `goat_client_core.kt`, must compile on CI `ci:mobile` before Ready), Xcode iOS app build / Release Hermes simulator screenshot (handled by dedicated Sim QA queue), physical device energy profiling.
