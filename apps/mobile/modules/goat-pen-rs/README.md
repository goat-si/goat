# goat-pen-rs: the phone's Rust bridges

This folder holds the native side of the phone's Rust code. Expo autolinks it (`GoatPenRsModule` and
`GoatConversationCacheModule`) into every build, and a build whose Rust artifacts do not match the sources fails its
prebuild (see "Linking" below; mobile Pen L3-A). Every build uses the Rust Pen transport and services, the client core
and the conversation cache.
The modules create their socket engine or conversation cache on the first `attachSocket` or `start`.

## Machine connections

Every Pen socket (machine, racer, upgrade probe, the pairing identity read) runs on the Rust transport; there is no Go
fallback (mobile Pen L3-A, `apps/mobile/src/connection/penTransportSwitch.ts`). Its crash guard protects only the
loading of the direct-hint file: after two launches that ended while it loaded, the phone keeps hints in memory only. OS
discovery comes from the Go-free shell (`GoatPenShell`, goat-native-controls). The Dev variant emits a fixed message
when the Rust transport opens a socket, without connection identifiers or message content.

## Service groups (Phase 2)

Pairing, HTTP and media, sleep and the outbox move from GoatPen to Rust one group at a time. Each group is an Expo
class on this module, `GoatPenRs.Pairing`, `GoatPenRs.HttpMedia`, `GoatPenRs.Sleep` and `GoatPenRs.Outbox`, and
each lives in its own pair of files: `ios/GoatPenRs+<Group>.swift` and `android/.../GoatPenRs<Group>.kt`. A group
file holds the group's descriptor (id, class name, Rust version, events) and its class with static functions.
`GoatPenRsModule` already registers all four classes and declares one event list built from the descriptors
(`GoatPenRsServiceGroups`), because Expo on Android keeps only the last events declaration.

A group lane adds its static functions and events in its own two files and raises `rustVersion` to 1 when they are
complete. It does not edit the module's registration lines. If group code needs module state, such as the transport
bridge or `sendEvent`, it adds a narrow `internal` helper on `GoatPenRsModule`.

JS runs the groups through `apps/mobile/src/lib/penServicesSwitch.ts` (`goat.mobile.pen_services.v1`). Since mobile
Pen L3-A, `pairing`, `httpMedia` and `sleep` run on Rust only: no stored preference, crash marker, latch or Go
fallback; a `fatal` result opens a new activation, and a binary whose `GoatPenRs.<Group>.version()` is below 1 (a JS
update on an older binary) fails closed with `ERR_PEN_RS_UNAVAILABLE`. The `outbox` keeps its opt-in: it starts only
in the foreground, behind a crash marker; two launches that end before the marker clears, or a `fatal` result, latch
it off (disabled, never Go). Callers take a ticket with `beginPenServiceOperation` right before
dispatching and settle it once with `settlePenServiceOperation`. Backgrounding and an app update reload retire the
running activation, so a result that arrives later is `stale` and callers drop it. Per-group counters
(`penServicesCounters`) feed the Phase 2 exit gate.

`GoatPenRs.Pairing` (version 1, L2-A-wire) runs `PenPairingService` (`crates/goat2-client-ffi/src/pen_pairing_ffi.rs`): service invite
pairing and its Checking probe, the machine's first frame (`phone_hello`), device and Apple login, account admission, the
room key, account rooms and push. Each function takes one options object and rejects with the Go bridge's error codes
(`ERR_PEN_REFUSED` with its `ERR_PEN_UNLISTED` / `ERR_PEN_UNREGISTERED` markers, `ERR_PEN_OPEN`, ...); `ERR_PEN_RS_FAULT` is a Rust fault
that latches the group. The expo-free `ios/GoatPenPairingBridge.swift` (compiled by the Swift 6 smoke) holds the mapping;
`GoatPenRsModule`'s OnDestroy calls `pairingTeardown()`, which shuts the service down. JS reaches it only through
`apps/mobile/src/connection/penPairingServices.ts`, which takes the tickets and binds each pairing stream and account room
to the activation it opened under.

## Direct hints

At bundle evaluation, JS synchronously asks the module to claim the direct hint file, or adopts the provider an earlier
JS runtime of the process claimed (mobile Pen L3-A). The shared registry in `goat-native-controls` serializes the
claim. Rust starts a background load and shares the store with all dials, including pairing (which reads a node's
cached addresses and relays through `GoatPenShell.cachedNodeHints`) and HTTP. Foreground initialization leaves a crash
marker until loading completes; two interrupted starts latch the file off, and a failed open leaves it unclaimed. In
those cases a Rust socket uses memory only (`directHintCache: false` in transport stats) and may need discovery or a
QR address to reach a direct-only peer, and a forget deletes the unclaimed file without loading it
(`discardDirectHints`), rejecting unless the file is confirmed gone.

