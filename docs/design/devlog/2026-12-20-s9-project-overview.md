# Native iOS Settings project overview

Branch: `s9_project_overview2` (branched from `s9_project_overview` at `4f3a626d6c2fa247b38968caa9f62251bffea10e` because `s9_project_overview` was checked out in another worktree).
RN reference: `origin/goat2` at `5f774cf45e`:
- `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:57-509`
- `apps/mobile/src/features/settings/ProjectActionsSettings.tsx:45-288`
- `apps/mobile/src/features/settings/MobileProjectTaskFolderSecretsCard.tsx:31-125`
- `apps/mobile/src/features/settings/settings-environment-filter.tsx:120-148`
- `apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:18-124`
- `packages/client-runtime/src/state/projectGrouping.ts:235-296`
- `packages/client-runtime/src/state/projectRemoval.ts:15-31,53-82`
- `packages/client-runtime/src/state/olderSettledThreads.ts:193-220`
- `apps/mobile/src/state/olderSettledShelf.ts:105-139`
- `packages/shared/src/projectScripts.ts:20-75,103-110`
- `apps/mobile/src/Stack.tsx:405-409`

## Red / Green Log

1. Capability (prior commits `59e74764d7`..`0967a7593e`):
   - Red: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` — failed during compilation (`PreviewGoatCoreClient` has no member `canLoadProjectOverview`).
   - Green: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` — 1 test passed.
2. Route registration red (prior commit `bcd16a1c3f`):
   - Red: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` — 2 tests ran, 1 failed (`pages(PreviewGoatCoreClient()).canOpen(.settingsProjectOverview)` was false).
3. Client calls, RN helpers, and P15C-08 (`1c00afa050` -> `d2ec1fdf2d`):
   - Red: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` — compile error at `SettingsProjectOverviewTests.swift:40:34`: `value of type 'any GoatCoreClientProtocol' has no member 'loadProjectOverviewSnapshot'`.
   - Green (helpers/client/cutover): `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` — 8 of 9 tests passed; only the pre-existing route test remained red.
4. Model mutations, Actions, removal lifecycle, and P15C-08 caller enforcement (`1e5ae7cae9` -> `5da0d081e5`):
   - Red: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewModelTests` — compile error at `SettingsProjectOverviewModelTests.swift:264:21`: `cannot find 'SettingsProjectOverviewModel' in scope`.
   - Green: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewModelTests` — 6 tests in 1 suite passed.
5. UI views, Actions section, Scope menu, Route registration, and Snapshots (`aa5c112e33` -> `86bf708fb1`):
   - Red: `cd apps/mobile-ios && swift test --filter 'SettingsProjectOverviewTests|SettingsProjectOverviewSnapshotTests'` — compile error at `SettingsProjectOverviewSnapshotTests.swift:62:27`: `cannot find 'SettingsProjectOverviewPreviewFixtures' in scope`.
   - Green: `cd apps/mobile-ios && swift test --filter 'SettingsProject|ProjectOverview|SettingsRoute|CutoverGate|NativeDesignGate'` — XCTest 21 executed, 1 skipped (UIKit snapshot on macOS), 0 failures; Swift Testing 31 tests in 7 suites passed, 0 failures.

## Final Checks

- `cd apps/mobile-ios && swift build --build-tests -Xswiftc -warnings-as-errors` — passed (0 warnings, 0 errors).
- `cd apps/mobile-ios && swift test --filter 'SettingsProject|ProjectOverview|SettingsRoute|CutoverGate|NativeDesignGate'` — XCTest 21 executed (1 skipped on macOS: UIKit snapshot), 0 failures; Swift Testing 31 passed in 7 suites, 0 failures.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` — `discipline: 0 finding(s)`.

## Client Calls Added (`GoatCoreProjectOverviewCalling` on `GoatCoreClientProtocol`)

- `loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot`
- `updateProjectOverviewMember(environmentID:projectID:update:) async throws`
- `deleteProjectOverviewMember(environmentID:projectID:force:) async throws`
- `loadProjectOverviewActionsFile(environmentID:workspaceRoot:) async throws -> SettingsProjectFileResult`
- `updateProjectOverviewActions(environmentID:projectID:change:) async throws`
- `clearProjectOverviewComposerDrafts(environmentID:projectID:) async throws`

All six default to throwing `GoatCoreError.coreBindingNotAttached(operation:)`, have cutover-gated forwards in `CutoverGatedGoatCoreClient+ProjectOverview.swift`, and stateful Preview data in `PreviewGoatCoreClient+ProjectOverview.swift`.

## Files Outside `Features/SettingsSuite`

- `apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol.swift`
- `apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol+NewTask.swift`
- `apps/mobile-ios/Sources/Protocols/GoatCoreClientProtocol+ProjectOverview.swift`
- `apps/mobile-ios/Sources/Protocols/CutoverGatedGoatCoreClient+NewTask.swift`
- `apps/mobile-ios/Sources/Protocols/CutoverGatedGoatCoreClient+ProjectOverview.swift`
- `apps/mobile-ios/Sources/Protocols/PreviewGoatCoreClient.swift`
- `apps/mobile-ios/Sources/Protocols/PreviewGoatCoreClient+NewTask.swift`
- `apps/mobile-ios/Sources/Protocols/PreviewGoatCoreClient+ProjectOverview.swift`
- `apps/mobile-ios/Tests/GoatMobileiOSTests/CutoverGatePreCutoverSafetyTests.swift`
- `apps/mobile-ios/Tests/GoatMobileiOSTests/SettingsProjectOverviewTests.swift`
- `apps/mobile-ios/Tests/GoatMobileiOSTests/SettingsProjectOverviewModelTests.swift`
- `apps/mobile-ios/Tests/GoatMobileiOSTests/SettingsProjectOverviewSnapshotTests.swift`
- `docs/design/devlog/2026-12-20-s9-project-overview.md`

Other lanes' files modified: none (`Features/CloudAndProjects/ProjectOverviewView.swift` was reused via `ProjectCheckoutRow` without edits).

## NOT RUN

- NOT RUN: iOS Simulator / `xcodebuild` and UIKit PNG rendering (`testWriteProjectOverviewSnapshots` skipped on macOS host per task instructions: no simulator, no xcodebuild).
- NOT RUN: Full `swift test` across unrelated suites (ran required build + focused filter `'SettingsProject|ProjectOverview|SettingsRoute|CutoverGate|NativeDesignGate'`).
- NOT RUN: Push / PR creation (disallowed by task instructions).
