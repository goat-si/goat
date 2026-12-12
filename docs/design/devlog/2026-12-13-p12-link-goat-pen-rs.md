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
excluded (arm64 slice only, as GhosttyKit). (Built: no raise on missing artifacts, see the P0 section below.)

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

## Audit (A gate)

Grok 4.7 (codex, xhigh), plan review at `acae4ae5a3`: **GO-with-fixes**, no P0, four P1. All taken:

| finding | resolution |
|---|---|
| P1 the generated module map is not a framework module; inside `Modules/` its header would not resolve, so `canImport(GoatClientCoreFFI)` fails; a `-fmodule-map-file` proof is not how CocoaPods imports | the framework carries its own `framework module GoatClientCoreFFI` map (header in `Headers/`, the generated `use` lines); `check-host` packages the host slice the same way and compiles the Swift 6 smoke test with `-F` only |
| P1 a source fingerprint does not pin the bindings to the library (UniFFI checksum `fatalError` at the first call) | the stamp records the sha256 of every generated file the platform compiles (Swift, header, module map; Kotlin), and the iOS slices' headers must equal the generated header; ready requires all of them |
| P1 auto mode must not swallow a failed Rust build | only the preflight (exit 3: no Rust targets, Xcode or NDK) may leave the module out; a build that starts and fails fails TestFlight and `android-build.sh` in every mode; the plugin lets the strict error out |
| P1 the plan did not name `expo-module.config.json` and the plugin registration; `armv7a` clang name; pin the NDK | both added (`apple.modules` both classes, `podspecPath`, `android.modules`; `plugins/withGoatPenRs.cjs` in `app.config.ts`); the build uses `armv7a-linux-androideabi24-clang` and only the app's NDK (`ndkVersion` from React Native, 27.1.12297006) |
| P2 the host control must fail unless the raw link fails with the duplicates | taken: `check-host` fails when the raw staticlib links |
| P2 `CARGO_ENCODED_RUSTFLAGS` outranks per-target flags | already unset with `RUSTFLAGS`; the ELF check is the backstop |
| P2 prove a Rust panic still unwinds after the personality routine became local | taken: `check-host` panic probe (an empty `EngineConfig` buffer makes the argument lift panic; it comes back as status 2) |
| P2 both `OnCreate`s must stop building sockets | taken (Swift and Kotlin), guarded by `linking.test.ts` |
| P3 swift_version 6.0 to match ExpoModulesCore | kept `5.9` like GoatPenNative and GoatTerminalNative: the Expo glue has never been compiled, and Swift 5 mode accepts Swift 6-valid code while the bridges stay proven in Swift 6 by the smoke test |

## Build

| commit | layer |
|---|---|
| `7053794dae` | `expo-module.config.json`, `GoatPenRs.podspec`, Gradle wiring with `verifyGoatPenRsNativeLibs`, `scripts/build-goat-pen-rs.sh` (ios, android, check-host, preflight), `scripts/link-state.cjs`, `scripts/elf-page-align.cjs`, `plugins/withGoatPenRs.cjs`, release scripts, lazy socket table in both `GoatPenRsModule`s, tests |
| `367ce86dad`, `3b0675fd2e` | README "Linking", TestFlight runbook; the release decision moved to `scripts/lib/mobile-goat-pen-rs.ts` (ratchet: file length) |

Decisions made while building:

- `ld -r -all_load` lost `MH_SUBSECTIONS_VIA_SYMBOLS` (100 compiler-builtins assembly members lack it) and ld-prime refuses
  `-u`, so the prelink is rooted by a generated C object holding a hidden array of the 197 header functions: 6.5 MB per
  host slice with the flag kept, against 6.9 MB without it.
- `release-mobile` members embed LLVM 22 bitcode that Apple's `nm` cannot read, so the build only inspects the prelinked
  output (no bitcode) and takes the roots from the generated header, never from `nm` of the staticlib.
- The panic probe first used a non-UTF-8 `String`; UniFFI lifts `String` without a UTF-8 check, so it returned 0. An empty
  record buffer is a real lift failure.

## Verification (lane Mac, macOS 26, Rust 1.95, Swift 6.4 command line tools, Node 26.12.1) on `3b0675fd2e`

RED -> GREEN:

| Change | Proof | Without the change |
|---|---|---|
| iOS prelink | `build-goat-pen-rs.sh check-host`: the raw `release-mobile` staticlib linked next to expo-sqlite's vendored SQLite and a caller of it (as ExpoSQLite is) | `ld: 3 duplicate symbols`: `_sqlite3_temp_directory`, `_sqlite3_data_directory`, `_sqlite3_version` |
| no Rust at launch | `modules/goat-pen-rs/linking.test.ts` "runs no Rust code at launch" | fails against the base `GoatPenRsModule.swift`/`.kt` (`OnCreate` built `GoatClientCoreSockets`) |

