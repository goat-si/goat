# Zero-SDK Native iOS MetricKit & Crash Capture + Opt-In Bounded Store

## Goal
Implement the iOS Swift counterpart to the zero-SDK native mobile crash capture pipeline in `apps/mobile-ios` with zero third-party SDK dependencies and zero SwiftUI UI changes:
- **Bounded atomic iCloud-excluded local ring store (`AtomicBoundedCrashStore.swift`)**: Retains at most `5` most recent crash/hang diagnostics under `Library/Caches/CrashReports`, marking both the store directory and every persisted report file with `URLResourceValues.isExcludedFromBackup = true` (plus iOS `FileProtectionType.completeUntilFirstUserAuthentication`) before atomic publication, enforcing a `<= 64 KiB` UTF-8 JSON cap, strict `reportId` allowlisting (`^[A-Za-z0-9_-]{1,64}$`), POSIX `O_NOFOLLOW` / `O_CREAT | O_EXCL` / `lstat` / `fstat` symlink & containment guards, bounded reads, corrupt/oversized/mismatched-ID resilience, and full `clearAll()` reverse state.
- **Redaction-first linear-time scrubber (`CrashRedactor.swift`)**: Pre-compiled ICU patterns + single-pass linear PEM scanner scrubbing PEM private keys (closed, truncated, case-insensitive, malformed-prefix safe), URL credentials (`user:pass` and single-token, raw and JSON-escaped `\/`), secret query/fragment params (raw and percent-encoded), auth/cookie headers, `Bearer`/`Basic`/`Token`/`DPoP`/`ApiKey`, JWTs, prefixed API keys, structured JSON and key-value secrets (preserving benign `status code: 200`, Swift signatures like `TokenManager.refresh(code:)`, and strict idempotency), emails, `file://` / `file:\/\/\/` URIs, and local user/container paths (`/Users/...`, `/var/mobile/Containers/...`, `/private/var/containers/...`, etc.) while preserving crash stack frames and UTF-8 scalar boundaries.
- **Zero-SDK MetricKit subscriber & opt-in coordinator (`MetricKitCrashSubscriber.swift`, `CrashCaptureManager.swift`, `CrashOptInStore.swift`)**: Ingests `MXDiagnosticPayload` (`crashDiagnostics`, `hangDiagnostics`, `cpuExceptionDiagnostics`, `diskWriteExceptionDiagnostics`) via a pure-Swift `MetricKitRegistrationBackend` / `CrashDiagnosticIngesting` seam, defaults strictly to `optIn = false` (`UserDefaults`), exposes metadata-only `listPendingReports()`, opt-in-gated re-redacting `exportRedactedReport(id:)`, `clearAllReports()`, and failure-isolated zero-disk-I/O startup wiring in `GoatAppBootstrap` / `GoatAppDelegate`.

## Baseline & Audit Evidence
- **Baseline**: `origin/goat2` at `a80e8006e` (2026-12-20).
- **Inspected files** (observed at `a80e8006e`):
  - `apps/mobile-ios/Package.swift:62-101` — Swift 6.0 package (`GoatMobileiOSCore` auto-discovers `Sources/Diagnostics/**`, `GoatMobileiOSTests` auto-discovers `Tests/GoatMobileiOSTests/**`), `.enableUpcomingFeature("ExistentialAny")`, platforms `.iOS(.v18)` and `.macOS(.v15)`.
  - `apps/mobile-ios/project.yml:45-135` — XcodeGen app & unit-test targets depend on `GoatMobileiOSCore` and include `Tests/GoatMobileiOSTests` automatically; no `Package.swift` or `project.yml` edits required.
  - `.github/workflows/native-ios.yml:71-101` — macOS CI builds on `Xcode 27.2` with `swift build --build-tests -Xswiftc -warnings-as-errors`, `swift test`, and `xcodebuild build ... -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES`.
  - `apps/mobile-ios/Sources/App/GoatAppBootstrap.swift:541-577` — `prepareConversationCacheDirectory` sets `isExcludedFromBackup = true` and `#if os(iOS) || ...` `FileProtectionType.completeUntilFirstUserAuthentication`.
  - `apps/mobile-ios/Sources/App/GoatAppDelegate.swift:36-68` — `didFinishLaunchingWithOptions` startup seam.
  - `apps/mobile-ios/Tests/GoatMobileiOSTests/TrunkDateComparisonTests.swift:5-7` — documents macOS 27.2 / iOS 27 `Date.>=` / `Date.<=` thunk crash.
- **Phase A (Pre-Build Design & Scope Audit / A-Gate)**: Independent read-only review returned `APPROVE_WITH_CHANGES` (2 P0, 2 P1):
  - P0-1: Store/compare timestamps strictly as `Int64` epoch ms (avoid `Date.>=` / `Date.<=`).
  - P0-2: Dual-platform macOS 15 + iOS 18 guards (`#if os(iOS) ...` for `FileProtectionType`, omit `didReceive(_: [MXMetricPayload])`, nonisolated subscriber with dedicated `NSObject` proxy avoiding Obj-C `deinit` self-resurrection, `any` existentials, `#if canImport(Darwin) ... #elseif canImport(Glibc)`).
  - P1-1: Handle MetricKit `NSJSONSerialization` escaped slashes (`\/`), `/var/containers/` and `/private/var/containers/` paths, and full secret-family parity with `DiagnosticsRedactor`.
  - P1-2: TOCTOU-free POSIX `open(O_RDONLY | O_NOFOLLOW)` + `fstat` bounded reads and `open(O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o600)` + `fsync` + pre-rename `isExcludedFromBackup` / file protection + atomic `rename`.
  All incorporated in Phase B (`4aaab35ad`).

