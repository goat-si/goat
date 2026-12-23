# 3D bot face: the Rust engine and its FFI (lane F2)

Contract: `docs/design/2026-12-23-bot-face-3d-prd.md`, sections 4.1, 4.2 and 6. Branch `feat/bot-face-3d-rust`. It
merges after lane F1 (`feat/bot-face-3d-ts`), which owns the rig file and the golden files.

## What is here

- `crates/goat2-bot-face`: `FaceEngine` for GOAT and the 16 member shapes, and `advance_face`, which picks the face
  state. `scripts/client-parity-pairs.json` lists which
  Rust and TypeScript files mirror each other, and `pnpm check:parity` holds them to the golden files.
- `crates/goat2-client-ffi/src/bot_face_ffi.rs`: `BotFaceEngine`, `bot_face_rest`, `bot_face_size_rule`,
  `bot_face_advance_state` and `bot_face_reading_until` for Swift and Kotlin.

## Decisions

- `step` is the one call per display frame: it advances, gives the picture and says how long the face rests. When the
  picture is the one it gave last, it gives none. The separate calls of section 4.2 stay beside it.
- Outlines cross the FFI as packed bytes, one list of points and one of contours for all layers. UniFFI copies a byte
  array in one piece. A `Vec<f32>` becomes one boxed object per number in Kotlin and is read one by one in Swift.
- `bot_face_rest` gives the still picture without an engine. It does not depend on the size or the bot, so an app can
  keep it by shape and state.
- An unknown shape draws the squircle, the shape `derive_bot_face` falls back to.
- The state function takes task counts. `goatBotFaceTasks` reads version 1 task chips, which the native apps do not
  hold. They count worker cards, as `apps/web/src/face/faceShell.ts` does.
- Limits the TypeScript engine does not have: one `advance` adds at most about 30 years, and one `drag_by` at most one
  million px. They keep the clock and the pose finite for any number a client passes.

## Checks

Run on Linux in debug builds.

- `cargo test -p goat2-bot-face`: every case of both golden files, at most 0.0005 units and 0.0005 degrees apart. Two
  simulated minutes of every state in all 17 faces, the rest shares of section 4.5, moves cut short at any moment, calls
  in random order, and numbers that make no sense.
- `cargo test -p goat2-client-ffi --lib bot_face` and `--test bindgen`.
- Clippy with warnings denied for both crates, `pnpm check:parity`, and `python3 scripts/check-layers.py --manifests`.

NOT RUN: the time of a step and a frame in a release build. `cargo run --release -p goat2-bot-face --example frame_time`
prints it.

NOT RUN: the time across the FFI on a phone, and the Swift and Kotlin bindings inside the apps. The machine this was built on does not pass `scripts/dev-machine-check.sh`, so it makes no release builds.

## Library size (branch `fix/bot-face-rig-tables`)

The first version embedded the rig as JSON and parsed it at run time. The Android lane measured what that adds to the
installed, stripped library, against a limit of 150 KB per ABI: 246,424 bytes on armeabi-v7a, 325,512 on arm64-v8a,
418,552 on x86 and 383,440 on x86_64. Most of it was the parser.

- `build.rs` now writes the rig as constants of the types in `src/rig.rs`. The JSON file stays the one source. A field
  that is new, missing or of another kind, an unknown name, a list of the wrong length, or a number with over three
  decimals fails the build.
- Outlines are thousandths in 16 bits and tracks thousandths in 32 bits. Every number of the file is a whole number of
  thousandths, and dividing by 1000 gives the very number the parser read. Pictures are the same to the last bit.
- Lists are a start and a count in a few flat tables. The only pointers left are the 16 shape names.
- The tables take 22,802 bytes. The JSON text took 54,441.
- The crate has no run-time dependency. `serde` and `serde_json` serve `build.rs` and the tests.

The Android lane measured the result with the real build script, as commit `bba3260d35` against `f583d51bff` without the
engine. Later commits of the branch leave the generated tables byte-identical and change no other shipped code.

| ABI | Before, bytes | After, bytes |
|---|---|---|
| armeabi-v7a | 246,424 | 85,312 |
| arm64-v8a | 325,512 | 101,448 |
| x86 | 418,552 | 122,304 |
| x86_64 | 383,440 | 111,440 |

Compressed with `gzip -9`, the growth is 44 to 57 KB.
