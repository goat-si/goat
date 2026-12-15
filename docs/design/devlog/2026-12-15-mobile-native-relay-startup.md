# First mobile Pen connection on iOS and Android

## Goal and scope

On 2026-12-15 the native startup lane removed one serial Expo queue wait on a snapshot hit before
the first authorized Rust or Go machine socket. The branch `goat2_native1215_boot` starts at
`b64506f7a36dc3e5165dfe8b71dc933d422a1bf6` (#6074). The implementation is at
`99bac7d5f528f0262a9a069462ddb857cf9b4ffe` with the Expo discovery test added at
`734e6d5724aa3ad18376015fb8db4af499e245ca`.

## Evidence at that pin

- Source inspection of `apps/mobile/src/connection/penSocket.ts:527-579` shows both backends
  await the same compiled list after key lookup and before filtering, crash accounting and open.
  `apps/mobile/src/connection/penTransportBridge.ts:454-463` forwards these relays into Rust.
  `apps/mobile/src/connection/penTransportSwitch.ts:87-93` still defaults to Go here. Exercise
  linked Rust explicitly for the requested Rust default and verify the effective backend.
- `apps/mobile/src/connection/penRelays.ts:22-53` caches the first lookup promise. Calling that JS
  function speculatively could cache a rejection. The [earlier dial study](2026-12-15-mobile-pen-first-hello.md)
  also identified queue contention with key reads. Keep the JS request demand-driven.
- `apps/mobile/modules/goat-pen/index.ts:568` currently calls the async native function at
  `apps/mobile/modules/goat-pen/ios/GoatPenModule.swift:261-263` or
  `apps/mobile/modules/goat-pen/android/src/main/java/expo/modules/goatpen/GoatPenModule.kt:284`.
  `pen/mobile/mobile.go:89` reads embedded build-channel data via `pen/internal/relays/relays.go:18-30`.
  Only three entries per channel means that overlapping runtime startup and avoiding the Expo
  queue are the potential gains. The Go direct-address cache alone would miss Rust sockets.
- Observed via `git show origin/dev` at `bd37d35b333b06b79ef3de8c69716730300e1510` that v1
  lazily cached a factory and registry in `apps/mobile/src/connection/pen-transport.ts:21-52`.
  `apps/mobile/modules/goat-pen-socket/src/relaySocketFactory.ts:117-125` connects on demand.
  Preserve that behavior and `packages/pen-protocol/src/client/pairing.ts:96-108` filtering.
  The native interface in `apps/mobile/modules/goat-pen-socket/src/GoatPenSocketModule.ts:43-53`
  has no equivalent preload to lift.

## Implementation and audit

Expo hooks schedule a worker once per process. On iOS a subscriber handles willFinish and
defers background launches to foreground. Android schedules work at activity listener
construction. The worker runs independently of JS, the module, network, stored settings and
secrets. It publishes only the immutable compiled list. The optional synchronous peek reads memory
only. A miss, older binary or failed speculation uses the authoritative asynchronous method on
the module's I/O worker. JS preserves its errors and fails closed on an empty list.

Network state, discovery, targets, Rust initialization and activation markers keep their existing
paths. The preload performs no dial, pairing, discovery, persistence or key lookup. No new settings.
Rollback can remove the hooks and peek while keeping the existing promise interface.

## Verification

- Observed `git rev-parse HEAD` matching #6074. Checked Expo source tarballs in memory against
  SHA-512 values in `pnpm-lock.yaml:4904-4909,5033-5034`. Expo 58.0.14 forwards willFinish in
  `ios/Expo/ExpoAppDelegate.swift:31-35`. Its Android `ReactActivityDelegateWrapper.kt:49-52,118-173`
  constructs listeners before app load and can call their onCreate after load. Autolinking 58.0.13
  `src/platforms/android/android.ts:102-129` discovers explicitly imported Package classes.
- Independent Neon plan audit passed after clarifying linkage errors, native test boundaries
  and linked Rust evidence. Both Android reads translate LinkageError to an exception. Failed
  speculation stays uncached and the demand path rejects. Empty builds still return an empty
  array to preserve the pairing error in `apps/mobile/src/connection/penPairing.ts:516`.
- Independent Terra code review passed on `99bac7d5f5` with no P0/P1. The P2 on Android package
  discovery led to a test using Expo's pinned resolver for both platforms at `734e6d5724`.
  Observed `expo-modules-autolinking resolve --platform android --json` and the Apple equivalent
  go from empty lists at the base to `expo.modules.goatpen.GoatPenStartupPackage` and
  `GoatPenStartupSubscriber`. This proves discovery, with actual native startup left to device traces.
- Observed RED on the base with the new `runtime.pen-startup.test.ts` and the unmodified wrapper.
  Seven tests failed. Both ready-list cases made one blocked async call. At `734e6d5724` both
  backends reached their mocked Expo open endpoints with zero async reads, one key lookup,
  the filtered relay and the original marker order. Cold misses still needed one async call.
  The integration tests cover Go pairing, unlinked transport, marker failure, rollback, missing
  key, authenticated refusal, cancellation and fresh LAN hints. Empty, disabled and offline
  launches made zero key or relay requests. Multiple targets opened only the stored entry host.
- Observed at `734e6d5724` with the opt-in fleet and Pen measurement cases enabled, 57 files,
  646 tests passed, zero skipped or failed. Expo dependencies reported missing source maps.
  `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `git diff --check b64506f7a36 HEAD`
  and `node scripts/check-discipline.ts b64506f7a36 HEAD` exited 0. `pnpm check:ratchets` passed
  at `99bac7d5f5` and `734e6d5724` (11,985 source files scanned).

```sh
PEN_MEASURE=1 GOAT2_FLEET_PERF=1 pnpm --filter @goat/mobile test --maxWorkers=4 \
  modules/goat-pen/ src/connection/ src/startupModuleGraph.test.ts \
  src/hermesRuntimeSafety.test.ts src/freezeGuard.test.ts src/dependency-graph.test.ts
```

### Measured scope

Observed JS dispatch in that run. The async fixture deliberately injected an 8 ms queue delay.
Each sample rebuilt the JS module state, seeded an in-memory switch, and timed the real socket
constructor to the mocked backend entry point. Alternating order, one warmup pair and 20 samples
per cell. These numbers isolate the skipped dependency and cannot estimate device launch gains.

| Endpoint | Async p50 / p95 (ms) | Hit p50 / p95 (ms) |
| --- | --- | --- |
| Rust penOpenSocket | 9.46 / 10.46 | 0.22 / 0.25 |
| Go openSocket | 9.30 / 10.86 | 0.15 / 0.18 |

Helper timings use a preloaded three-line fixture, 1,000 samples and an idle serial queue. They
exclude Go initialization, Expo conversion, Hermes and the network. The two hosts use different
runtimes and queue primitives.

| Helper | Peek p50 / p95 (ns) | Queued read p50 / p95 (ns) |
| --- | --- | --- |
| Swift on macOS, observed | 83 / 250 | 5,500 / 7,875 |
| Kotlin on JVM, reported | 90 / 130 | 4,860 / 11,059 |

- Observed `apps/mobile/modules/goat-pen/tests/swift/relay-startup.sh` exit 0. Swift parser
  accepted the production subscriber, helper and module. The runner compiles the helper alone.
- The JVM test worker reported Kotlin compiler 2.2.10 and JDK 21, JUnitCore 4.13.2
  `expo.modules.goatpen.PenRelayStartupTest` OK (3 tests). The measurement worker reported
  `System.nanoTime` around a peek and around single-thread executor submit plus Future.get.
  Verified SHA-256 of the helper and test against both workers' applicable inputs at `734e6d5724`.

## Parent verification

NOT RUN: Full mobile suite beyond the 57 files, native app builds, device traces, CI or PR.
The parent owns those checks. On both Release builds require linked Rust artifacts with
`GOAT_MOBILE_REQUIRE_PEN_RS=1` and confirm the actual open endpoint in each cold process.
Compare plain unpaired starts and matched paired Rust and Go launches. Check background launch,
offline to online, suspend and wake, network change, revocation and silent rollback separately.
Correlate `PenRelaySchedule`, `PenRelayLoad`, `PenRelayHit` or `PenRelayMiss` with the first real
socket open, authenticated session and first interaction. Check for contention between Android
JNI loading and app startup. Revisit if first dial does not improve or plain startup regresses.
