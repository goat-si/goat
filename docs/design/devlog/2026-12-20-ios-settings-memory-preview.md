# Native iOS Settings Memory Preview reachability

## Goal and audit

I05, base `d77ea64bdb1`; RN reference `262794c8b540`. The Preview workspace's connected machine IDs did not overlap the Memory reachability fixture. Even if a row were inserted, the Memory access stream knew only the separate legacy harness IDs. The app registry checks `canLoadMemory`, and the hub filters by connected scope, reachability and registered routes. Those gates remain intact.

RN `apps/mobile/src/features/settings/SettingsRouteScreen.tsx:293-300,326-332,362-374` builds a Memory entry per selected GOAT 2 target. `SettingsMemoryEntryPoints.tsx:20-55` opens that target's route only when reachable; `memoryReachability.logic.ts:15-31` requires the GOAT 2 route and `host_memory`, or legacy protocol support. GOAT 1 `apps/mobile/src/features/settings/SettingsMemoryRouteScreen.tsx:115-150` gates its per-environment entry on legacy capability.

## Decision and checks

The Preview Memory reachability and access fixtures now include the two eligible Preview workspace hosts as GOAT 2; legacy fixtures are unchanged. The third connected Preview host remains unsupported. No live client capability or cutover guard changed.

Observed on the base with the new composition regression: `swift test --package-path apps/mobile-ios --filter SettingsMemoryPreviewCompositionTests` exited 1; expected two rows, observed zero (also no scoped row). After the fix, `swift test --package-path apps/mobile-ios --filter 'SettingsMemoryPreviewCompositionTests|SettingsMemoryWiringTests|SettingsMemoryCutoverTests|SettingsRouteRegistrationCutoverTests|SettingsMemoryPreviewDeviceReachabilityTests|SettingsMemoryReachabilityTests'` exited 0: 11 Swift Testing tests and 1 XCTest, zero failures. The composed test registers actual app routes, loads the Preview workspace and hub, checks navigation, loads Memory data, and checks offline, unsupported and scoped filtering.

NOT RUN: device/simulator, full suite, CI, live host and independent review (outside the lane's requested scope). Live Memory client and registration lifecycle are separate lane dependencies: `GoatCoreClientProtocol+Memory.swift` defaults `canLoadMemory` false and the methods to missing bindings; `SettingsPageRegistry.swift` registers Memory only when the capability is true at registration. The live lane must supply real capability, reachability and Memory operations after cutover and ensure the app's route registry is refreshed if capability becomes available after initial registration.
