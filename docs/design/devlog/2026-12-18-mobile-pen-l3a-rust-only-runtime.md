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
   **Durable forgets without an owner.** A JS runtime that did not claim the file (latched, a storage failure, a
   damaged record, a failed native claim) still makes every forget and clear durable before it reports success, with
   two new native functions on `GoatPenRs` backed by `PenDirectHintOwnership` (goat-native-controls), which also
   serializes the claim: `directHintsClaimed()` tells whether this process already has the Rust provider (a JS reload
   inherits the previous runtime's live provider: the claim decision of a runtime is JS state, the provider is native
   process state); when it does, the runtime adopts it at launch as its owner, so every forget goes through the real
   fenced provider calls (`directHintsForget`, `directHintsForgetStoredBefore` with its cutoff, `directHintsClear`).
   When no provider exists, `discardDirectHints()` deletes the hint file and its `.direct-addrs-*` temporary siblings
   without loading them, under the ownership lock (so no claim can interleave) and on the hint queue; it refuses
   (`false`) once a provider exists. The running Rust transport's memory is forgotten as well. A failed delete, a refusal
   or a native build without these functions rejects, so `hintsForgotten` stays false. Deleting the whole file is exact
   for the fenced sign-out forget too: an unclaimed file is written by nobody in this process, so all it holds was stored
   before the cutoff. No flag is stored, the damaged record stays untouched, and a latched install keeps no file at all
   after its first forget.
   A discard counts only a file or directory confirmed missing (ENOENT) as deleted: a cache path iOS cannot name, a
   listing, metadata check or delete that fails for any other reason rejects (iOS `PenDirectHintOwnership.isMissing`,
   Android `AndroidPenHintFiles` on `android.system.Os` errno, since minSdk 24 has no `java.nio.file`).