- `build-goat-pen-rs.sh check-host`: exit 0. `verified: 197 global UniFFI functions, SQLite local, no bitcode`; panic probe: a Rust
  panic unwinds into UniFFI's catch (status 2); control: the raw staticlib fails with the three duplicates; the prelinked
  `GoatClientCoreFFI.framework`, imported with `-F` and linked with `-all_load` next to expo-sqlite, runs the Swift 6 smoke
  test (`expo-sqlite: SQLite 3.53.3 owns the global sqlite3_* symbols`, `smoke: conversation cache ok (50 cycles)`,
  `smoke: ok`).
- `generate-bindings.sh --check` (base, unchanged script): deterministic, 80 engine and 68 cache exports, Swift 6 smoke passes.
- Real `expo prebuild --clean --no-install --platform all` on this checkout (no artifacts): Podfile
  `use_expo_modules!(exclude: ['goat-pen-rs'])`, settings.gradle `expoAutolinking.exclude = ['goat-pen-rs']`, one warning per
  platform naming the build command; with `GOAT_MOBILE_REQUIRE_PEN_RS=1` prebuild fails "goat-pen-rs ios artifacts are not
  ready". `expo-modules-autolinking resolve` lists pod `GoatPenRs` (both module classes) and Gradle project `goat-pen-rs`, and
  drops them with `--exclude goat-pen-rs`. The generated `ios/` and `android/` were removed.
- `node scripts/mobile-testflight.ts --simulator --dry-run`: prints "goat-pen-rs left out of this build: no iOS SDK ..." then
  prebuild; with `GOAT_MOBILE_REQUIRE_PEN_RS=1` it fails before prebuild. `build-goat-pen-rs.sh preflight ios|android`: exit 3
  with the missing piece.
- Tests: `pnpm --filter @goat/mobile test` 1059 files, 9776 passed, 1 skipped, exit 0 (new: `link-state.test.ts` 7,
  `elf-page-align.test.ts` 4, `linking.test.ts` 3, `plugins/withGoatPenRs.test.mjs` 5). `node --test
  scripts/mobile-testflight.test.ts` 40 passed (5 new).
