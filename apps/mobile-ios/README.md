# GOAT 2 Native (iOS)

The GOAT 2 iPhone and iPad app: SwiftUI on top of the shared Rust client core. It needs iOS 18. The Rust core holds the Pen 2
transport, the wire protocol and the conversation cache, and the app reaches it through UniFFI
([`goat2-client-ffi`](../../crates/goat2-client-ffi), built by [`native/goat-pen-rs`](../../native/goat-pen-rs)).

## Build Configurations & Schemes

| Target / Config | Bundle ID | Display Name | URL Scheme | Pen Channel | Keychain Access Group |
|---|---|---|---|---|---|
| `GOAT2Native` (`Configs/Preview.xcconfig`) | `si.goat.goat2.native` | `GOAT2` | `goat2-native`, `goat2` | `release` | `$(AppIdentifierPrefix)si.goat.goat2.native` |
| `GOAT2NativeDev` (`Configs/Dev.xcconfig`) | `si.goat.goat2.native.dev` | `GOAT2 Native Dev` | `goat2-native-dev` | `dev` | `$(AppIdentifierPrefix)si.goat.goat2.native.dev` |
| `GOAT2DevCutover` (`Configs/DevCutover.xcconfig`) | `si.goat.goat2.mobile.dev` | `GOAT2 Dev` | `goat2-dev` | `dev` | `$(AppIdentifierPrefix)si.goat.goat2.mobile.dev` |
| `GOAT2ProductionCutover` (`Configs/ProductionCutover.xcconfig`) | `si.goat.goat2.mobile` | `GOAT2` | `goat2` | `release` | `$(AppIdentifierPrefix)si.goat.goat2.mobile` |

Every target except `GOAT2Native` also registers its bundle ID as a URL scheme for pairing links (`GOAT_PAIR_LINK_SCHEME`).
Nightly ships `GOAT2Native` through TestFlight. Stable ships `GOAT2ProductionCutover` through TestFlight and App Store review
([release pipeline](../../docs/operations/mobile-release-pipeline.md)). `project.yml` also defines widget, share, notification
service and watch targets, but no app target embeds them yet.

## Architecture

- `Package.swift` builds everything except the app entry point as the library `GoatMobileiOSCore`. It links the Rust core only when
  `Vendor/` holds it. Without it the app compiles and shows `UnconfiguredGoatCoreClient`, and an iOS Release build stops with an
  error (`Sources/App/ReleaseCoreGuard.swift`).
- `Sources/App/`: startup and lifecycle. `GoatAppBootstrap` opens the live client only after the Keychain migration has finished.
  `ProtectedDataGate` waits until the device is unlocked, so a launch behind the lock screen never takes an unreadable Keychain item
  for a missing one.
  `GoatSuspensionDriver` closes the SQLite stores when the app goes to the background, because iOS kills a suspended app that holds
  a file lock (`0xdead10cc`).
- `Sources/Core/FFI/`: the bridge to the UniFFI bindings. The `*StandIn.swift` files replace shared Rust rules in builds without the
  core.
- `Sources/Core/RPC/` and `Sources/Core/Transport/`: `GoatCoreClientProtocol`, which every screen uses, its live implementation
  `LiveGoatCoreClient`, pairing and reconnects.
- `Sources/Core/Storage/`: Keychain and local stores. `LegacyExpoSecureStoreReader` and `LegacyExpoSecureStoreMigrator` carry over
  the pairings and keys of the retired React Native app, which used the same bundle IDs as the two cutover targets.
- `Sources/DesignSystem/`: colours, sizes and shared components after the root [`DESIGN.md`](../../DESIGN.md).
- `Sources/Navigation/` and `Sources/Features/`: the `Bots`, `Threads`, `Inbox` and `Library` tabs, a split view on iPad, and the
  screens by feature.
- `Sources/Preview/`: `PreviewGoatCoreClient`, in-memory data for tests and demo mode.

## Commands

```bash
# Unit tests without the Rust core. The rules of the Threads list are only in Rust, so those tests are left out
cd apps/mobile-ios
sed -n 's/^[A-Za-z]/--skip GoatMobileiOSTests.&/p' Tests/rust-list-tests.txt | xargs swift test

# Build the Rust core for iOS and put it where Package.swift and Xcode look (from the repository root)
native/goat-pen-rs/scripts/build-goat-pen-rs.sh ios      # add --with-macos to use it in swift test as well
apps/mobile-ios/scripts/sync-goat-client-core.sh

# Compile for the iOS Simulator, as CI does
cd apps/mobile-ios && xcodebuild build -scheme GoatMobileiOS -destination 'generic/platform=iOS Simulator' CODE_SIGNING_ALLOWED=NO

# Generate the Xcode project (needs xcodegen). Run it again after the core was added or removed
cd apps/mobile-ios && xcodegen generate
```
