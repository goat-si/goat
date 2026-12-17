# Mobile Pen L1-E: the machine socket path without Go, the native shell's network signals, the Go-blocked diagnostic

Lane L1-E of the mobile Go to Rust Pen plan (Phase 1 close-out), on `origin/goat2` a14708785d26614a20146c7da49405a5317a1ccb
(after #6227 L1-A/B1/B2 and #6231 L1-C/L1-D). Class C4 (mobile transport, native bridge, new UniFFI export).

## Problem

On a launch whose machine sockets run on Rust, the app still called Go:

| Where | Go call |
|---|---|
| GoatPen OnCreate (Expo creates every module at app-context start, so every launch) | `SetDirectAddrOwner`; LAN discovery and the path monitor also lived there |
| GoatPenStartupSubscriber / GoatPenStartupPackage | `MobileAllowedRelays` preload on every foreground launch |
| `penRelays.ts` `loadPenRelays` | GoatPen `allowedRelays` for every dial, Rust included |
| `penSocket.ts` open | `import("@goat/mobile-pen-native")` and GoatPen `lanCandidates` on the Rust path |
| `penTransportBridge.ts` `resolveRustPenAdapter` | loaded goat-pen only to read the JS socket-cap flag |
| `platform.ts` roaming and resume | Go `forgetRelayWinners`, `localTailnet`, path listener and summary, account-room sync; `penHttpTunnel.ts` tunnel eviction |
| `penPairingPlatform.ts` | the pairing controller loaded GoatPen eagerly; `noteMachineSession` after every `phone_hello` built one |
| Android background marks | emitted by `GoatPenModule` |

Failing first (guard and test written before any production change, on a14708785d): the Go-blocked harness build never
connected (`phase: backoff`) and refused `addNetworkPathListener`, `localTailnet`, `networkPathSummary` on iOS and Android.

## Change

- **Go-free shell** (goat-native-controls): `PenShell` (one LAN discovery, one path monitor, Android's one
  `BackgroundQuiesce` scheduler per process; module teardown only removes that module's listener tokens),
  `PenTailnet` (getifaddrs / NetworkInterface, same prefixes as `pen/mobile/magicnames.go`, IPv4-mapped unmapped),
  `PenGoUse` (process record of Go entries; transport use = a Go dial or the media proxy) and the Expo module
  `GoatPenShell` with its own event names (`onPenShellNetworkPath`, `onPenShellLanCandidate`,
  `onPenShellBackgroundQuiesce`): iOS `sendEvent` reaches every module declaring a name. `PenLANDiscovery` /
  `PenNetworkPath` (iOS) and `PenLanDiscovery` / `LanDiscoveryCore` / `PenNetworkPath` (Android, with their JVM tests)
  moved there with `git mv`. The pod pins Swift 5.9 like GoatPenNative did.
- **GoatPen**: no Go call at creation. The hint owner is installed once, right before the first Go hint use (each
  dial's node, the three forget/clear exports); Android requires an application context for it. Every Go dial and the
  media proxy record transport use. Its LAN/path/tailnet functions and legacy events delegate to the shell for older JS;
  `localTailnet` no longer calls Go.
- **Relay list (N2)**: `goat2-client-ffi` `pen_compiled_relays(channel)` and GoatPenRs `penCompiledRelays`. A Rust
  machine dial takes the list from the adapter it dials with; other callers (pairing, HTTP, QR) use the launch's
  provider: Rust only when the launch claimed the Rust hint store (#6227), Go otherwise. The Rust parser now matches
  Go's `relays.Parse` (a comment runs from the first `#`). The prebuild writes the goat-pen-rs link decision into
  Info.plist (`GoatPenRsLinked`) and the Android manifest (`si.goat.pen.rs_linked`); the Go startup preload runs only
  without the Rust library (Android reads the flag on its worker thread).
- **JS**: `penShell.ts` (falls back to GoatPen on a native build without the shell); `penSocket.ts` Rust path never
  loads GoatPen; the socket-cap state moved to `modules/goat-pen/socketCap.ts`; the pairing controller gets a lazy Go
  bridge; Go relay-winner forgets and tunnel eviction run only when `goTransportUsed()` (native, survives a JS reload);
  account-room sync only when the JS runtime loaded GoatPen (rooms are its JS state).
- **Go-blocked diagnostic**: `EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED=1` (refused by `app.config.ts` for production) makes
  `loadPenNative` return a stand-in whose every function records and throws (`apps/mobile/src/native/penGoGuard.ts`).
  Each foreground return and network change logs `[pen-go-blocked] report js=<n> [...] native=<n> [...]`, the native half
  being `PenGoUse`'s entries (startup preload, owner install, dials) that JS cannot see. Exclusions by design (still Go,
  fail in this build): pairing and pending-identity recovery, account sign-in and rooms, GoatPenAppleSignIn, push, HTTP
  tunnel and media, sleep.

## Reviews

- Plan (Astra 6.3, high, default tier): round 1 FAIL, 4 P1 (first session loaded GoatPen through the pairing
  controller; a JS flag cannot prove Go holds no process state; iOS event broadcast by name; native startup outside the
  proof). Amendments A1-A6; round 2 PASS, 0 open P0/P1, P2s fixed: the failed-hint-claim split is tested, the
  cross-provider list relies on identical channel lists (tripwire test `dev_and_release_list_the_same_relays`), Android
  owner install needs a context.
- Code (Astra 6.3, high, default tier): round 1 REQUEST CHANGES, 1 P1 (a present but throwing or malformed Rust relay
  export fell back to Go's list): `readCompiledRelays` now returns null only for a missing export and throws otherwise,
  so the Rust dial fails before activation and `loadPenRelays` rejects with no Go read. P2s fixed in the same round:
  unreadable native evidence reports `native=unknown`, the Android shell closes its dispatcher, both shell modules ignore
  events after OnDestroy, Kotlin listeners are isolated, and the Go-blocked test claims the Rust hint store, derives
  native entries from Go use and proves the VPN re-race and the Try direct redial.
- Code round 2 (same reviewer, continued): PASS, 0 open P0/P1. Residual P2: a send already running when a shell module is
  destroyed can still overlap its teardown (events entering after teardown are dropped).

## Proof

- `apps/mobile/src/connection/roaming.integration.test.ts`: "Rust with Go blocked (ios|android)" drives the real
  supervisor, platform and penSocket through cold launch with the production machine identity service recording the
  session, a host-side reconnect, Wi-Fi to cellular, a native-only VPN move, a background stay past 30 s (Android marks
  with the JS clock still), the Direct connection reads and Try direct; asserts zero refused calls, zero native entries
  and `penNativeRequested() === false`. "Rust roaming runs Go housekeeping only after a Go dial" covers Phase 2 both ways.
- `runtime.pen-startup.test.ts`: relay provider per launch (claimed Rust, failed claim, Go launch with Rust linked) and
  a broken or malformed Rust export failing the dial before activation with no Go read.
- `apps/mobile/src/native/penGoGuard.test.ts` (stand-in never loads the module, is not a thenable, records and warns
  once per method, reports unknown native evidence) and `penShell.test.ts` (shell event names, no GoatPen load,
  conservative answers when the native record fails, older-native fallback).
- `penSocket.transportSwitch.test.ts`, `penDirectNative.test.ts`, `penHttpTunnel.test.ts`, `withGoatPenRs.test.mjs`,
  `android-lifecycle.test.ts`, `native-queue.test.ts`, `freezeGuard.test.ts`.
- Swift: `goat-native-controls/tests/swift/run.sh` (Swift 6: PenGoUse, PenTailnet, PenShellListeners; PenShell typecheck),
  `goat-pen/tests/swift/run.sh`, `relay-startup.sh` (preload decision). Rust: `cargo test -p goat2-mobile-transport`
  (relay list), `cargo test -p goat2-client-ffi`, `generate-bindings.sh --check` (Swift 6 smoke covers `penCompiledRelays`).
  Go: `go test ./...` in `apps/mobile/modules/goat-pen/go` (unchanged code).

NOT RUN: Android Gradle build and JVM unit tests (PenShellPiecesTest, moved LAN tests, PenRelayStartupTest) on this host (no Android SDK or JDK); left to `ci:mobile` and the coordinator's Android run.
NOT RUN: iOS app build with the new pod sources and the Release Hermes simulator run (coordinator queue).
NOT RUN: the Go-blocked diagnostic build on iOS and Android devices (cold launch, reconnect, Wi-Fi/cellular roaming, 30 s+ background return); read the `[pen-go-blocked] report` lines.
NOT RUN: CI labels (`ci:mobile`, `ci:rust-test`, `ci:rust-full`); the coordinator adds them.

## Open gaps

1. Two mobile unit tests fail on the base without this change (`splash-screen-coordinator.test.tsx`: expo-secure-store
   mock lacks `AFTER_FIRST_UNLOCK`; `composer-attachment-uploads.test.ts`: two draft-failure cases); not touched here.
2. Rust failback suspension at `crates/goat2-client-ffi/src/pen_transport_ffi.rs` (L1-C) is unchanged by this lane.
3. Go relay winners from a previous JS runtime are covered by the native `goTransportUsed` record; account rooms remain
   tied to the JS runtime that opened them, as before.