Rust-owned forget and clear run on a serial native queue even before the first socket. They fence any existing manager
and reject if the store cannot persist the change. Network changes also reset the empty-answer cooldown.

## Client core FFI (Part 12 P12-8)

`crates/goat2-client-ffi` exposes `crates/goat2-client-core` to Swift and Kotlin through UniFFI 0.33.0, so the native
thread feed applies `text_append` deltas without a JavaScript round trip. It is the one Rust library the app links (the
"megazord"): later Rust surfaces, including the transport bridge below, join that crate instead of shipping a second
staticlib.

- `ClientCoreEngine`: `ingest_batch` (host frames of one scope, bounded), `drain_changes` (bounded change batches),
  `snapshot_window` (a scope's held items in key order, paged by key so items added or removed between pages
  never shift one off a page), the change listener (`subscribe`: exactly one drainer per engine, woken once per
  drain cycle) and heartbeat listeners (`subscribe_activity`, `take_transport_activity`,
  `record_transport_activity`). The JS side must touch its silence watchdog (`packages/client-runtime/src/goat2/wire.ts`)
  and the socket governor lease (`apps/mobile/src/connection/penSocket.ts`) from that heartbeat, since frames Rust
  consumes never reach the JS wire.
- Threading: listener calls arrive on the ingesting thread with no Rust lock held and may call back into the engine.
  The bridges never block there: they hop to their own queue or thread and drain until `hasMore` is false. A listener
  that throws is counted and skipped, and its wake is sent again on the next change; a closed bridge throws, so its
  wake is re-armed for the next drainer.
