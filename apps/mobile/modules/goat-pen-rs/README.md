# goat-pen-rs: mobile Rust transport bridge (scaffolding)

Part 9 slice P9-1. This folder holds the Rust side of the phone's future transport bridge: a small,
FFI-shaped API over `crates/goat2-mobile-transport` (the SchemaBinary codec with its 8 MiB cap, the S2
acknowledgements and the client's grant check). Every call takes and returns plain values (bytes,
strings, integers, flat records and one error enum with a WebSocket close code), so a UniFFI binding can
expose it to Swift and Kotlin without glue.

State today:

- The crate builds and is tested in the Cargo workspace (`cargo test -p goat2-pen-rs`).
- It is not linked into the app yet. There is deliberately no `expo-module.config.json` here: Expo
  autolinking would otherwise try to build native code that does not exist. The binding (UniFFI, a new
  dependency that needs approval) and the iOS/Android build of a static library come in a later slice.
- Until then the phone uses the Go Pen bridge (`modules/goat-pen/go/socket.go`), which speaks the same
  SchemaBinary v1 frames, and `src/connection/transportNegotiation.ts` offers SchemaBinary only when the
  native module exposes `offerSchemaBinary` and `sendSchemaBinary`.
