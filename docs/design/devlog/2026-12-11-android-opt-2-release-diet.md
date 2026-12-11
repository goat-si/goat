# Android-Opt-2: release cold start, APK diet, stripped Go binds, smaller terminal scrollback, async terminal fonts

## Goal
Make Android release builds smaller and faster to start: R8 code shrinking and resource shrinking, ART baseline
profiles installed on sideloaded APKs, one APK per ABI for direct release APKs, Go binds without symbol tables,
2 MiB native scrollback per terminal, and terminal fonts loaded off the UI thread.

## Baseline & Audit Evidence
Baseline: origin/goat2 96178d5f2f (includes #5213 Android-Opt-1). Read at that commit:

- `apps/mobile/app.config.ts`: `expo-build-properties` sets `minSdkVersion: 24` and two R8 rules, but neither
  `enableMinifyInReleaseBuilds` nor `enableShrinkResourcesInReleaseBuilds`, so release builds run without R8.
- No `androidx.profileinstaller` dependency is declared, and no ABI splits: every APK carries all four ABIs.
- `apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh` binds with only the channel `-X` flag (Go symbol
  table and DWARF kept) and `-androidapi=23` while the app's minSdkVersion is 24.
- `goat_terminal_jni.cpp`: `kMaxScrollbackBytes = 10'000'000`.
- `TerminalCanvasView.kt`: the first canvas decodes both Meslo fonts (5.0 MB of .ttf) with
  `Typeface.createFromAsset` on the UI thread during construction.

## Decisions
- ABI splits turn on only when every requested build task (assemble/install/bundle) is an `assemble*Release` or
  `install*Release` task, outside EAS (`EAS_BUILD`), without `-PuniversalBundle`. `bundleRelease` stays
  universal (Play splits the AAB), and so do debug and dev-client builds and a mixed release+debug call; EAS uploads a
  single artifact, so EAS APKs stay universal too. `expo run:android` already picks the APK for the device ABI
  (`resolveInstallApkNameAsync`). The ABI list follows `reactNativeArchitectures`.
- `android-profiles/baseline-prof.txt` and `startup-prof.txt` are copied to
  `app/src/main/baseline-prof.txt` and `app/src/main/baselineProfiles/startup-prof.txt` when present. The
  repository ships no app profile yet: a real one must be recorded on a device (Open Gap 2). Without one,
  profileinstaller still installs the AndroidX libraries' profiles that AGP merges into the APK. A copy whose source is
  gone is removed on the next prebuild (android/ is generated and gitignored).
- R8 keeps: the Pen AAR is a raw file dependency, so `go.**`, `mobile.**` and `penbridge.**` are kept
  explicitly; `GhosttyBridge`'s native methods are kept (their JNI symbols name the class). Resource shrinking keeps
  the JS image drawables because Expo's embed step writes `raw/keep.xml` for them (`persistMetroAssets`).
- libghostty's `max_scrollback` counts bytes (its header says lines, the library sizes pages in bytes, about
  8 bytes per cell). 2 MiB keeps a few thousand lines at phone widths, not 20,000.
- Fonts: `TerminalFontLoaderCore` (Android-free, JVM-tested) loads once on one background thread and calls
  listeners on the main looper; a failed load keeps system monospace without retrying. The canvas starts with monospace
  and re-measures its cells when Meslo arrives, so the first terminal may resize once right after opening; later
  terminals get Meslo at once. The bold file's italic stays `Typeface.create(bold, ITALIC)`: BOLD would add 300 to
  its weight-700 base and fake-bold it again.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_android-opt-2 | Android-Opt-2 lane | this entry | on origin/goat2 96178d5f2f; tip in the lane report (2026-12-11) |

## Verification Proofs
Observed on the branch, 2026-12-11:
- RED first: the plugin test failed (module missing), the build script test failed on `-androidapi=24` and
  `-s -w`, the scrollback and font wiring checks failed, and `TerminalFontLoaderTest` did not compile
  (`TerminalFontLoaderCore` missing). All pass now.
- `build-pen-mobile.test.ts` runs the real script against a scratch tree with fake go, gomobile and uname: Android and
  iOS binds get `-s -w` (plus the Dev `-X` flag), `go test` keeps only the channel flag.
- The plugin applied to Expo 58's real template `android/app/build.gradle` (from `expo/template.tgz`) finds both
  anchors and is idempotent.
- Kotlin 2.1 standalone compiler + JUnit 4.13.2: TerminalFontLoaderTest 6, TerminalFrameTest, TerminalMemoryTrimTest,
  TerminalOutputBufferTest, TerminalRenderSchedulerTest -> 15 tests pass against the Android 14 framework jar
  (Robolectric android-all 14). Type check of every goat-terminal Android file except GoatTerminalModule (compile-only
  stand-ins for AppContext, ExpoView, EventDispatcher) -> ok.
- `pnpm -r typecheck` (NODE_OPTIONS=--max-old-space-size=8192) -> exit 0; `pnpm check:ratchets` -> pass;
  `pnpm check:parity` -> 0 findings; `pnpm check:i18n` -> 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `apps/mobile` full suite (`vp test run --project unit --project react`) -> 954 files, 8808 passed, 1 skipped.
- Independent review (gpt-6.1-terra, high): no P0/P1; two P2 (mixed release+debug task sets enabled splits, removed
  profiles stayed in a non-clean prebuild) fixed in the follow-up commit with tests.

NOT RUN: Gradle release build (no Android SDK or gomobile on the host), so R8/resource shrinking, the ABI split output
and the gomobile AAR keep rules are not proven in a real APK; the goat-terminal Robolectric tests; Android device or
emulator runs, cold-start timing and APK size before/after; the iOS simulator screenshot the PR Evidence check expects
for apps/mobile changes (no Xcode on the host).

## Open Gaps
1. Release build on lidge (P1 to land): `scripts/android-build.sh assembleRelease` with APP_VARIANT=production; check
   four per-ABI APKs and no universal APK, `bundleRelease` still one universal AAB, the app starts, pairs, opens a
   terminal (Meslo appears) and a Pen session works under R8 (no missing-class crash), and compare APK sizes.
2. Record an app baseline/startup profile with Macrobenchmark on a device into `apps/mobile/android-profiles/`.
3. PR Evidence screenshot from a Mac (GOAT Dev iPhone, Hermes build of the head).
