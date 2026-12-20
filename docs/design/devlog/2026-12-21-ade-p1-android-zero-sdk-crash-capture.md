# Zero-SDK Native Android Crash Capture & Opt-In Bounded Store

## Goal
Add a zero-SDK, privacy-first local crash capture subsystem to `apps/mobile-android` with zero new third-party dependencies and zero UI surface changes:
- Bounded atomic local ring store (`noBackupFilesDir/crash-reports`, fallback `cacheDir/crash-reports`, excluded from Android Auto Backup and D2D transfer) retaining at most 5 crash reports (`<= 64 KiB` UTF-8 JSON each) with corruption-resilient reads.
- Redaction-first capture via a chaining `Thread.UncaughtExceptionHandler` (always delegating to the prior handler in `finally`) and API 30+ `ActivityManager.getHistoricalProcessExitReasons` collection for prior process crashes, native crashes, ANRs, and foreground/visible low-memory kills.
- Strict opt-in export gate (`optIn = false` by default), metadata-only `listPendingReports()`, opt-in-gated `exportRedactedReport()`, full reverse state `clearAllReports()`, and failure-isolated zero-disk-I/O installation in `GoatNativeApplication.onCreate`.

## Baseline & Audit Evidence
- **Baseline**: `origin/goat2` at `a80e8006e` (2026-12-20).
- **Inspected files** (observed from reading code at `a80e8006e`):
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/GoatNativeApplication.kt:150-163` — defers disk I/O off the main thread during `onCreate()`.
  - `apps/mobile-android/app/src/main/res/xml/backup_rules.xml:1-17` and `apps/mobile-android/app/src/main/res/xml/data_extraction_rules.xml:1-29` — explicit Auto Backup and Cloud/D2D exclusions enforced by `GoatCutoverConfigAndAppTest.kt:195-221`.
  - `apps/mobile-android/app/src/main/java/si/goat/mobile/features/settingssuite/SettingsDiagnosticsCrashSource.kt:36-62` — existing read-only API 30+ exit-info view for Settings Diagnostics; left untouched alongside all Compose UI screens.
  - `apps/mobile-android/app/build.gradle.kts:98` — `minSdk = 24`, `compileSdk = 36`, `targetSdk = 36`.
- **Phase A (Pre-Build Design Audit / A-Gate)**: Independent read-only review returned `APPROVE_WITH_CHANGES` with 3 P0 and 6 P1 items (API 24–25 `java.nio.file.*` guard, zero main-thread disk I/O in `onCreate()`/`install()`, report-ID allowlist & canonical-path/symlink containment, linear-time PEM & GOAT secret-key redaction, metadata-only `listPendingReports()` boundary, OOM/SOE & UTF-8 surrogate-safe 64 KiB JSON budget, bounded 16 KiB `traceInputStream` + binary tombstone detection, watermark & 10s uncaught deduplication, R8-safe explicit `CrashKind.wireName`). All incorporated in Phase B.

## Decisions
1. **Zero dependencies and untouched `proguard-rules.pro`**: Serializes crash JSON with Android's built-in `org.json.JSONObject` and explicit `CrashKind.wireName` mapping so no third-party SDKs or ProGuard keep-rule edits are needed.
2. **Zero main-thread cold-start I/O**: `AtomicBoundedCrashStore`, `SharedPreferencesCrashOptInStore`, `SharedPreferencesExitWatermarkStore`, and `AndroidProcessExitReasonProvider` resolve directories, preferences, and `ActivityManager` lazily on first use; `GoatNativeApplication.onCreate` runs `crashCaptureManager.install()` strictly in-memory inside `runCatching` and dispatches `collectHistoricalProcessExits()` on `Dispatchers.IO`.
3. **Strict opt-in boundary**: `listPendingReports()` returns metadata-only `CrashReportSummary` records; full redacted payloads exit exclusively through `exportRedactedReport()`, which returns `CrashExportResult.OptInRequired` whenever `isOptedIn() == false` (default) and re-redacts before returning.
4. **OOM/SOE-safe delegation & API 24–36 compatibility**: `GoatUncaughtExceptionHandler.uncaughtException` keeps `ThreadLocal.get()`/`set()` inside `try` and guards `remove()` in `finally` before delegating to `previousHandler`; `AtomicBoundedCrashStore` isolates `java.nio.file.Files` behind `@RequiresApi(Build.VERSION_CODES.O)` with API 21+ `Os.rename` and `Os.lstat` fallbacks; `AndroidProcessExitReasonProvider` isolates `ApplicationExitInfo` behind `@RequiresApi(Build.VERSION_CODES.R)`.
5. **No UI changes**: Kept `SettingsDiagnosticsScreen.kt` and all Compose UI files untouched to isolate backend lifecycle, atomic storage, redaction, and export plumbing cleanly.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ade-android-zero-sdk-crash-capture` | `ade-p1-android-crash-capture` | `apps/mobile-android` (`si.goat.mobile.crash.*`, `GoatNativeApplication.kt`, backup/extraction XML, JVM/Robolectric tests) + devlog | `0ed542b08` (feat), `e4be7cf2f` (C-Gate P1/P2 hardening), devlog tip (2026-12-20) |

