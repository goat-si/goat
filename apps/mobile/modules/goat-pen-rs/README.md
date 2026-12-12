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
  the heartbeat). `GoatPenRsModule` (Swift and Kotlin) are thin Expo modules that hold one engine and forward the heartbeat
  as `onTransportActivity` events; the native feed P12-9 adds becomes the engine's one change listener.
- Android: `android/build.gradle` adds JNA (the Kotlin bindings call the library through it) and R8 keep rules
  (`consumer-rules.pro`); the generated bindings target minSdk 24 (`java_8_compatible`, checked by the bindgen test).
  P12-9 links the `.so` with 16 KB page alignment (NDK r28+, or `-Wl,-z,max-page-size=16384`), which Play requires.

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

## Transport bridge (Part 9 P9-1)

`goat2-pen-rs` (this folder's `Cargo.toml`) is a small, FFI-shaped API over `crates/goat2-mobile-transport` (the
SchemaBinary codec with its 8 MiB cap, the S2 acknowledgements and the client's grant check). Every call takes and
returns plain values, so it can join the FFI library above without glue. It builds and is tested in the Cargo
workspace (`cargo test -p goat2-pen-rs`). Until it is linked, the phone uses the Go Pen bridge
(`modules/goat-pen/go/socket.go`), which speaks the same SchemaBinary v1 frames, and
`src/connection/transportNegotiation.ts` offers SchemaBinary only when the native module exposes `offerSchemaBinary`
and `sendSchemaBinary`.
