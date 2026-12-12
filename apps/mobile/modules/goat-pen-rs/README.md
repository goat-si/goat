# goat-pen-rs: the phone's Rust bridges

This folder holds the native side of the phone's Rust code. None of it is linked into the app yet: there is
deliberately no `expo-module.config.json` here, so Expo autolinking, Metro, Vitest, tsc and the iOS/Android builds
ignore the folder until the slice that wires it in (P12-9) adds that file together with the Rust library build.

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

Each Pen socket's reader thread (modules/goat-pen, Go Pen bridge) hands every inbound frame, as the text it read, to the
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
  goat-pen sends on the socket's send queue). An item that was streaming when the route was added stays JavaScript's until
  it ends. Log, reset and cursor frames are applied and still passed on.
- A frame Rust cannot read, or that the core ignores, passes on; a failing engine detaches its socket, which then
  delivers every frame to JavaScript.

For the slice that routes subscriptions (`mobile.clientCore = "rust"`): route a fresh subscription id before its subscribe
frame is written; attach with the surface that draws the routed items' live text (assistant, reasoning and plan text,
command and file-change output) as the change drainer, because that text no longer reaches the JavaScript projection
(`state.streaming`, `state.toolOutput`) for items Rust owns, persisted cursor baselines included. JavaScript keeps the
thread's structure and gets each item's committed text with its `item.completed` line.

Linking (not done here: this module still has no `expo-module.config.json`): a podspec that builds and vendors the
`release-mobile` staticlib with `s.dependency 'GoatPenNative'` (`GoatClientCoreSockets` implements goat-pen's
`NativeFrameSink`), the Gradle project dependency on goat-pen under its autolinked name and the per-ABI `.so`, the
generated bindings in both builds, an iOS and an Android app build, and the freeze-guard entries already listed for these
functions.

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
  connection) and in goat-pen on Android (`ProcessLifecycleOwner`). Both run participants on their own serial queue or
  thread. With no participant, which is every launch where `mobile.conversationCache` is `"off"`, the hooks only record
  the app state.
- `GoatConversationCacheModule` (`start`, `loadBaseline`, `saveBaseline`, `removeScopes`, `listScopes`, `clear`,
  `status`): every call on the module's own serial queue. JS (`src/connection/conversation-cache.ts`) starts it only
  with the flag on; with the flag off `clear` deletes an earlier launch's files without opening SQLite.
- Linking adds a dependency on goat-native-controls (`NativeSuspension`) to this module's podspec, next to GoatPenNative.
  The library now carries SQLite (rusqlite `bundled`): the linking slice must check the app's final link for duplicate or
  mixed `sqlite3_*` symbols against expo-sqlite's SQLite.

## Transport bridge (Part 9 P9-1)

`goat2-pen-rs` (this folder's `Cargo.toml`) is a small, FFI-shaped API over `crates/goat2-mobile-transport` (the
SchemaBinary codec with its 8 MiB cap, the S2 acknowledgements and the client's grant check). Every call takes and
returns plain values, so it can join the FFI library above without glue. It builds and is tested in the Cargo
workspace (`cargo test -p goat2-pen-rs`). Until it is linked, the phone uses the Go Pen bridge
(`modules/goat-pen/go/socket.go`), which speaks the same SchemaBinary v1 frames, and
`src/connection/transportNegotiation.ts` offers SchemaBinary only when the native module exposes `offerSchemaBinary`
and `sendSchemaBinary`.
