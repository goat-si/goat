# Android Sideload In-App 1-Click APK Updater

## Goal

Enable 1-click in-app updates for sideloaded Android Beta APKs published to `goat-si/goat2-releases` with cryptographic SHA-256 and signing-certificate verification, while keeping Google Play AAB (`bundleRelease`) builds 100% policy-compliant with zero `android.permission.REQUEST_INSTALL_PACKAGES` declarations and zero sideload installer code linked.

## Baseline & Audit Evidence

- **Baseline commit:** `2a3a8a6916` (`origin/goat2`, 2026-12-14).
- **Observed release format (`goat-si/goat2-releases`):**
  - Tag pattern: `goat2-android-v0.1.0-beta.20261213.4` (mixed with desktop/host `goat2-v*` nightlies in the same repository).
  - Release body carries package ID, `versionName`, and numeric `versionCode` (`si.goat.goat2.mobile`, `versionCode 29952683`).
  - Assets ship one APK + GNU `sha256sum` sidecar per ABI: `arm64-v8a`, `armeabi-v7a`, `x86`, `x86_64`.
- **Dual A-Gate audit (2x Gemini 4 Neon, 2026-12-14):**
  - Caught LIFO `settings.gradle` ordering hazard with `apps/mobile/plugins/withGoatPenRs.cjs:28` (`expoAutolinking.exclude = ['goat-pen-rs']`), resolved by registering `withAndroidSelfUpdate.cjs` before `withGoatPenRs.cjs` and always stripping/re-inserting the additive exclude right before `expoAutolinking.useExpoModules()`.
  - Caught user-CA MITM exposure for GitHub hosts under `apps/mobile/plugins/withAndroidNetworkSecurityConfig.cjs:9-25`, resolved by pinning `api.github.com`, `github.com`, `objects.githubusercontent.com`, and `release-assets.githubusercontent.com` to system trust anchors and `cleartextTrafficPermitted="false"`.
  - Caught `apps/mobile/src/freezeGuard.test.ts` queue and registry requirements, resolved with a dedicated single-thread `moduleScope` executor and explicit `REVIEWED_NATIVE_ENTRIES` entries.
  - Caught `mobile-unsafe-dynamic-imports` ratchet, resolved by loading Expo via `loadExpo()` from `apps/mobile/src/native/lazyNativeModules.ts`.
  - Caught `per_page=20` starvation on shared `goat-si/goat2-releases`, resolved with `per_page=100` and bounded pagination (up to 3 pages).

## Decisions

1. **Build-flag isolation (`GOAT_ANDROID_SELF_UPDATE=1`, OFF by default):**
   - `apps/mobile/app.config.ts` captures `GOAT_ANDROID_SELF_UPDATE` before `loadRepoEnv()`, ignores values injected from `.env*` by `@expo/env` (`__EXPO_ENV_LOADED`), and refuses `EAS_BUILD=true` with `EAS_BUILD_PROFILE=production`.
   - When OFF (Play AAB default): `REQUEST_INSTALL_PACKAGES` is added to `android.blockedPermissions` (`tools:node="remove"`), `goat-android-updater` is excluded from Android autolinking in `settings.gradle`, `GoatApkUpdateFileProvider` and `res/xml/goat_updater_file_paths.xml` are omitted, and the native library manifest (`apps/mobile/modules/goat-android-updater/android/src/main/AndroidManifest.xml`) stays intentionally empty (`<manifest />`).
   - When ON (`GOAT_ANDROID_SELF_UPDATE=1`): `apps/mobile/plugins/withAndroidSelfUpdate.cjs` injects `REQUEST_INSTALL_PACKAGES`, registers the dedicated `GoatApkUpdateFileProvider` subclass scoped strictly to `<cache-path name="goat_apk_updates" path="goat-apk-updates/" />`, and installs a `:app`-scoped Gradle guard rejecting `bundle`, `bundleDebug`, `bundleRelease`, `sign*Bundle`, and `package*Bundle`.
2. **Fail-closed verification & TOCTOU defense (`apps/mobile/modules/goat-android-updater/`):**
   - Initial URLs are pinned to `https://github.com/goat-si/goat2-releases/releases/download/`; manual redirects (max 5 hops) enforce HTTPS, port 443, no userinfo, no path traversal (checked on raw URI path only so signed CDN query params with `%2F` pass), and host allowlist (`github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`).
   - Downloads stream to `.part` with byte caps (16 KiB `.sha256`, 512 MiB APK), verify GNU `sha256sum` format and constant-time SHA-256 (`MessageDigest.isEqual`), and verify APK `packageName`, `longVersionCode > installed`, and signing certificate SHA-256 before atomic rename.
   - `installVerifiedApk` accepts only a validated filename, enforces canonical directory containment, re-verifies SHA-256 and package signature under a shared `ReentrantLock` before launching `Intent.ACTION_VIEW`, and deletes corrupted/tampered files unconditionally.
