# GOAT 2 Native (iOS)

Standalone pure-SwiftUI iOS preview app scaffold (`M2-B`) for GOAT 2 Native (`si.goat.goat2.native` / `si.goat.goat2.native.dev`), engineered for zero-data-loss M5 cutover to `si.goat.goat2.mobile`.

## Build Configurations & Schemes

| Target / Config | Bundle ID | Display Name | URL Scheme | Pen Channel | Keychain Access Group |
|---|---|---|---|---|---|
| `GOAT2Native` (`Configs/Preview.xcconfig`) | `si.goat.goat2.native` | `GOAT 2 Native` | `goat2-native` | `release` | `$(AppIdentifierPrefix)si.goat.goat2.native` |
| `GOAT2NativeDev` (`Configs/Dev.xcconfig`) | `si.goat.goat2.native.dev` | `GOAT 2 Native Dev` | `goat2-native-dev` | `dev` | `$(AppIdentifierPrefix)si.goat.goat2.native.dev` |
| `GOAT2DevCutover` (`Configs/DevCutover.xcconfig`) | `si.goat.goat2.mobile.dev` | `GOAT 2 Dev` | `goat2-dev` | `dev` | `$(AppIdentifierPrefix)si.goat.goat2.mobile.dev` |
| `GOAT2ProductionCutover` (`Configs/ProductionCutover.xcconfig`) | `si.goat.goat2.mobile` | `GOAT 2` | `goat2` | `release` | `$(AppIdentifierPrefix)si.goat.goat2.mobile` |

## Architecture & Cutover Primitives (Preparatory M2-B Scaffold)

> **Dependency Status:** `native/ios/Packages/GoatMobileKit` (`M2-A`) and regenerated UniFFI bindings (`M1-INT`) are separate parallel lanes not yet merged on `origin/goat2`. `GoatAppBootstrap` wires `GoatAppIdentity` (`penChannel`), `ProtectedDataGate`, `LegacyExpoSecureStoreReader`, and `GoatSuspensionDriver`; `UnconfiguredGoatCoreClient` surfaces explicit errors until `M2-A` / `M1-INT` attach the concrete `GoatPenCore` client and Rust `ConversationCache` suspension participant.

- `Sources/Cutover/ProtectedDataGate.swift`: Launch-cached protected-data readiness gate (`UIApplication.shared.isProtectedDataAvailable` + `protectedDataDidBecomeAvailableNotification`) wired into `WorkspaceViewModel.refresh()` so locked background launches never silently read `nil` for `kSecAttrAccessibleWhenUnlocked` Keychain items.
- `Sources/Cutover/LegacyExpoSecureStoreReader.swift`: Reads `expo-secure-store@58.0.2` Keychain items (`kSecAttrService` search order `["app:no-auth", "app"]`, matching `kSecAttrAccount` & `kSecAttrGeneric` as UTF-8 `Data`, honoring `migratingStorage` `t3code.*` aliases and `__goat_storage_removed_v1__` removal markers, preserving `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` on device-only keys, and rejecting biometric downgrades).
- `Sources/Cutover/GoatSuspensionDriver.swift`: Expo-free `NotificationCenter`-driven (`willResignActive`, `didEnterBackground`, `willEnterForeground`, `didBecomeActive`) + lock-guarded `beginBackgroundTask` lifecycle driver enforcing SQLite WAL quiesce-and-close (`pauseWrites` on `willResignActive`, `quiesceAndClose(gen, 1500ms)` on `didEnterBackground`, epoch-scoped immediate drain interruption on expiration, lazy reopen, `NO_CKPT_ON_CLOSE=1` + `mmap_size=0` contract) to prevent iOS `0xdead10cc`.
- `Sources/Cutover/AppContainerRebaser.swift`: Rebases persisted RN `Documents/t3-composer-attachments/` attachment URIs across iOS container UUID rotations (case-insensitive container match + normalized `file://localhost`).
- `Sources/Cutover/GoatWebViewPoolPolicy.swift`: Global WebView LRU pool caps aligned with `FeedPolicies.swift` (`2` normal / `1` memory warning / `0` background), `WKContentRuleList` blocking `https?://` and `wss?://`, and double-rAF reveal helper.
- `Sources/DesignSystem/GoatTokens.swift`: Neutral chrome + semantic-only hue design tokens, WCAG AA contrast helpers, SF Pro typography, and custom vector `GoatGlyphShape`.
- `Sources/Protocols/GoatCoreClientProtocol.swift`: Typed dependency-injection seam ready for `M1-INT` UniFFI bindings and `M2-A` `GoatMobileKit` (production launch strictly defaults to `UnconfiguredGoatCoreClient`; deterministic in-memory `PreviewGoatCoreClient` is strictly for unit tests and explicit Preview/Demo mode).
- `Sources/Features/{Workspace,Bots,Threads,Inbox,Library,Pairing,ThreadDetail}/`: Thin 4-tab SwiftUI shell (`Bots`, `Threads`, `Inbox`, `Library`) with shared `52pt` `WorkspaceTabHeader`, adaptive iPad `>= 720pt` `NavigationSplitView`, and 120Hz bottom-anchored `LazyVStack` thread feed.

## Commands

```bash
# Run SwiftPM unit test suite
cd apps/mobile-ios && swift test

# Verify iOS Simulator compilation directly from SwiftPM
cd apps/mobile-ios && xcodebuild -scheme GoatMobileiOSCore -destination 'generic/platform=iOS Simulator' build

# Generate Xcode project (when xcodegen is installed)
cd apps/mobile-ios && xcodegen generate
```