- Gates: `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0 (the first run caught `scripts/mobile-testflight.ts` at 1012
  lines; the decision moved to `scripts/lib/mobile-goat-pen-rs.ts`); `pnpm check:frontend --changed origin/goat2` exit 0;
  `pnpm check:i18n` 0 missing, 0 problems; `node scripts/check-discipline.ts origin/goat2` 0 findings; `shellcheck` clean on
  `build-goat-pen-rs.sh` (and `android-build.sh` apart from its existing SC1091 info).

NOT RUN: `build-goat-pen-rs.sh ios` and `android` (no machine has the Rust iOS or Android targets; owner-only install, commands
in the README), so no `pod install`, Xcode Release build, Gradle build, R8 run or `readelf` of a real APK with goat-pen-rs linked.
NOT RUN: Kotlin compile of the changed `GoatPenRsModule.kt` and the Swift compile of the Expo glue (`GoatPenRsModule.swift`,
`GoatConversationCacheModule.swift`) against ExpoModulesCore: they compile only when the module is linked.
NOT RUN: Release Hermes iOS Simulator boot of this head and its PR evidence screenshot (no Xcode on the lane Mac): handed to the
coordinator's simulator lane. With no artifacts the build leaves goat-pen-rs out, so that boot proves the default path.

## Post-build review (C gate), round 1 on `3b0675fd2e`

Grok 4.7 (codex, xhigh; the A-gate reviewer continued): **APPROVE**, every A-gate P1/P2 closed, no new P0/P1. Opus 5.5
(codex, xhigh): **APPROVE**, no P0/P1 (also read `ad4e3499f5`; it downloaded `jna-5.17.0.aar`: 64-bit `libjnidispatch.so`
`p_align` 0x4000). Rounds end here (no P0/P1); the P2/P3 below were taken before the PR:

| finding | resolution |
|---|---|
| P2 (Grok, Opus P3) an `attachSocket` racing `OnDestroy` could register an engine nobody detaches | `ad4e3499f5`: the attach runs under the module lock (Swift) / monitor (Kotlin); lock order module -> socket table -> `NativeFrameIngress`, never reversed |
| P2 (Grok) the APK check passed a linked build that packaged no Rust library | `ad4e3499f5`: with goat-pen-rs linked, every ABI in each APK must carry `libgoat2_client_ffi.so` |
| P2 (Opus) a prebuild without `--clean` kept an earlier exclude while strict mode passed | the plugin removes its own exclude when the decision is "link" (test: excluded template + link -> template) |
| P2 (Opus) `generate-bindings.sh` or `check-host` after a linking prebuild rewrote `generated/`, which the pod and Gradle compiled against the old library (UniFFI checksum crash in local builds) | the build copies the bindings next to the library (`ios/Vendor/GoatClientCore.swift`, `android/bindings/`), the podspec and Gradle compile those, and the stamp hashes every linked file (xcframework `Info.plist`, each slice's binary, header and module map, the Swift copy; the Kotlin copy and each `.so`); test: regenerating `generated/` keeps the pair ready, replacing one side is not ready |
| P3 (Opus) `pipefail` hid the "no UniFFI functions" message | `{ grep ... \|\| true; }` |
| P3 (Opus) stamp fingerprint taken after the build | taken before the build (`GOAT_PEN_RS_BUILD_FINGERPRINT`); a change during the build fails it |
| P3 (Opus) hardcoded `target/`; iOS kept `RUSTFLAGS` | every cargo call passes `--target-dir <worktree>/target` and drops `RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS` |
| P3 (Opus) AABs unchecked; the check folder left behind on failure | `base/lib/*` of every `.aab` is checked too; cleanup removes the folder and `android/bindings` |
| P3 (Opus) the plan -> prebuild settings hand-off untested | `goatPenRsPrebuildSettings` (`scripts/lib/mobile-goat-pen-rs.ts`) with a test |
| (Opus) AGENTS.md section 8 wants `ci:mobile` and a Release Hermes screenshot | the coordinator's brief for this slice is Fast CI only (no opt-in labels); the simulator boot and screenshot go to the coordinator's simulator lane (NOT RUN here) |

## Final verification on `e72efb6e06` (code head; later commits are this entry)

`pnpm --filter @goat/mobile test` 1059 files, 9777 passed, 1 skipped, exit 0; `node --test scripts/mobile-testflight.test.ts` 41
passed; `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `pnpm check:frontend --changed origin/goat2` exit 0; `pnpm
check:i18n` 0 missing, 0 problems; `node scripts/check-discipline.ts origin/goat2` 0 findings; `shellcheck` (build scripts,
`-x` for `android-build.sh`) exit 0; `build-goat-pen-rs.sh check-host` exit 0 (same output as above, under the system bash 3.2).
The NOT RUN lines above still apply.

## P0 from the coordinator's iOS simulator lane on `7592dd8879` (fixed before merge)

Reported: `expo prebuild --clean --platform ios` on a Mac with no Rust iOS targets printed the expected auto-skip warning, then
`pod install` failed: `Invalid GoatPenRs.podspec file: GoatPenRs: missing ios/Vendor/GoatClientCoreFFI.xcframework,
ios/Vendor/GoatClientCore.swift`, from the Podfile's `target "ExpoWidgetsTarget"` / `use_expo_modules_widgets!`.

Cause (read in expo-widgets 58.0.20 `scripts/autolinking.rb` and expo-modules-autolinking 58.0.13
`scripts/ios/autolinking_manager.rb`): `use_expo_modules_widgets!` builds an `Expo::AutolinkingManager` with no exclude to list
every module, and that constructor builds a `Package` (which evaluates the podspec) for each one before the method narrows the
widget target to expo, expo-widgets and @expo/ui. The podspec raised when the artifacts were missing, so every build that left
goat-pen-rs out failed there. Passing `exclude` to `use_expo_modules_widgets!` would not help: it overwrites `options[:exclude]` with
the modules it saw, which would then link goat-pen-rs into the extension.

Fix: the podspec no longer reads the file system; it is the same spec with or without artifacts. A before-compile script phase
(`scripts/check-ios-artifacts.sh`) fails a build that compiles the pod without them. The widget target keeps its own exclude.
RED -> GREEN: `linking.test.ts` "evaluates its podspec without the artifacts" (system Ruby, a recording `Pod::Spec` stub, a copy
of the module with no artifacts) fails on the `7592dd8879` podspec with the same `RuntimeError` at `GoatPenRs.podspec:9` and
passes now (macOS only: CocoaPods evaluates podspecs only there; the Linux CI runner has no Ruby). Also new: the script phase
check (missing -> exit 1 with the message, present -> 0, every platform) and `withGoatPenRs.test.mjs` with expo-widgets' own
`withPodsLinking`: the widget target keeps a bare `use_expo_modules_widgets!` for link and skip, the app target alone gets the
exclude. A real `expo prebuild --clean --no-install --platform ios` gives the reported Podfile shape (line 28 exclude, line 93
widget target).

NOT RUN here: `pod install` (no CocoaPods on the lane Mac): the coordinator's simulator lane re-runs prebuild, `pod install` and
the Release Hermes boot on the new head.