## Decisions
1. **Xcode 27.2 `-warnings-as-errors` deprecation isolation**: Public `MetricKitSubscriptionToken` and `MetricKitRegistrationBackend` stay 100% pure Swift without exposing `MXMetricManagerSubscriber`. All legacy `MX*` types (`MXMetricManager`, `MXDiagnosticPayload`, `MXCrashDiagnostic`, `MXHangDiagnostic`, `MXCPUExceptionDiagnostic`, `MXDiskWriteExceptionDiagnostic`, `MXCallStackTree`, `totalWritesCaused`) are isolated inside `@available(*, deprecated, ...)` declarations behind a private non-deprecated `LegacyMetricKitBridge` protocol so iOS 18–26 / macOS 15–26 support compiles warning-free on Xcode 27.2.
2. **Swift 6 strict concurrency & zero retain cycles**: `MetricKitSubscriberProxy.didReceive(_ payloads: [MXDiagnosticPayload])` synchronously normalizes Objective-C `MXDiagnosticPayload` objects into `Sendable` `MetricKitDiagnosticEvent` structs before crossing concurrency boundaries. `CrashCaptureManager` passes a `WeakIngesterBridge` into `MetricKitCrashSubscriber` and calls `stop()` in `deinit`.
3. **Zero main-thread cold-start disk I/O**: `AtomicBoundedCrashStore`, `UserDefaultsCrashOptInStore`, and `CrashCaptureManager.makeDefault()` perform zero disk I/O at init time; `GoatAppDelegate.application(_:didFinishLaunchingWithOptions:)` calls `bootstrap.crashCaptureManager.start()` strictly in memory.
4. **Strict opt-in & reverse state**: `isOptedIn()` defaults to `false`; `listPendingReports()` returns metadata-only `CrashReportSummary` entries; `exportRedactedReport(id:)` returns `.optInRequired` until opted in and re-redacts defense-in-depth on export; `clearAllReports()` deletes every valid, corrupt, and temp file in the store directory.
5. **No UI changes**: All SwiftUI views (`SettingsDiagnosticsPage.swift`, `SettingsDiagnosticsViewModel.swift`, `GoatAppRootView.swift`) remain untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ade-ios-zero-sdk-metrickit-crash-capture` | `ade-p1-ios-metrickit-crash` | `apps/mobile-ios/Sources/Diagnostics/*`, `GoatAppBootstrap.swift`, `GoatAppDelegate.swift`, `ZeroSdkCrashCaptureTests.swift` + devlog | `4aaab35ad` (feat), `88181b642` (C-Gate P0/P1 fixes), devlog tip (2026-12-20) |

## Verification Proofs
- **Discipline check (observed now, on `88181b642`)**:
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)` (exit 0).
- **Static ratchets (observed now, on `88181b642`)**:
  - `pnpm check:ratchets` -> exit 0 (13,708 files scanned; all ratchets, unwired seams, perf guards, and linear-regex checks passed).
- **Native iOS fast static check (observed now)**:
  - `project.yml` markers, `Localizable.xcstrings` JSON integrity (`378` strings), `Package.swift` presence, and `git diff --check origin/goat2..HEAD -- apps/mobile-ios` -> exit 0.
- **ICU 74 (`libicui18n.so.74`) redactor verification (observed now, on `88181b642`)**:
  - All 19 `CrashRedactor` `NSRegularExpression` rules compiled with 0 errors in ICU 74, passed all secret/path scrubbing, stack-frame/Swift-signature preservation (`TokenManager.refresh(code:)`), zero `[REDACTED]]` corruption, strict idempotency (`redactText(redactText(x)) == redactText(x)`), and 30 KB pathological linear-time checks.
- **Independent C-Gate Audit (reported by independent read-only C-Gate auditor)**:
  - Round 1 on `4aaab35ad`: `CHANGES_REQUESTED` (1 P0 Xcode 27.2 `-warnings-as-errors` on deprecated `MX*` APIs; 2 P1s: `scanDirectoryLocked` filename-vs-`report.id` mismatch, `CrashRedactor` JSON prefix-spoofing / embedded numeric JSON / Swift signature / 3-slash `file:\/\/\/` URI gaps).
  - Round 2 on `88181b642`: **`PASS`** (0 P0, 0 P1).
- **NOT RUN**: `macOS xcodebuild/swift test` (`swift build --build-tests -Xswiftc -warnings-as-errors`, `swift test`, and `xcodebuild build ... -destination 'generic/platform=iOS Simulator' SWIFT_TREAT_WARNINGS_AS_ERRORS=YES`) — Linux host without Swift/Xcode toolchain; verified by GitHub macOS/iOS CI (`ci:mobile`).

## Open Gaps
- P2: Optional follow-up can extend `CrashRedactor.redactReport(_:)` to also re-redact `appVersion`/`appBuild`/`osVersion`/`deviceType` and wire a user-facing Settings Diagnostics opt-in toggle + export/clear UI once approved.
- P2: Trigger opt-in `ci:mobile` label on PR open to run macOS Xcode 27.2 `swift build`/`swift test` and iOS Simulator build on hosted runners.
