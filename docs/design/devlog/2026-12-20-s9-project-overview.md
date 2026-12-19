# Native iOS Settings project overview

Base: `origin/goat2_native_ios_trunk` after fetch. RN reference: `5f774cf45e`, `apps/mobile/src/features/settings/SettingsProjectOverviewRouteScreen.tsx:54-125,138-481` and `packages/client-runtime/src/state/projectRemoval.ts:15-31,53-82`.

Red-first: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` failed during compilation: `PreviewGoatCoreClient` has no member `canLoadProjectOverview`. No tests ran.

Green: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` passed (1 test). The capability defaults to false and the cutover wrapper checks the synchronous startup gate before forwarding.

Route red: `cd apps/mobile-ios && swift test --filter SettingsProjectOverviewTests` ran 2 tests, 1 failed: `pages(PreviewGoatCoreClient()).canOpen(.settingsProjectOverview)` was false.

NOT RUN: final build, focused suite, discipline check, UIKit snapshots.

Incomplete: the page is not registered. The existing overview model performs group-level mutations, whereas RN filters selected members and completes removal only if the selected key has not changed. The existing scope menu has no live project groups; `ProjectActionsSettings` also needs data and writes not represented by `ProjectsManagerClient`. The preview capability currently returns true but the preview overview data and actions are not wired, so do not treat that flag as proof of a usable page. P15C-08 caller enforcement and the requested snapshot coverage remain outstanding. No client calls were added.

RN references: `settings-environment-filter.tsx:120-148`, `SettingsProjectOverviewRouteScreen.tsx:72-96,139-329,438-481`, `ProjectActionsSettings.tsx:94-162`, `projectGrouping.ts:235-296`, `projectRemoval.ts:15-31,53-82`, `olderSettledShelf.ts:105-139`, `Stack.tsx:405-409` at `5f774cf45e`.