- `ios/GoatClientCoreBridge.swift` and `android/.../GoatClientCoreBridge.kt`: the bridges (with `onBatch` nil/null they take only
  the heartbeat; `finish()` hands over the heartbeat tail and the queued changes on the bridge's own queue, then closes).
  `GoatPenRsModule` (Swift and Kotlin) are thin Expo modules over `GoatClientCoreSockets` (below).
- Android: `android/build.gradle` adds JNA (the Kotlin bindings call the library through it) and R8 keep rules
  (`consumer-rules.pro`); the generated bindings target minSdk 24 (`java_8_compatible`, checked by the bindgen test).
  The linking slice builds the `.so` with 16 KB page alignment (NDK r28+, or `-Wl,-z,max-page-size=16384`), which Play
  requires.

## Socket ingress (Part 12 P12-9)

Each Pen socket's reader thread hands every inbound frame, as the text it read, to the
socket's native frame sink before queuing it for JavaScript. `GoatClientCoreSockets` (`ios/`, `android/`) is that sink: one
`ClientCoreEngine` and bridge per socket id (`attach`, `route`, `unroute`, `detach`), and every heartbeat it forwards names
its socket (`onTransportActivity { socketId, sequence, frames, bytes }`), so one host's stream never keeps another host's
silence watchdog or governor lease alive. `ClientCoreEngine::classify_and_ingest_raw` decides per frame, with one JSON
decode in Rust and none in Swift or Kotlin (rules in `crates/goat2-client-ffi/src/raw_ingress.rs`):

- Nothing is taken before a subscription is routed and the engine's change drainer is subscribed.
- Handshake, SchemaBinary negotiation, status, keepalive, command answers, errors and the host's pushes always pass to
  JavaScript; only `text_append`, `thread_event`, `thread_event_batch`, `thread_reset` and `thread_caught_up` of a routed
  subscription (its machine and thread) can be taken.
- A routed `text_append` of an item Rust saw start is `Consumed` (a reducer gap also returns the `resync_item` frame, which
  the transport sends on the socket's send queue). An item that was streaming when the route was added stays JavaScript's until
  it ends. Log, reset and cursor frames are applied and still passed on.
- A frame Rust cannot read, or that the core ignores, passes on; a failing engine detaches its socket, which then
  delivers every frame to JavaScript.

Route a fresh subscription id before writing its subscribe frame. Attach with the surface that draws the routed
items' live text (assistant, reasoning and plan text,
command and file-change output) as the change drainer, because that text no longer reaches the JavaScript projection
(`state.streaming`, `state.toolOutput`) for items Rust owns, persisted cursor baselines included. JavaScript keeps the
thread's structure and gets each item's committed text with its `item.completed` line.

The pod and Gradle project depend on `goat-native-controls`, which supplies `NativeFrameSink`,
`NativeFrameIngress`, `NativeSuspension` and the direct hint registry. Neither requires the Go transport.

Bindings are generated, never committed:

```sh
apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh          # -> generated/ (git-ignored)
apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check  # + determinism, staticlib exports, Swift 6 smoke test
```

The script builds the workspace's pinned `uniffi-bindgen` (`cargo build -p goat2-client-ffi --features bindgen-cli`)
and generates from a host debug build. Mobile builds use `cargo build -p goat2-client-ffi --profile release-mobile
--target <ios or android target>` (`opt-level = "s"`, thin LTO, `panic = "unwind"`, which UniFFI needs to turn a Rust
panic into a Swift/Kotlin error; the symbol table is kept for the platform build to strip). `cargo test -p
goat2-client-ffi` also generates both bindings in process.

## Conversation cache (Part 12 P12-15)

`ConversationCache` (`crates/goat2-client-ffi/src/cache.rs`) puts `crates/goat2-client-cache` behind the same library:
thread baselines in one SQLite WAL file whose connections are all closed whenever the app may be suspended (iOS kills a
suspended app that holds a file lock with `0xdead10cc`). The facade owns the lifecycle generation and takes five calls:
`will_resign_active` (optional work refused), `did_enter_background` (20 ms drain, then every connection closed),
`background_time_expiring` (close now), `will_enter_foreground` and `did_become_active` (one new generation per return;
the file reopens on first use). It never opens the file in the background, and work stamped with an older generation never
commits.

- `ios/GoatConversationCacheHost.swift`, `android/.../GoatConversationCacheHost.kt`: the cache file
  (`goat-conversation-cache/conversations.sqlite` in Application Support on iOS, `noBackupFilesDir` on Android), and the
  participant that the platform lifecycle drives. iOS sets `FileProtectionType.completeUntilFirstUserAuthentication` on the
  directory before any file exists and on db, -wal and -shm (never `.complete`: SQLite maps -shm, and that mapping faults
  once the phone locks), and excludes the directory from backups.
- Lifecycle: `NativeSuspension` in goat-native-controls on iOS (fed by `GoatBackgroundGraceSubscriber` and
  `GoatBackgroundQuiesceModule`; it holds a background task from didEnterBackground until every participant has no open
  connection) and on Android (`ProcessLifecycleOwner`). Both run participants on their own serial queue or
  thread. Until a participant registers, the hooks only record the app state.
- `GoatConversationCacheModule` (`start`, `loadBaseline`, `saveBaseline`, `removeScopes`, `listScopes`, `clear`,
  `status`): every call on the module's own serial queue. JS starts it on first use of thread persistence.
  Before then, `clear` deletes an earlier launch's files without opening SQLite.
- The podspec depends on goat-native-controls (`NativeSuspension`). The library carries its own SQLite
  (rusqlite `bundled`); on iOS it is local to the prelinked object, so it neither clashes with nor binds to expo-sqlite's
  (see "Linking").

## Linking (iOS and Android builds)

`scripts/build-goat-pen-rs.sh` builds the native artifacts from `crates/goat2-client-ffi` (`release-mobile`) and the
bindings (`generate-bindings.sh`) in one run, checks them, and stamps them with the sources' fingerprint
(`scripts/link-state.cjs`: the FFI crate and every workspace crate it depends on, the root manifests, the toolchain file and
these scripts) and the hash of every file a build links. The bindings a build compiles are copied next to the library they
were generated with (`ios/Vendor/GoatClientCore.swift`, `android/bindings/`), so running `generate-bindings.sh` or
`check-host` later never pairs new bindings with an older library (UniFFI's checksum check would stop the app at the first
Rust call). Output is git-ignored: `ios/Vendor/`, `android/src/main/jniLibs/`, `android/bindings/`, `generated/`.

```sh
apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh ios        # macOS + Xcode, Rust aarch64-apple-ios(-sim)
apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh android    # NDK 27.1.12297006 (the app's), four Android targets
apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh check-host # any Apple silicon Mac: the iOS link steps on the host target
```

Run `bash apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh` on any build host to check the
locked FFI dependencies for the iOS device, simulator and Apple silicon Mac. The Apple WebSocket
client uses system TLS and the FFI excludes the standalone QUIC feature. This keeps ring assembly
out of the static library. Use the package-scoped build commands above because a workspace build
can unify features with other clients. The dependency check complements the Mach-O check on the Mac.

The Rust targets are owner installs (AGENTS.md section 9): `rustup target add --toolchain 1.95 aarch64-apple-ios
aarch64-apple-ios-sim` on an iOS build Mac, `rustup target add --toolchain 1.95 aarch64-linux-android
armv7-linux-androideabi i686-linux-android x86_64-linux-android` on the Android build machine.

- iOS: `GoatClientCoreFFI.xcframework`, one static framework per slice (device arm64, simulator arm64), imported by the
  generated Swift as `GoatClientCoreFFI`. Each slice is one object prelinked with `ld -r` from the staticlib, rooted on the
  functions `GoatClientCoreFFI.h` declares, with an exported-symbols list of exactly those functions: Rust's std, its
  compiler-builtins and the bundled SQLite become local symbols. That is required, not cosmetic: expo-sqlite (58) compiles
  its own SQLite with its functions renamed `exsqlite3_*` but leaves `sqlite3_version`, `sqlite3_temp_directory` and
  `sqlite3_data_directory` global, so the raw staticlib fails the app link with three duplicate symbols. After the prelink
  the two SQLite copies cannot see each other, and they never open the same file. The build fails unless each slice
  exports exactly those functions, leaves no UniFFI or SQLite symbol undefined, carries no LLVM bitcode and keeps
  `MH_SUBSECTIONS_VIA_SYMBOLS` (Xcode can still dead-strip it). `check-host` runs the same prelink on the Mac's own target,
  proves a Rust panic still unwinds into UniFFI's catch, and links the Swift 6 smoke test against the framework next to
  expo-sqlite's SQLite with `-all_load` (and the raw staticlib as the failing control).
- Android: `libgoat2_client_ffi.so` for `armeabi-v7a`, `arm64-v8a`, `x86` and `x86_64` (`GOAT_PEN_RS_ANDROID_ABIS` narrows it),
  linked by the NDK's clang with `-z max-page-size=16384`; the build fails unless every 64-bit library has 16 KB
  `PT_LOAD` alignment (`scripts/elf-page-align.cjs`, no NDK needed), exports the UniFFI functions and no `sqlite3_*`. JNA
  5.17.0 brings a 16 KB-aligned `libjnidispatch.so`. Gradle's `verifyGoatPenRsNativeLibs` fails a build that packages an ABI
  without its library.

Every build links goat-pen-rs (mobile Pen L3-A: the app runs Pen on Rust only, with no Go fallback). Expo prebuild
(`plugins/withGoatPenRs.cjs`) fails when the artifacts are missing or do not match the sources, and names the build
command; `GOAT_MOBILE_LINK_PEN_RS=0` is refused, and an autolinking exclude an older prebuild wrote is removed.

`GoatPenRs.podspec` never depends on the artifacts when CocoaPods evaluates it: autolinking evaluates every module's podspec
(expo-widgets' `use_expo_modules_widgets!` for the widget extension does too). A build that compiles the pod without its
artifacts fails in its script phase (`scripts/check-ios-artifacts.sh`, before compile).

TestFlight, Release simulator evidence and Android Release/Beta builds require the Rust client core.
The scripts set `GOAT_MOBILE_REQUIRE_CLIENT_CORE=1`. The generated Xcode application phase and Gradle
pre-build tasks recheck the source fingerprint, bindings, platform slices and actual module inclusion.
After the sources change, build the artifacts again and rerun Expo prebuild.
Run `node scripts/link-state.cjs release ios` or `node scripts/link-state.cjs release android` from this
module to diagnose a missing file or stale fingerprint.

## Z1 frames

`crates/goat2-client-ffi/src/zstd_bridge.rs` owns the pinned dictionary framing and bounded decoder.
The two synchronous Expo calls on `GoatPenRs` are `offerClientWsZstd` and `decodeClientWsZstd`.
A direct socket can use `apps/mobile/src/connection/directWsZstd.ts` after capability discovery.
Only a matching grant enables decoding. The current Go Pen reader rejects Z1 before Expo can see it,
including on a direct Pen path. Keep negotiation off there until the Stage 4 Rust transport passes
the granted mode and raw bytes to `zstd_bridge::decode_z1` before routing the resulting text.

## Transport bridge (Part 9 P9-1)

`goat2-pen-rs` (this folder's `Cargo.toml`) is a small, FFI-shaped API over `crates/goat2-mobile-transport` (the
SchemaBinary codec with its 8 MiB cap, the S2 acknowledgements and the client's grant check). Every call takes and
returns plain values, so it can join the FFI library above without glue. It builds and is tested in the Cargo
workspace (`cargo test -p goat2-pen-rs`). The phone's Rust transport speaks the same SchemaBinary v1 frames, and
`src/connection/transportNegotiation.ts` offers SchemaBinary only when the native module exposes `offerSchemaBinary`
and `sendSchemaBinary`.
