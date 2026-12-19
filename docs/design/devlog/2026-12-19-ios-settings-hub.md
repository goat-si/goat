# 2026-12-19 · Native iOS Settings hub (lane s9)

Lane s9 owns Settings in `apps/mobile-ios`: `Features/SettingsSuite`, `Settings`, `Notifications`, `Diagnostics`, `FleetControl`, `Machines`, `Usage` and their tests. Base `origin/goat2_native_ios_trunk` e7a04deceb. Specification: the React Native app at `origin/goat2` 65516bca12 (`apps/mobile/src` is identical in the trunk).

## Decisions
- One hub: the RN list from `features/settings/SettingsRouteScreen.tsx:240-398` under the GOAT 2 visibility rules of `SettingsRouteScreen.logic.ts:56-91` (no Hub devices, GOAT Connect, Server settings or Scheduled tasks; no search on iOS). The 10D root (#6506) and the 10G groups (#6511) are deleted.
- The native client exposes no account, host notification, GOAT Bot home, memory, project, Computer Use or usage calls yet. Rows that need them are hidden until a core lane adds the call. Account is hidden for the same reason; RN shows it on GOAT 2 hosts, so this is one line to flip once the call exists.
- Device preferences live in one JSON document under the UserDefaults key `goat.preferences` with RN field names (`mobile-preferences.ts:35,126-189`), in the new shared folder `Sources/Preferences`. The shell injects it; other features read it from there.
- Navigation leaves this lane as RN route names (`SettingsRouteCatalog`) through closures until the shell lane's `GoatNavigator` lands on the trunk.
- Pull requests: PR1 hub and deletions, PR2 sub-screens (stacked on PR1), PR3 Usage.

## Verification setup
- Until 2026-12-19 08:20 this Mac had Command Line Tools only. A plain `swift build` on the trunk failed with the macOS 27 SDK (SwiftUI `@State` macro plugin missing); the 26.5 SDK compiled everything except `#Preview`.
- Xcode 27.3 is now installed. With `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer`, `swift build --build-tests -Xswiftc -warnings-as-errors` completes and `swift test --filter NativeDesignGateTests` passes (2 tests). `xcode-select` still points at the Command Line Tools.
- Shared simulators `GOAT Dev iPhone` (iPhone 17 Pro) and `GOAT Dev iPad` (iPad Pro 13-inch M5) were created on iOS 27.3.

## Status
- Roadmap and audit done (plan audit round 2 PASS).
- NOT RUN: everything below this line is still to do (PR1, PR2, PR3).
