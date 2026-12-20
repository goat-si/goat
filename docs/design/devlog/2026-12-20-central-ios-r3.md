# Native iOS central QA round 3

## Goal and baseline

The coordinator observed two remaining issues on `f77e3d12637102f064c2797f3f8b5b8a06ad2400` in the standalone Debug demo. On the Keychain thread the approval and question occupied 560 points. Feed text started at 73.67 points while the native bar ended at 100. Phone Use refused Back and all four actions. Settings showed only the first three letters of its title in 41.67 points.

## Scope and checks

- Bound the scrollable feed below the system bar and limit simultaneous requests while preserving the keyboard, answers, Submit, floating actions and single-card behavior.
- Keep the leading Settings label at its intrinsic width while preserving the scope and Search actions.
- Exercise the layout, pending requests, composer, feed, toolbar and search tests with warnings as errors. Review the local diff independently, build GOAT2Native Debug and compare both installed executable files.
- The coordinator owns the visual and accessibility checks. Check all five thread controls before and after scrolling, verify both cards remain reachable with the keyboard up, and open and clear Settings search.

## Release readiness inspection

`apps/mobile-ios/Package.swift` needs both `Vendor/GoatClientCoreFFI.xcframework` and `Vendor/GoatClientCore/GoatClientCore.swift` relative to the app package. Neither was present. SwiftPM resolved only GhosttyKit, GoatMobileiOSCore and its tests. The Rust iOS preflight passed, but the shared build script emits the artifacts under the RN module. Without them the native bootstrap returns an unconfigured client. The demo launch flag is Debug-only.

The native Release simulator settings resolve arm64, `GOAT2Native.app`, `si.goat.goat2.native` and version 1.0.0 (1). The existing TestFlight script selects RN workspaces. The native iOS workflow tests the package and does not upload. The native project also omits the top-level asset catalog from the app target, so verify the app icon before archiving.

NOT RUN: Release build and boot, signing and App Store Connect checks, upload, live host, full suite, CI or interactive QA.

## Implementation and verification

The feed now starts a point below the safe boundary and clips drawing and interaction at its frame. The mixed request slot is capped at 330 points. Single requests retain the previous maximum. The leading Settings title requests its intrinsic width.

The focused SwiftPM run with `-j 2 -Xswiftc -warnings-as-errors` executed 174 XCTest cases including 8 UIKit skips, plus 24 Swift Testing passes. There were 190 passes, zero failures and zero warnings. The hosted tests exercise the scroll inset and bounds, the Keychain composer placement and the narrow Settings title proposal. The Xcode Debug simulator build succeeded with a metadata extraction warning about the missing AppIntents dependency. The Debug app passed local signature verification. This does not verify distribution signing.