6. **Facades.** Each Go branch becomes the fail-closed rejection: pairing (`routed` and `onHandle` take only Rust; the
   room backend is `rust | none`; Go identity read, Go Apple exchange, Go relays and Go slot freeing removed; a room
   subscribe checks the room's own eligibility (foreground, no reload) right before the native call, after the ticket,
   and otherwise leaves the handle suspended for exactly one restart request at the next eligible edge; after a fatal
   retirement suspended rooms wait for the next active/restored/network edge instead of restarting at once, on every
   restart path; the listed-dial Rust HTTP slot release stays; every pairing dial (service pair, probe, identity read,
   account admission, room key) carries LAN discovery's candidates, the node's own and the identity-bound ones it told
   this phone earlier, each once and at most 16, the order GoatPen built them in (`PenbridgeNodeWithDirectHints`), and
   the relays the node reported (CONTRACT "Relay refresh (v1.11)") ahead of the saved ones, each relay once by origin
   (`pen/mobile` `NodeFromSharedHints`); both lists come from one snapshot of the Rust store through
   `GoatPenShell.cachedNodeHints` (goat-native-controls, read only; the store keeps only allowlisted relays and the
   Rust dialer enforces the allowlist again), read before the dial's cancel and activation checks; Apple sign-in reports
   unavailable below the group's version),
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

- `src/pen-go-free.test.ts` (new invariant): no production file under `src/` or another local module has a runtime
  (non-`import type`) import of `@goat/mobile-pen-native` or its subpaths, a `GoatPen`/`GoatPenAppleSignIn` native
  module lookup, or a `lazy/penNative` bridge; its own cases prove each form is caught and types and comments pass.
- `startupModuleGraph.test.ts` "production module graph without Go Pen" (iOS and Android): walks everything the app can
  load from `index.ts` and `App.tsx`, deferred `import()` and `require()` inside functions included, plus the two
  facades that have no app caller yet (`penSleepIngress.ts`, `penOfflineOutbox.ts`); it reaches every Pen surface
  (socket, transport switch, pairing, HTTP/media, shell, platform, services switch) and no file of
  `apps/mobile/modules/goat-pen/` and no `GoatPen` lookup. Mutation check: a deferred `import("@goat/mobile-pen-native")`
  added to `penSocket.ts` fails both platforms with the chain `App.tsx -> runtime.ts -> platform.ts -> penSocket.ts ->
  modules/goat-pen/index.ts`.
- `penHttpTunnel.test.ts` runs on a `GoatPenRs.HttpMedia` double (JSON in, JSON out, synchronous owner calls) and a Rust
  socket adapter for speech, with an `@goat/mobile-pen-native` mock that throws on import; the Go-only cases (a binary
  without the media proxy or owner generations) are gone, the 206 size-mismatch restart stays.
  `penHttpTunnel.rustSwitch.test.ts`: no stored preference serves Rust, `version() 0` rejects with
  `ERR_PEN_RS_UNAVAILABLE`/`native-missing` and calls nothing, a stale result or route is redone on the new background
  activation, a fault opens a new activation (no latch), a reload refuses, and cleanup touches only a running service.
- `roaming.integration.test.ts`: the Rust-with-Go-blocked scenario becomes the default scenario with a throwing
  `@goat/mobile-pen-native` mock: cold launch, pairing identity read, reconnect, Wi-Fi to cellular, VPN move, 30 s+
  background, Try direct, HTTP fetch, speech open, sleep create, push register, with zero Go-module touches.
- Switch tests rewritten for the new contracts: required groups (background activation, fatal without latch, reload
  disabled, native-missing disabled, stored entries untouched), outbox unchanged (existing cases kept as is), transport
  (always Rust, hint crash guard -> memory-only, older latch honored, no Go).
- Facade tests: Go branches replaced by the fail-closed assertions; speech on Rust (`sendSpeech` -> `penSendBinary`).
- `withGoatPenRs.test.mjs`, `withAndroidSelfUpdate.test.mjs` (mobile Vitest project), `mobile-testflight.test.ts`: opt-out
  and missing artifacts fail, an older exclude is stripped, the updater's own exclusion stays.
- Unowned forgets: an inherited provider is adopted and used with the cutoff; with no provider the file is discarded
  without loading and only then the call resolves; a refused or failed discard and a native build without the functions
  reject; a latched launch never claims. Swift: `PenDirectHintOwnership.discardUnclaimed` deletes only while undecided.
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

Results on the implementation (2026-12-18, this Mac): `pnpm --filter @goat/mobile typecheck` 0 errors; `pnpm lint:oxlint`
exit 0; `pnpm check:ratchets` exit 0 (`mobile-file-lines-over-1000` 26/26, `file-lines-over-1000` 0/0); `pnpm check:i18n`
0 problems; `pnpm check:parity` 0 findings; `node scripts/check-discipline.ts` 0 findings; `git diff --check` clean;
`generate-bindings.sh --check` exit 0 (deterministic, export counts, Swift 6 smoke passed); mobile Vitest
(`pnpm --filter @goat/mobile test`) 1208/1208 files, 12064 passed, 1 skipped (the same skip as before this lane).
The first full run found four files still on Go doubles or on the optional link (`ThreadMediaRemount.test.tsx`,
`keptSummaryPersistence.test.tsx`, `penSocket.activity.test.ts`, `withAndroidEdgeToEdgeTheme.test.mjs`); they now run on
the Rust runtime (the plugin test through `withGoatPenRs`'s test-only `decideLink`, asserting the linked manifest flag).

## Off limits

`crates/goat2-mobile-transport/**`, root `Cargo.toml`/`Cargo.lock`, `crates/goat2-pen-*/**`, `pen/**`,
`.github/workflows/**`, `apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs` (lane X-1); no Rust crate is changed.
`apps/mobile/modules/goat-pen/**` is not deleted or unlinked here (L3-B): the only edits there are decision 9's startup
answer (`PenRelayStartup.swift`, `GoatPenStartupPackage.kt`), their Swift/JVM tests and `native-queue.test.ts`.


## Review log

- 2026-12-18 Astra 6.3 (high, default tier) plan review round 1 at 8383022a9d: FAIL, 0 P0 / 3 P1 / 6 P2 / 1 P3. P1s
  fixed in the decisions above: (1) GoatPen's native startup hooks still preloaded Go's relay list on a missing or
  unreadable link flag (decision 9); (2) forgets in a launch without the hint file reported success without reaching
  the file (decision 5, durable purge); (3) background activation let an account room restart that crossed a background
  edge dial in the background (decision 6, room eligibility checked before dispatch). P2s taken: plugin and self-update
  tests, the dev-client Rust step, OTA wording and per-capability fail-closed checks, the Biometric dependency and JS
  validation, the speech send semantics documented, and the package types moved now so L3-B is deletion only. P3: plugin
  tests run in the mobile Vitest project.
- 2026-12-18 round 2 at 188b05d457: FAIL, 0 P0 / 2 P1, both in the stored purge flag of decision 5 (an asynchronous
  clear ran after the claim was already public to dials, and a latched install never serviced the flag; a downgrade
  dropped it). Replaced by the native unowned discard and the adoption of an inherited provider above; no flag is
  stored. Round 2 confirmed the startup guards and the room foreground check. Remaining P2s taken: `native-queue.test.ts`
  startup expectations, the dev-client artifact step and its cache inputs, the OTA wording, the speech send window,
  `hermesRuntimeSafety.test.ts` and `penSocket.racer.test.ts`. Its resolution is checked again in the code review.
- 2026-12-18 Astra 6.3 (high, default tier) code review round 1 at 9fad098254: FAIL, 0 P0 / 2 P1; the round-2 purge
  ordering and downgrade findings confirmed closed. (1) An unowned discard could report a forget it had not verified:
  iOS without a cache path, an Android directory listing that failed, a failed metadata lookup on either OS. Fixed in
  decision 5 (only ENOENT counts as missing); Swift tests cover the error classification, a parent that is a file and
  unreadable or locked directories, Kotlin JVM tests inject listing and delete failures. (2) Rust pairing dials dropped
  LAN discovery's and the cached identity-bound candidates GoatPen added, losing a reachable path on a stale QR or with
  relays offline. Fixed in decision 6; `penPairingServices.test.ts` "direct candidates of a Rust pairing dial" fails
  3 of 4 on the previous code (merge on all five dials, the 16 cap, cancel and reload while the candidates load).
  P2s taken: Apple sign-in availability checks the group version, the goat-pen-rs README linking table. P2s left as
  follow-ups (fix forward): the dev-client Rust fingerprint, adopting an inherited provider after a marker write failed,
  a speech enable guard, and further gaps of the source invariant.
- 2026-12-18 code review round 2 at 7fe471de20: FAIL, 0 P0 / 1 P1; both round-1 P1s confirmed closed for addresses and
  the discard. P1: the pairing dials still dropped the relays the node reported (CONTRACT "Relay refresh (v1.11)"),
  so a machine paired without saved relays and with no LAN answer (the QR approval context's room-key fetch) had no
  route at all. Fixed in decision 6: one snapshot gives addresses and relays (`cachedNodeHints`), reported relays
  first, each once by origin; `penPairingServices.test.ts` relay-only and five-dial merge cases fail on the previous
  code, Swift covers relay-only, another key and malformed snapshots. P3 taken: the goat-pen-rs README no longer
  describes optional linking or a Go fallback.
- 2026-12-18 verification of that P1 fix at 981792e010 (narrow, the one fix commit; the two-round limit is kept for the
  review itself): PASS, 0 P0 / 0 P1. Confirmed one token/node/key snapshot on both platforms, reported-first
  origin-deduped relays on all five dials, and the relay allowlist enforced by the Rust store and the pairing dial.

Final gates at 981792e010: mobile typecheck 0, oxlint 0, `check:ratchets` 0 (mobile 26/26), `check:i18n` 0 problems,
`check:parity` 0 findings, discipline 0, `git diff --check` clean, goat-native-controls Swift tests pass, mobile
Vitest 1208/1208 files (12073 passed, 1 skipped), `generate-bindings.sh --check` pass (Swift 6 smoke).
