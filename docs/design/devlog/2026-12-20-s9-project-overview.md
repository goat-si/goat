# Native iOS Settings project overview

Base: `origin/goat2_native_ios_trunk` after fetch. RN reference: `5f774cf45e`, `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:54-125,138-481` and `packages/client-runtime/src/state/projectRemoval.ts:15-31,53-82`.

Red-first: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` failed during compilation: `PreviewGoatCoreClient` has no member `canLoadProjectOverview`. No tests ran.

Green: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` passed (1 test). The capability defaults to false and the cutover wrapper checks the synchronous startup gate before forwarding.

NOT RUN: final build, focused suite, discipline check, UIKit snapshots.
