# 2026-12-19 Android lane A9: new-thread drafts and the new-task flow

Branch `goat2_nt_android_a9_new_task_drafts`, base `origin/goat2_native_android_trunk` at
`67b5a7b11abce9d97bafa8faabb81fba56fa59bc`, with lane A1's navigator (`origin/goat2_nt_android_a1_shell_nav` at
`98ae355bd1dc56a38b1431eaa7a89d6a6a397270`, PR #6547) merged in because the trunk did not contain it yet.
RN reference: `origin/goat2` at `deab308d6b9e75eb61784c7c8ec99a85159fcd94`, `apps/mobile/src`.

## Scope

The destinations behind New thread: the draft (RN `Thread` with draft params), `NewTaskProject`,
`NewTaskEnvironment`, `NewTaskBranch`, the `goat2://new?prompt=...` link, and the rule that New thread pushes the
draft, or Choose project when no project can be chosen (`features/layout/AdaptiveWorkspaceLayout.tsx:504-566`,
`Stack.tsx:820-828`). Entry points stay with lane A1.

## Plan

| Step | RN source | Native |
|---|---|---|
| New thread rule | `AdaptiveWorkspaceLayout.tsx:504-548`, `features/threads/new-task-project-selection.ts:253-305` | `features/newtask/NewTaskEntry.kt` `resolveNewTaskEntry`, `GoatNavigator.startNewTask` |
| Start locations | `features/threads/new-task-start-locations.ts` | `NewTaskEntry.kt` |
| Choose project | `features/threads/NewTaskRouteScreen.tsx`, `new-task-project-picker.ts` | `NewTaskProjectScreen.kt`, `NewTaskProjectPicker.kt` |
| Prompt links | `packages/shared/src/promptLinks.ts`, `features/prompt-links/*` | `NewTaskPromptLink.kt`, `NewTaskPromptLinkResolver.kt` |
| Draft | `features/threads/NewTaskDraftRouteScreen.tsx`, `NewTaskDraftScreen.tsx` | `NewTaskDraftScreen.kt`, `NewTaskDraftController.kt`, `NewTaskFlowStore.kt` |
| Environment and Branch | `features/threads/NewTaskContextPickerScreens.tsx` | `NewTaskContextPickers.kt` |
| Host calls | flow provider, outbox, vcs atoms | `core/NewTaskModels.kt`, `GoatCoreClient` defaults, `core/PreviewNewTaskStore.kt` |

## Decisions

- The draft reuses lane A3's `ThreadComposerBar`, `ComposerModelPickerSheet` and `ComposerAttachPickerSheet` as they
  are. The two sheets wrap themselves in `ModalBottomSheet`, so they cannot be the body of the `NewTaskThreadSettings`
  sheet route or the `NewTaskModelPicker` card; the draft opens them in place and those two routes stay unregistered.
- The project of a draft lives in the route params, so it survives activity recreation; text, branch and model live
  in an activity-scoped `NewTaskFlowHolder` view model.
- New task host calls are interface methods with defaults that fail as not attached
  (`UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON`); the preview client has demo projects on the three demo hosts.

## Results (head of this branch)

- `:app:testDebugUnitTest :app:assemblePreviewDebug` exit 0: dev 312 tests, preview 315, production 312, 0 failures.
  New: `NewTaskEntryTest` 12, `NewTaskPickerAndLinkTest` 14, `NewTaskDraftControllerTest` 7, and
  `NewTaskFlowRobolectricTest` (preview flavor) walking draft, Choose project, Environment, Branch, Base branch, send,
  No project, Folder path, both prompt-link outcomes, compact height, not attached and no model, Light and Dark.
- `node --experimental-strip-types scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: 0 findings.
- Headless renders: `apps/mobile-android/app/build/outputs/new-task-renders/`.
- NOT RUN: red-first runs. The logic was written before its tests and the tests' first run was green, so no failing
  run before the fix exists.
- NOT RUN: emulator or device run (no emulator on this host); live host (M3-INT client not linked).

## Not ported here

- NewTaskFiles, NewTaskFile: need a files screen scoped to a project folder (lane A6's ProjectFiles screen).
- NewTaskAttachment: native composer attachments carry no content to open.
- NewTaskThreadSettings, NewTaskModelPicker routes: need A3's picker as a sheet body (see Decisions).
- Fleet machines, pending-task editing, project clone banner, scratch project creation (`openScratch`), incoming
  shares (U7-29, lane 12G's share inbox) and pull-request lookups for `pr=` links: no native host support yet.
