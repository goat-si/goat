# P12 linking slice: goat-pen-rs linked into the iOS and Android app builds

Lane: PRD Part 12 linking slice for P12-8 (client core FFI), P12-9 (socket ingress) and P12-15 (conversation cache).
Base: `origin/goat2` @ `8829770dfd`. Class: **C4** (native link of a new library next to expo-sqlite, release build
scripts, Play 16 KB requirement). Merge authority: none (Ready PR, `merge=false`; the coordinator merges after the
`20261213.1` cut).

## Goal

`apps/mobile/modules/goat-pen-rs` is autolinked by Expo on iOS and Android, so `crates/goat2-client-ffi`
(`release-mobile`) and its Swift and Kotlin bridges ship in release builds and the opt-in flags
`mobile.clientCore` and `mobile.conversationCache` find their native modules. The default launch is unchanged: both
flags keep their safe values (`"rn"`, `"off"`) with the crash-loop guard, and no Rust code runs at launch.

## Facts this plan rests on (observed at the base)

- goat-pen-rs has no `expo-module.config.json`, podspec or Gradle wiring; nothing in JS routes a subscription to Rust
  yet (`mobile.clientCore` has no consumer; the routing slice is separate, README "Socket ingress").
- Toolchains (read-only probes, 2026-12-13): no machine in the mesh has an iOS or Android Rust target. The lane Mac has
  no Xcode, NDK or JDK; the coordinator's Mac has Xcode 27.2, CocoaPods 1.17 and NDK 27.1; the Linux build box has NDK
  27.1 and JDK 17. Adding targets is owner-only (AGENTS.md section 9).
- expo-sqlite (58.0.13) compiles its vendored SQLite 3.53.3 into the ExpoSQLite pod. Its functions are renamed
  `exsqlite3_*`, but three data symbols stay global: `_sqlite3_version`, `_sqlite3_temp_directory`,
  `_sqlite3_data_directory`. The Rust staticlib carries libsqlite3-sys 0.38.2's bundled SQLite 3.53.2 with all 285
  `_sqlite3*` symbols global.
- Linking the raw staticlib next to expo's SQLite fails: `ld: 3 duplicate symbols` (those three), observed on the lane
  Mac with the Swift smoke test (host Mach-O; the iOS linker is the same ld). Without the fix every iOS app link that
  includes goat-pen-rs fails.
- `release-mobile` staticlib members are Mach-O objects with an embedded `__LLVM,__bitcode` section (thin LTO, LLVM 22);
  Apple's `nm` cannot read them ("Unknown attribute kind"). `ld -r` drops that section.
- `ld -r -all_load` loses `MH_SUBSECTIONS_VIA_SYMBOLS` (100 compiler-builtins assembly members lack it), which would stop
  Xcode from dead-stripping inside the object. A rooted prelink keeps it.
- Expo autolinking 58: `use_expo_modules!(exclude: [...])` in the Podfile and `expoAutolinking.exclude` in
  settings.gradle drop a module; local modules without package.json are named by folder (`goat-pen-rs`); goat-pen's
  Gradle project is `goat-mobile-pen-native`. The app ships four Android ABIs (`armeabi-v7a,arm64-v8a,x86,x86_64`).