## Verification Proofs
- **Fail-first RED proof (observed now, pre-implementation)**:
  - `./gradlew :app:testPreviewDebugUnitTest --tests "si.goat.mobile.crash.*" --no-daemon --console=plain` -> exit 1 (`compilePreviewDebugUnitTestKotlin FAILED`, unresolved `si.goat.mobile.crash.*` symbols).
- **Focused Gradle JVM & Robolectric unit tests (observed now, on `e4be7cf2f`)**:
  - `./gradlew :app:testPreviewDebugUnitTest --tests "si.goat.mobile.crash.*" --tests "si.goat.mobile.GoatCutoverConfigAndAppTest" --tests "si.goat.mobile.AndroidPerfAColdStartAndTrimTest" --tests "si.goat.mobile.Wave12F2SystemTest" --no-daemon --console=plain` -> `BUILD SUCCESSFUL`, **44 tests, 0 skipped, 0 failures, 0 errors** (`CrashRedactorTest`: 5, `ZeroSdkCrashCaptureTest`: 10, `CrashCaptureApplicationIntegrationTest`: 3, `GoatCutoverConfigAndAppTest`: 6, `AndroidPerfAColdStartAndTrimTest`: 10, `Wave12F2SystemTest`: 10).
- **Discipline check (observed now, on `e4be7cf2f`)**:
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)` (exit 0).
- **Static ratchets (observed now, on `e4be7cf2f`)**:
  - `pnpm check:ratchets` -> exit 0 (all ratchets, unwired seams, perf guards, and linear-regex checks passed).
- **Independent C-Gate Audit (reported by independent read-only C-Gate auditor)**:
  - Round 1 on `0ed542b08`: `CHANGES_REQUESTED` (0 P0, 1 P1 OOM/SOE `ThreadLocal` delegation guard, 3 P2s: malformed PEM prefix shadowing, API 24–25 `Os.lstat` symlink check, lazy non-creating directory fallback).
  - Round 2 on `e4be7cf2f`: **`PASS`** (0 P0, 0 P1, 0 open P2).
- **NOT RUN**: Full multi-flavor Android test sweep (`:app:testDebugUnitTest`), release APK/AAB assembly (`assemblePreviewRelease`), and on-device/emulator instrumentation tests (scoped to focused JVM/Robolectric unit tests and static gates per lane instructions).

## Open Gaps
- P2: Optional future follow-up lane can wire an explicit user-facing opt-in toggle and export/clear controls in Settings Diagnostics UI once product copy and UI design are approved.
- P2: Run opt-in CI label (`ci:mobile`) when opening the PR to verify all channel flavors (`preview`, `dev`, `production`) end-to-end on hosted runners.
