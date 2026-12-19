# Android Library integration

- Base: `origin/goat2_native_android_trunk` at `866c382c38cb080acd097bc4e2a77d7525885acb`; merged rather than rebased.
- Scope: Files and Memory, with Memory selected initially. RN `apps/mobile/src/features/workspace/LibraryTabScreen.tsx:383-385` includes Artifacts; coordinator deferred that segment to #6585. Removed the lane's artifact viewer, cache, preview client and route registration. Trunk route declarations remain.
- Fleet: `FleetSelectionStore.kt` and `FleetSelectionStoreTest.kt` copied verbatim from `420085973b932a488ddd35916ff7772483de267d`.
- Merge: preserved trunk pull-request preview calls and Library's preview seams; contact-sheet driver uses trunk text editing; Library walk starts at Memory. Pairing uses `openAddEnvironment()` as RN `LibraryTabScreen.tsx:276,305` supplies no explicit intent.
- Missing live connections: project state (`LibraryTabScreen.tsx:125,220`), remote machines (`LibraryTabScreen.tsx:171-189`), phone capabilities and memory status/list/read (`hostMemoryClient.ts:147-160,212`), bot notes (`MobileBotMemory.tsx:86`), bot files (`MobileBotLibrary.tsx:56`, `openBotLibraryFile.ts:44`). Preview clients provide fixtures; unbound core does not implement these seams.
- `scripts/disk-preflight.sh`: passed, 320 GB free. `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: 0 findings at `5f19ffbf9e`.
- NOT RUN: final Android three-flavor gate and visual inspection (in progress).
- Project Files remains gated: `features/filesbrowser/FilesBrowserScreen.kt` and `core/GoatCoreClient.kt:129` accept a thread ID and relative directory, not the selected environment and project root. Mounting that screen would discard route context.
- Navigation test maintenance: `ContactSheetWalk.kt` and `WorkspaceNavigationRobolectricTest.kt` now use the trunk thread pull-request sheet; Library no longer owns a PR shortcut. The new walk is awaiting the final gate.