- JNA 5.17.0 (already the module's dependency) carries the 16 KB fixes for `libjnidispatch.so`.

## Plan

### 1. iOS: one prelinked static framework

`scripts/build-goat-pen-rs.sh ios` (macOS with Xcode, Rust targets `aarch64-apple-ios` and `aarch64-apple-ios-sim`):

1. Bindings from the host build (`generate-bindings.sh`), then `cargo build --locked -p goat2-client-ffi --profile
   release-mobile --target <t>` with `IPHONEOS_DEPLOYMENT_TARGET=18.0` (the app's target; the cc-built SQLite follows it).
2. Rooted prelink per slice: a generated C object that references the 197 functions `GoatClientCoreFFI.h` declares
   (hidden array), then `xcrun ld -r -arch arm64 -platform_version ios|ios-simulator 18.0 <sdk>
   -exported_symbols_list exports.txt roots.o libgoat2_client_ffi.a`. Only `_uniffi_goat2_client_ffi_*` and
   `_ffi_goat2_client_ffi_*` stay global; Rust's SQLite, std and compiler-builtins become local, and Rust's SQLite calls
   resolve inside the object.
3. Verify each slice (fail the build otherwise): the global defined set is exactly the header's 197 functions, no
   undefined `_uniffi`/`_ffi`/`_sqlite3` symbol, no `__LLVM` segment, `MH_SUBSECTIONS_VIA_SYMBOLS` set.
4. Package `GoatClientCoreFFI.framework` (static archive, header, `module.modulemap`, Info.plist) per slice, then
   `xcodebuild -create-xcframework` into `ios/Vendor/GoatClientCoreFFI.xcframework` (the GoatPen.xcframework pattern
   GoatPenNative already uses with `import GoatPen`), and a stamp with the source fingerprint.

`GoatPenRs.podspec`: iOS 18.0, `ios/*.swift` + `generated/GoatClientCore.swift`, the xcframework, dependencies
ExpoModulesCore, GoatPenNative (`NativeFrameSink`) and GoatNativeControls (`NativeSuspension`), simulator x86_64
excluded (arm64 slice only, as GhosttyKit). It raises a clear error if the artifacts are missing.

### 2. Android: per-ABI .so with 16 KB pages

`scripts/build-goat-pen-rs.sh android` (NDK from `ANDROID_NDK_HOME` or `ANDROID_HOME/ndk/<newest>`, Rust targets for
the four ABIs): `cargo build --locked --profile release-mobile --target <t>` with the NDK's `<t>24-clang` as linker and
C compiler, `llvm-ar`, and `-C link-arg=-Wl,-z,max-page-size=16384` (`RUSTFLAGS` cleared so the per-target flags
apply). Copy to `android/src/main/jniLibs/<abi>/`. Verify (fail otherwise): every 64-bit ELF has `p_align >= 0x4000`
on every `PT_LOAD` (a Node ELF reader, no NDK needed to check), the dynamic symbol table exports the UniFFI functions
and no `sqlite3_*`. Stamp with the fingerprint and ABI list.

`android/build.gradle`: `implementation project(':goat-mobile-pen-native')` (NativeFrameSink, NativeSuspension), JNA
5.17.0 `@aar`, the generated Kotlin bindings, and a `preBuild` check that every ABI in `reactNativeArchitectures`
has its `.so`.

### 3. Link decision: linked when ready, skipped with a warning otherwise

`scripts/link-state.cjs` (one implementation, used by the prebuild plugin, both release scripts and the tests):

- Source fingerprint: sha256 over the tracked and untracked (not ignored) files of goat2-client-ffi, -core, -cache,
  -markdown, root `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml` and the module's build scripts. A test checks the
  crate list against `cargo metadata` path dependencies.
- State per platform: artifacts present and their stamp matches the fingerprint -> ready; otherwise missing or stale.
- Mode: `GOAT_MOBILE_LINK_PEN_RS` unset/`auto` -> link when ready, else leave goat-pen-rs out with a warning naming the
  build command (coordinator's rule: release builds must not hard-fail while the Rust targets are absent);
  `GOAT_MOBILE_LINK_PEN_RS=1` or `GOAT_MOBILE_REQUIRE_PEN_RS=1` -> missing or stale artifacts fail the build;
  `GOAT_MOBILE_LINK_PEN_RS=0` -> always left out.
- `plugins/withGoatPenRs.cjs` applies it at prebuild: the Podfile's `use_expo_modules!` gets `exclude: ['goat-pen-rs']`,
  settings.gradle gets `expoAutolinking.exclude = ['goat-pen-rs']` before `useExpoModules()`; an anchor that is not
  found fails the prebuild.

### 4. Release scripts

- `scripts/mobile-testflight.ts` (TestFlight and `--simulator`): before prebuild, decide; in auto or required mode with
  stale or missing artifacts and the iOS targets plus Xcode present, run `build-goat-pen-rs.sh ios`; with the targets
  absent, auto skips with the warning and required fails with the owner command. `--dry-run` prints the decision.
- `scripts/android-build.sh` (Android Beta APKs on the Linux build box): the same for `android`, then the 16 KB check on
  every `.so` in the produced APKs (fails on `libgoat2_client_ffi.so`; reports the others, e.g. `libgojni.so` of #5590,
  as warnings), and the jniLibs are removed in its cleanup like the Pen AAR.

### 5. Default boot

`GoatPenRsModule` (Swift, Kotlin) creates `GoatClientCoreSockets` on the first `attachSocket`, not in `OnCreate`: a
linked build with `mobile.clientCore = "rn"` loads no Rust code at launch (Kotlin's default `EngineConfig` argument
would load the library through JNA in `OnCreate`). `GoatConversationCacheModule` already builds its host only on
`start` (flag `"on"`). JS needs no change: `conversationCacheInBuild()` now finds the module, so Settings > Storage
shows the "Conversation cache" switch; there is no `mobile.clientCore` switch until the routing slice gives `"rust"` a
consumer (a switch now would be a dead control).

### 6. Docs

This entry, the goat-pen-rs README (linking section), `docs/operations/mobile-testflight-goat2.md` (artifacts, modes,
the owner's `rustup target add` commands).

## Acceptance criteria and proofs

| # | Criterion | Proof |
|---|---|---|
| 1 | Prelink hides SQLite: 197 globals, 0 undefined sqlite/uniffi, no bitcode, subsections kept | `build-goat-pen-rs.sh check-host` on the host Mach-O `release-mobile` staticlib (same ld, same steps as the iOS slices) |
| 2 | Zero duplicate symbols next to expo-sqlite; RED without the prelink | `check-host`: Swift 6 smoke linked statically with expo's vendored SQLite and an expo-like caller: raw staticlib -> 3 duplicate symbols (control), prelinked -> links and runs (50 cache cycles) |
| 3 | Bindings deterministic, Swift smoke | `generate-bindings.sh --check` |
| 4 | 16 KB gate | ELF reader tests (aligned, 4 KB, 32-bit, non-ELF) |
| 5 | Link decision matrix and plugin edits | `link-state.test.ts`, `withGoatPenRs.test.mjs`, `mobile-testflight.test.ts` |
| 6 | Autolinking finds goat-pen-rs and drops it when excluded | `expo-modules-autolinking resolve` for apple and android, with and without `--exclude goat-pen-rs` |
| 7 | Gates | `pnpm -r typecheck`, `pnpm --filter @goat/mobile test`, `pnpm check:i18n`, `pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts origin/goat2`, `cargo test -p goat2-client-ffi` |

NOT RUN expected (owner-only toolchains): iOS target builds, `pod install` and the Xcode Release build with the
xcframework; Android target builds, Gradle build and `readelf` on a real APK; Release Hermes simulator run (coordinator's
simulator lane).
