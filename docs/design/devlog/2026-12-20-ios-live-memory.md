# iOS live Memory for Settings and Library

Base d77ea64bdb1a4eec3fa8c98870e8d079c26c6036. RN reference 262794c8b540d41b7e98e7ab45db5ce9149c32c6.

## Plan and audit

- SettingsMemoryEntryPoints.tsx:17-34 and HostMemoryBrowser.tsx:130-166 bind navigation to a single environment. Bind the Swift Library client and existing Settings route to that socket and its phone hello. Keep synchronous getters free of lazy startup.
- SettingsMemoryRouteViewModel.swift:174-243 starts with the access stream even on Pen. Provide its GOAT 2 projection, then read status, settings and providers. End subscriptions on cancellation, failure or socket change.
- Match packages/client-runtime/src/goat2/memoryMethods.ts:15-71,119-203 and apps/mobile/src/features/settings/Goat2Memory.ts:18-33,126-209. Use existing Codable models, host revisions, permission checks from crates/goat2-host-ws/src/ws/phone_policy.rs:447-459,519-526 and the normal RPC path. No remote proxy or legacy RPC.
- Exercise protocol dispatch, denied reads and writes, malformed results, crossed hosts, cutover, feed cleanup, and the Library reader using filtered Swift tests. Leave paired app QA for the integrated build.

## Implementation and verification

Implementation c7783b3e8b9697e198524cd3133db81b0a993b9b on goat/170029cb.

- The root registers routes before cutover. The partial Memory builder unwraps gates without resolving a client, then checks the ready transport and the requested host when drawing. The Settings hub still probes reachability. The Library tab reloads after the phone hello and disconnect events.
- The live bridge uses per-socket subscriptions with bounded first responses, cancellation and unsubscribe. Reads require host_memory and memory:read. File mutations also require memory:write. Settings writes require host_memory_settings and settings:write. The Settings and Library models use the same live transport. An absent grant fails closed.
- Independent source review found no P0/P1. The stale-selection P2 led to a narrow navigator guard for a registered Memory route that can no longer draw. Genuine missing registrations still report. The hub refresh consumer is a separate integration change.
- Baseline run of apps/mobile-ios/Tests/GoatMobileiOSTests/LiveMemoryTests.swift:11-15 failed both entry-point assertions. After wiring, from apps/mobile-ios, swift build --jobs 2 --target GoatMobileiOSCore exited 0. Filtered swift test --jobs 2 with the same isolated scratch path exited 0. XCTest ran 41 with zero failures including 9 new live bridge tests. Swift Testing ran 17 with zero failures. The existing late-listing timeout harness recorded its expected failure. No skips.
- Filter: `LiveMemoryTests|SettingsMemoryCutoverTests|SettingsMemoryReachabilityTests|HostMemory(Listing|Reader|BrowserModel)Tests|SettingsMemoryWiringTests|SettingsMemoryRouteTests|SettingsRouteRegistrationCutoverTests|LibraryTabModelTests|LibraryNavigationTests`.
- NOT RUN: iOS target or simulator, live Pen with packaged UniFFI, device, render evidence, full suites, optional CI. SwiftPM compiled for macOS and tests used an injected bridge.
- Combined QA should launch before cutover with two isolated paired hosts, check late hello and Memory rows, open each host in Settings and Library, inspect files and history, search, remove and undo a scratch file, change Dreaming consent, reconnect and revoke grants. Confirm the prior reader and deep link cannot expose the other host or a revoked file.
