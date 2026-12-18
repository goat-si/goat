# Mobile Pen L3-A: the phone runs Pen on Rust only (Go runtime branches removed, goat-pen-rs required)

Lane L3-A of the mobile Go to Rust Pen plan (Phase 3, first lane), on `origin/goat2` 617c185f19 (after #6292 L2-E,
#6252 L3-C). Class C4 (mobile transport and services, persisted switch state, authentication paths, build gating).
L3-B deletes `apps/mobile/modules/goat-pen/**`, the AAR/XCFramework, `gomobile`, the R8 rules and the package; this lane
changes no file there and leaves the package linked, so L3-B is a pure deletion.

## Problem

After Phase 2 every Pen surface has a Rust path, but the production runtime still reaches Go:

| Where | Go today |
|---|---|
| `lib/penServicesSwitch.ts` | every group's default record is `fallback`, and nothing in production configures `rust`: pairing, account sign-in and rooms, push, HTTP/media and sleep all run on Go; a latch, `version() < 1`, the background and a reload also serve Go |
| `connection/penTransportSwitch.ts` | two unconfirmed Rust activations (sockets or the hint load) latch the machine sockets to Go; a failed marker write freezes the launch to Go |
| `penSocket.ts` | `purpose: "pairing"` sockets always Go; a missing Rust adapter or refused activation marker falls back to Go |
| `penHttpTunnel.ts` `openPenSpeech` | dictation and Live speech sockets always Go (`openSocket`/`sendSpeech`; L2-E left them on Go because the JS adapter had no `sendSpeech`) |
| `penHttpTunnel.ts` | Go owner retirement, Go tunnel eviction when `goTransportUsed()` |
| `penRelays.ts` | GoatPen `allowedRelays` when the launch did not claim the Rust hint store |
| `penDirectAddrs.ts`, `penDirectNative.ts`, `platform.ts` | Go forgets/clears when the hint store is not Rust's or Go was used; `forgetRelayWinners` |
| `penShell.ts` | GoatPen stand-in on a native build without `GoatPenShell` |
| `penPairingServices.ts`, `penPairingPlatform.ts` | Go route per ticket, `GoatPenAppleSignIn` (Go exchange), Go identity read (`PenSocket` purpose pairing), Go room backend |
| `penSleepIngress.ts` | Go route per ticket and every call on a Go handle |
| `features/agent-awareness/penPushRuntime.ts` | GoatPen push functions where GoatPenRs is missing |
| `features/qr-approval/biometricGate.ts` | approval signing key (Secure Enclave/Keychain, Android Keystore + Ed25519) lives in the GoatPen module (pure Swift/Kotlin, no Go code), so it loads the Go-linked module and goes away with it in L3-B |
| `native/lazyNativeModules.ts` `loadPenNative`, `native/lazy/penNative.ts`, `native/penGoGuard.ts` | the loader and its Go-blocked diagnostic |
| `plugins/withGoatPenRs.cjs`, `scripts/android-build.sh`, `scripts/lib/mobile-goat-pen-rs.ts` | auto mode leaves goat-pen-rs out when its artifacts are missing; `GOAT_MOBILE_LINK_PEN_RS=0` opts out |

## Decisions

1. **goat-pen-rs is required.** `withGoatPenRs.cjs` refuses `GOAT_MOBILE_LINK_PEN_RS=0` and any build whose artifacts are
   not ready (it decides with `GOAT_MOBILE_REQUIRE_PEN_RS=1` forced, so `link-state.cjs` throws the existing "not ready"
   error), on every variant and configuration; it never writes the autolinking exclude any more and strips one an older
   prebuild left. `link-state.cjs` is not edited (lane X-1 owns a line there): its `auto`/`off` modes stay readable
   but the plugin and the release scripts no longer act on them. `scripts/android-build.sh` and
   `scripts/lib/mobile-goat-pen-rs.ts` (`planGoatPenRs`) always build or link and fail when the host cannot build
   (no skip); `scripts/mobile-dev-client.ts` builds the Rust artifacts before an iOS prebuild the same way. The release gates (`Verify Rust client core`, `verifyGoatClientCore`) stay.
2. **No Go at runtime, no JS loader for Go.** `loadPenNative`, `native/lazy/penNative.ts` and `native/penGoGuard.ts`
   (with `EXPO_PUBLIC_GOAT_PEN_GO_BLOCKED` and its `app.config.ts` refusal) are deleted, so no production module can
   reach `@goat/mobile-pen-native` at runtime. The TS contracts production code takes from that package (options,
   results, events, the module shape the Rust adapter mirrors) move to `src/connection/penNativeTypes.ts`, so no
   production file names the package at all and L3-B deletes it without touching `src/`.
   The pure-JS socket cap state moves from `modules/goat-pen/socketCap.ts` to `src/connection/penSocketCap.ts` (the Go
   package keeps its own copy until L3-B deletes it; nothing loads that package any more).
3. **Missing Rust is fail-closed.** Every place that served Go when Rust was absent now rejects with a coded error and
   calls nothing: `ERR_PEN_RS_UNAVAILABLE` (services, speech, relays, sockets). OTA: preview and production default to
   the `fingerprint` runtime policy (`MOBILE_VERSION_POLICY` can override it for a hand-made build), and a binary built from this tree or the L2-E tree already links goat-pen-rs with every
   group at `version() = 1` (the release gates refuse a build without it), so an L3-A bundle only reaches binaries that
   have Rust. The `version() >= 1` check stays as the guard for the remaining case (a Development build on the
   `appVersion` policy or a hand-made build): the group is `disabled` (`native-missing`) and fails closed. Every other
   surface checks its own native capability the same way and fails closed without a Go call: the shell, the relay
   export, `penSendBinary` for speech, and the approval signing module (a binary without it reports the key as
   unavailable and never provisions a replacement key).
4. **Services switch: Rust-only groups without crash latches.** `pairing`, `httpMedia` and `sleep` become
   *required* groups: launch backend `rust` when `version() >= 1`, else `disabled` (`native-missing`). They read and
   write nothing in `goat.mobile.pen_services.v1` (no preference, no pending marker, no crash count, no latch: there is
   nothing to roll back to; their stored entries are kept untouched in every write). Activation IDs, tickets, `stale`
   results, retirement on background and reload, and the lifecycle events stay exactly as they are (the wire facades
   depend on them). Changes: (a) a Rust activation starts in the background as well (an in-memory activation, retired at
   the next background edge, as a foreground one is); account rooms keep their own foreground rule (decision 6); (b) during a reload a begin is `disabled` (`reloading`); (c)
   `fatal` retires the current activation (lifecycle `retired`/`fatal`, counted) and latches nothing: the next begin
   opens a new activation; (d) a missing native class mid-run is `fatal`. **`outbox` keeps its current policy
   exactly**: fallback `disabled`, Rust only when its record entry says `configured: "rust"`, with the pending marker,
   crash latch and fatal latch as today (its fallback was never Go). `setPenServiceConfigured` is refused for required
   groups. The counters keep their shape; `fallbackBy` gains `unavailable` reasons through `native-missing` and
   `reloading`.
5. **Transport switch: Rust only, the hint-load crash guard kept.** Machine sockets always use Rust; no activation
   marker, health window or socket latch. The direct-hint file load keeps its crash guard without Go: a foreground claim
   arms `hintInitPending`; two launches that die before the load completes latch, and a latched launch does not claim
   the hint file (Rust uses memory-only hints, `directHintCache: false`) instead of selecting Go. A latch recorded by an
   older build is honored the same way. `pendingActivation` is never set again and is cleared in every write, so a
   downgrade does not count a crash that did not happen. Key and wire shape unchanged (downgrade-readable).
   **Durable forgets without an owner.** A launch that does not own the file (latched, storage failure, damaged record,
   a failed claim) cannot delete from it, so every forget or clear it runs (unpair, the fenced sign-out forget, clear
   caches) forgets the running Rust transport's memory and durably records `hintPurgePending` in the same record before
   it reports success; when that write fails it rejects (`hintsForgotten` stays false). The next launch that claims the
   file queues `directHintsClear()` on the serial native queue right after the claim, ahead of any dial's read, and
   clears the flag once it succeeds (a failure keeps it for the next launch). A full clear is safe for the fenced
   forget too: nothing writes the file between the request and that claim, because only a claiming launch writes it.
6. **Facades.** Each Go branch becomes the fail-closed rejection: pairing (`routed` and `onHandle` take only Rust; the
   room backend is `rust | none`; Go identity read, Go Apple exchange, Go relays and Go slot freeing removed; a room
   subscribe checks the room's own eligibility (foreground, no reload) right before the native call, after the ticket,
   and otherwise leaves the handle suspended for exactly one restart request at the next eligible edge; after a fatal
   retirement suspended rooms wait for the next active/restored/network edge instead of restarting at once, on every
   restart path; the listed-dial Rust HTTP slot release stays),
   sleep (every call on a non-Rust handle id rejects `ERR_PEN_SLEEP_RUST_UNAVAILABLE`; `sleepIngressAckVersion` is
   2; a processed `fatal` still stops and zeroizes every Rust handle of the runtime, and handle registration, stale
   undo and trust retirement stay as they are), HTTP/media (Rust only; owner retirement and tunnel eviction Rust only), push (`null` without GoatPenRs), relays
   (the Rust adapter's list, fail-closed), shell (rejects without `GoatPenShell`), direct addresses (Rust store, else
   the Rust adapter's memory), platform (Rust winners only; the Go room broadcast and the Go-blocked report go),
   `penSocket` (Rust for every purpose, including the pairing identity read).
7. **Speech on Rust.** `openPenSpeech` opens its socket through the Rust transport adapter (the same relays, LAN
   candidates and key as a machine socket), `control` with `sendText`, `send` with a new adapter `sendSpeech` over the
   existing native `penSendBinary` (same base64 PCM16 chunk, `<= 16 KiB`, the speech-route rule enforced in Rust). A
   native build without `penSendBinary` rejects. Two documented differences from Go: `send` resolves when Rust has
   queued the frame (Go resolved after the write), so `liveSpeech.ts`'s 12-send window bounds queued frames rather than
   written ones, with Rust's own bounded send queue behind it and a failed write surfacing as the socket's close; and an
   inbound binary frame is not delivered to the text listener (Go closed the socket 1003; the host's speech routes send
   text to these consumers).
8. **Approval signing leaves the GoatPen module.** The approval signing key code (status, provision, sign, reset) moves,
   byte-for-byte in behavior and with the same Keychain services/accounts, Android Keystore aliases and preference names,
   into a new Go-free Expo module `GoatApprovalSigning` in `goat-native-controls` (`Ed25519.kt` copied there). The
   GoatPen copy stays until L3-B deletes the module; `biometricGate.ts` uses the new module only and keeps the JS
   validation the GoatPen wrapper did (reason and transcript checks). Preserved identifiers: iOS services
   `si.goat.mobile.approvalSignKey.v1` / `si.goat.mobile.approvalSignPub.v1`, account `default`, `.biometryCurrentSet`;
   Android alias `si.goat.mobile.approvalSignKey.aes.v1`, preferences `si.goat.mobile.approvalSignKey.prefs.v1`
   (`wrappedSeed`, `signPub`). `goat-native-controls` gains the AndroidX Biometric dependency.
9. **Native startup makes no Go call.** GoatPen's startup hooks (iOS `GoatPenStartupSubscriber`, Android
   `GoatPenStartupPackage`) preload Go's relay list when the link flag is missing or (Android) its lookup throws. Since
   goat-pen-rs is required, `PenRelayStartup.shouldPreloadGoRelays` / `shouldPreloadGoRelays` answer false for every
   input (a two-line change in `modules/goat-pen`, which this lane otherwise leaves alone and L3-B deletes); their Swift
   and JVM tests change with them. JS keeps a native check: on every foreground return and network change
   `platform.ts` reads `GoatPenShell.goNativeEntries()` and logs `[pen-go-use] native=<n> [...]` when it is not empty (or
   unreadable), so a device run shows any Go entry the native side made.
10. **No UI change.** No Settings or Labs control chooses Go or Rust (`SettingsAboutRouteScreen.test.tsx` already asserts
   it); nothing to remove there.

## Tests (failure first where behavior changes)

- `src/pen-go-free.test.ts` (new invariant): no production file under `src/` has a runtime (non-`import type`) import
  of `@goat/mobile-pen-native` or its subpaths, a `GoatPen`/`GoatPenAppleSignIn` native module lookup, or a
  `./lazy/penNative` bridge; `startupModuleGraph.test.ts` keeps `@goat/mobile-pen-native` out of the whole app graph.
- `roaming.integration.test.ts`: the Rust-with-Go-blocked scenario becomes the default scenario with a throwing
  `@goat/mobile-pen-native` mock: cold launch, pairing identity read, reconnect, Wi-Fi to cellular, VPN move, 30 s+
  background, Try direct, HTTP fetch, speech open, sleep create, push register, with zero Go-module touches.
- Switch tests rewritten for the new contracts: required groups (background activation, fatal without latch, reload
  disabled, native-missing disabled, stored entries untouched), outbox unchanged (existing cases kept as is), transport
  (always Rust, hint crash guard -> memory-only, older latch honored, no Go).
- Facade tests: Go branches replaced by the fail-closed assertions; speech on Rust (`sendSpeech` -> `penSendBinary`).
- `withGoatPenRs.test.mjs`, `withAndroidSelfUpdate.test.mjs` (mobile Vitest project), `mobile-testflight.test.ts`: opt-out
  and missing artifacts fail, an older exclude is stripped, the updater's own exclusion stays.
- Hint purge: a launch without the file records the purge and only then resolves; a refused write rejects; the next
  claiming launch clears before publishing and keeps the flag when the clear fails; a latched launch never claims.
- Rooms: suspension before dispatch, a background edge during held credential reads leaves the room suspended with one
  restart at the next active edge, no immediate restart after a fatal.
- `freezeGuard.test.ts`, `penServicesSwitch.test.ts`, `penTransportSwitch.test.ts`, the whole mobile Vitest suite.

## Verification floor

`pnpm --filter @goat/mobile typecheck`; `pnpm lint:oxlint`; `pnpm check:ratchets`; `pnpm check:i18n`;
`pnpm check:parity`; `node scripts/check-discipline.ts origin/goat2 HEAD`; `git diff --check`; the whole mobile Vitest
suite (plugin `.test.mjs` files included); `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`
(Swift 6 smoke); a Swift 6 typecheck of the moved approval signing code; Astra 6.3 (high, default tier) plan and code
review, 0 P0 / 0 P1.

NOT RUN (planned): Android Gradle build and Kotlin compile (no Android SDK or JDK here); the iOS app build and the
Release Hermes simulator run, the device pairing/thread/media/speech runs (coordinator QA on lidge and the local Mac).

## Off limits

`crates/goat2-mobile-transport/**`, root `Cargo.toml`/`Cargo.lock`, `crates/goat2-pen-*/**`, `pen/**`,
`.github/workflows/**`, `apps/mobile/modules/goat-pen/**`, `apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs`
(lane X-1); no Rust crate is changed.


## Review log

- 2026-12-18 Astra 6.3 (high, default tier) plan review round 1 at 8383022a9d: FAIL, 0 P0 / 3 P1 / 6 P2 / 1 P3. P1s
  fixed in the decisions above: (1) GoatPen's native startup hooks still preloaded Go's relay list on a missing or
  unreadable link flag (decision 9); (2) forgets in a launch without the hint file reported success without reaching
  the file (decision 5, durable purge); (3) background activation let an account room restart that crossed a background
  edge dial in the background (decision 6, room eligibility checked before dispatch). P2s taken: plugin and self-update
  tests, the dev-client Rust step, OTA wording and per-capability fail-closed checks, the Biometric dependency and JS
  validation, the speech send semantics documented, and the package types moved now so L3-B is deletion only. P3: plugin
  tests run in the mobile Vitest project.