3. **Resilient checker, UX state machine, and 9-locale i18n (`apps/mobile/src/features/updates/`):**
   - `androidReleaseChecker.ts` handles ETag (`If-None-Match` / 304), `X-RateLimit-Remaining`/`Retry-After` backoff, 12s timeouts, offline/background skipping, `versionCode` + SemVer comparison, and device `Build.SUPPORTED_ABIS` preference matching.
   - `androidApkUpdater.ts` + `AndroidApkUpdateCard.tsx` provide `AndroidApkUpdateBanner` and `AndroidApkUpdateRow` using GOAT 2 neutral tokens, `Progress`, `Button`, `SymbolView`, `UX-STATE-01` recovery states (progress, cancel, unknown-sources permission resume, retry on error), and 9-locale `useSafeGT` translations (`en`, `es`, `zh`, `pt-BR`, `fr`, `de`, `ja`, `ko`, `ru`).
   - `app-updates.ts` triggers non-blocking Android sideload launch/foreground checks lazily via dynamic `import("./androidApkUpdater")` independent of Expo OTA availability, keeping Frame-0 startup untouched.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat/3cc3979b` | Android APK updater lane | `apps/mobile/modules/goat-android-updater/**`, `apps/mobile/src/features/updates/**`, `apps/mobile/plugins/withAndroidSelfUpdate*`, `apps/mobile/plugins/withAndroidNetworkSecurityConfig*`, `apps/mobile/app.config.*`, `apps/mobile/src/freezeGuard.test.ts`, `apps/mobile/src/i18n/translations/*.json`, devlog | Working head (2026-12-14) |

## Verification Proofs

Observed now on current worktree head before commit:

- **Kotlin + Robolectric unit tests (SDK 24, 26, 33, 36):**
  - `GOAT_ANDROID_SELF_UPDATE=1 GOAT_MOBILE_LINK_PEN_RS=0 APP_VARIANT=production npx expo prebuild --clean --platform android --no-install && ./gradlew --no-daemon -Pandroid.builder.sdkDownload=false :goat-android-updater:testDebugUnitTest`
  - Result: `BUILD SUCCESSFUL` — 34/34 tests passed (`AbiSelectorTest`: 4, `ApkDownloadManagerTest`: 5, `ApkInstallerTest`: 16, `ApkUrlValidatorTest`: 3, `Sha256VerifierTest`: 6; 0 failures, 0 errors, 0 skipped).
- **Play AAB Gradle guard & merged Release manifest proof:**
  - With `GOAT_ANDROID_SELF_UPDATE=1`: `:app:bundleRelease --dry-run` failed as required with `Play AAB bundle tasks (:app:bundleRelease) must not be built with GOAT_ANDROID_SELF_UPDATE=1`; `:app:processReleaseMainManifest` succeeded and merged manifest contained `REQUEST_INSTALL_PACKAGES` and `GoatApkUpdateFileProvider`.
  - With `GOAT_ANDROID_SELF_UPDATE` unset (Play AAB default): `settings.gradle` excluded both `goat-pen-rs` and `goat-android-updater`, `:app:bundleRelease --dry-run` exited 0, `:app:processReleaseMainManifest` succeeded, and merged Release manifest contained **0 occurrences** of `REQUEST_INSTALL_PACKAGES`, `GoatApkUpdateFileProvider`, or `goatupdater.fileprovider`.
- **Mobile unit & invariant test suites:**
  - `pnpm --filter @goat/mobile exec vp test run --project unit src/features/updates/androidReleaseChecker.test.ts src/features/updates/androidApkUpdater.test.ts src/features/updates/app-updates.test.ts src/i18n/catalogs.test.ts src/reactCompilerCoverage.test.ts src/colorClassCoverage.test.ts src/startupModuleGraph.test.ts src/hermesRuntimeSafety.test.ts src/hermesBuiltins.test.ts src/freezeGuard.test.ts app.config.test.ts plugins/withAndroidSelfUpdate.test.mjs plugins/androidNetworkSecurity.test.mjs plugins/withAndroidEdgeToEdgeTheme.test.mjs plugins/withGoatPenRs.test.mjs`
  - Result: 15/15 test files passed, 2,121/2,121 tests passed (0 failures).
- **Static checks & typecheck:**
  - `pnpm -r typecheck`: exit 0 across all workspace packages.
  - `pnpm lint:oxlint`: 0 warnings, 0 errors across 12,341 files.
  - `pnpm check:i18n`: 9 languages, 0 missing keys, 0 problems.
  - `pnpm check:ratchets`: exit 0, all ratchets within ceiling.
  - Kotlin `detekt.yml` line/method limits: 0 lines > 120 chars, 0 methods > 80 lines across all 13 Kotlin files.
- **Dual C-Gate review (2x independent Gemini 4 Neon reviewers):**
  - Reviewer #1 (Security & Play Policy): Round 1 caught `@expo/env` `.env.local` leak and non-clean `settings.gradle` ordering; Round 2 caught redirect query-string `%2F` traversal regression; Final verdict: `PASS` (0 P0/P1/P2).
  - Reviewer #2 (Mobile Architecture, UX, i18n & Invariants): Round 1 caught `LongMethod` (> 80 lines) and `MaxLineLength` (> 120 chars); Round 2 verdict: `PASS` (0 P0/P1).
- `NOT RUN:` iOS Simulator Release boot/screenshot (`GOAT Dev iPhone`) and live Android device APK sideload UI tap (Linux build host has no macOS/iOS Simulator or physical Android handset attached).

## Open Gaps

1. **P2 — Settings/Home surface mounting:** `AndroidApkUpdateBanner` and `AndroidApkUpdateRow` are exported from `apps/mobile/src/features/updates/index.ts`; mounting them directly inside `SettingsAboutRouteScreen.tsx` / `HomeScreen.tsx` was intentionally deferred because `apps/mobile/src/features/settings/**` is outside this lane's owned scope.
2. **P2 — On-device sideload smoke:** Run an end-to-end 1-tap update test on a physical Android handset or emulator once a signed `GOAT_ANDROID_SELF_UPDATE=1` Beta APK is published to `goat-si/goat2-releases`.
