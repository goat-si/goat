# goat-pen-rs: native builds of the Rust client core

Builds [`crates/goat2-client-ffi`](../../crates/goat2-client-ffi) (the client core, Pen 2 transport and services, and the
conversation cache) for the native apps: an xcframework for `apps/mobile-ios`, `.so` libraries for `apps/mobile-android`, and
the Swift and Kotlin UniFFI bindings for both. Until 2026-12-23 these scripts lived in the React Native app
(`apps/mobile/modules/goat-pen-rs`); that app is archived at tag `archive-rn-mobile-legacy-20261223`.

## Build

```sh
native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios         # macOS + Xcode, Rust aarch64-apple-ios(-sim)
native/goat-pen-rs/scripts/build-goat-pen-rs.sh macos       # only the Apple silicon macOS slice, for swift test
native/goat-pen-rs/scripts/build-goat-pen-rs.sh android     # NDK 27.1.12297006, four Android targets
native/goat-pen-rs/scripts/build-goat-pen-rs.sh check-host  # the iOS link steps on this Mac's own target
native/goat-pen-rs/scripts/build-goat-pen-rs.sh preflight ios|macos|android   # exit 3 (and why) when this machine cannot
apps/mobile-ios/scripts/sync-goat-client-core.sh            # copy ios/Vendor into apps/mobile-ios/Vendor
```

The Android library `native/android/libs/goat-pen-core` reads `android/bindings` and `android/src/main/jniLibs` here directly.
The Rust targets and the NDK are owner installs (`AGENTS.md` section 9).

Every artifact is git-ignored (`ios/Vendor/`, `android/src/main/jniLibs/`, `android/bindings/`, `generated/`). A build stamps them
with the fingerprint of the sources (`scripts/link-state.cjs`: the FFI crate, every workspace crate it depends on, the root
manifests, the toolchain file and these scripts) and with the hash of each file. The bindings are copied next to the library
they were generated with, because UniFFI's checksum check stops the app when the two differ.
`node native/goat-pen-rs/scripts/link-state.cjs status ios|android` names a missing file or a stale fingerprint.

## Bindings only

```sh
native/goat-pen-rs/scripts/generate-bindings.sh          # -> generated/
native/goat-pen-rs/scripts/generate-bindings.sh --check  # + determinism, staticlib exports, Swift 6 smoke test
native/goat-pen-rs/scripts/test-kotlin-ffi.sh            # the Kotlin bindings against a host library
native/goat-pen-rs/scripts/check-apple-deps.sh           # the locked FFI dependencies, on any build host
```

Bindings come from the workspace's pinned `uniffi-bindgen` and a host debug build. App builds use the `release-mobile` profile
(`opt-level = "s"`, thin LTO, `panic = "unwind"`, which UniFFI needs to turn a Rust panic into a Swift or Kotlin error). Use the
package-scoped commands of the scripts: a workspace build can unify features with other clients.

## Linking

- **iOS:** one static library per slice, prelinked with `ld -r` so that only the functions `GoatClientCoreFFI.h` declares are
  global. Rust's std, compiler-builtins and the bundled SQLite become local symbols, so they cannot clash with another copy
  in the app. The build fails when a slice exports anything else, leaves a UniFFI or SQLite symbol undefined, carries LLVM
  bitcode or loses `MH_SUBSECTIONS_VIA_SYMBOLS`.
- **iOS crash symbols:** the library becomes part of the app's binary, so the app's dSYM covers it. It has Rust file names and lines when Xcode
  archives on the Mac that built the core, and function names otherwise. A static framework would leave a placeholder binary in the app that
  never has a dSYM. `apps/mobile-ios/scripts/check-archive-symbols.sh <archive>` checks an archive before the upload.
- **Android:** `libgoat2_client_ffi.so` for `armeabi-v7a`, `arm64-v8a`, `x86` and `x86_64` (`GOAT_PEN_RS_ANDROID_ABIS` narrows it), linked
  with `-z max-page-size=16384`. The build fails unless every 64-bit library has 16 KB `PT_LOAD` alignment
  (`scripts/elf-page-align.cjs`), exports the UniFFI functions and exports no `sqlite3_*`.

## Tests

`node --test native/goat-pen-rs/scripts/*.test.ts` covers the fingerprint, the alignment reader and the smoke-test sources, and
runs in the Repo Hygiene job. `ios/tests/` holds the Swift smoke sources and `tests/kotlin/` the Kotlin ones.
