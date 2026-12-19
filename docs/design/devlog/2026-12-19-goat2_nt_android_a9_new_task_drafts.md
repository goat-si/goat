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
- Pending-task editing, project clone banner, scratch project creation (`openScratch`) and incoming shares (U7-29,
  lane 12G's share inbox): no native host support yet. Fleet machines and pull-request lookups came in review round 1.

## Review round 1 (codex gpt-6.1-terra xhigh on 3264400627: 8 P1, 2 P2) and RN pass 5

Merged `origin/goat2_native_android_trunk` at `5454b173fc` (with A1's #6547), then at `b592a305e5` (lane A4's shared
components). RN reference for pass 5: `origin/goat2` at `17535a5d70` (#6520). One commit per finding, test first.

| Finding | Commit | Test (red first) |
|---|---|---|
| 1 New thread still called createThread | `e87082ae64` | `NewTaskListFiltersTest`, `NewThreadEntryPhone/TabletRobolectricTest` (red: the dock opened a new host thread) |
| 2 Drafts lost on process death | `64d059bccb` | `NewTaskDraftPersistenceTest` (red: compile) |
| 3 Back during checkout, composition scope | `5e46f72b72` | `NewTaskOperationLifetimeTest` (red: compile), `NewTaskCheckoutBackRobolectricTest` |
| 4 Loads cancelled, never retried | `db99f98e9e` | `NewTaskLoadLifetimeTest` (red: request counts) |
| 5 Cold link resolved too early | `6e21b581be` | `NewTaskLinkWaitTest`, `NewTaskColdLinkRobolectricTest` (red: compile) |
| 6 Dead attach sheet | `2b3e6ebb98` | flow test asserts no "Add attachment" |
| 7 draftId and machine dropped | `6787bef85c` | `NewTaskChooserTest` (red: compile) |
| 8 Send guards | `f6d8bd0b0d` | `NewTaskSendGuardTest` (red: compile) |
| 9 Branch search on the host | `daa4492e51` | `NewTaskBranchSearchTest` (red: compile) |
| 10 PR links use host lookups | `95cd574cef` | `NewTaskPullRequestLinkTest` (red: compile) |
| merge: palette AddProject params | `b339ad8ce6` | compile |
| R5-01 fleet start uploads first | `2215c6256c` | `NewTaskFleetStartTest` (red: compile) |
| R5-02 no dropped attachment | `acac7a96cc` | `NewTaskFleetRetryTest` (red: started with an upload missing) |
| R5-04 command id rotation | `ef249f83a3` | `NewTaskFleetCommandIdTest` (red: same id after a refusal) |

Then merged the trunk again at `d8123ac490` (lane A4 PR 2). Results on `8f5f9afbf8`: `:app:testDebugUnitTest
:app:assemblePreviewDebug` exit 0, dev 778, preview 778, production 778 tests and `contactSheetPreviewDebug` 20,
0 failures. `check-discipline` 0 findings.

- Robolectric stops delivering Compose frames while an indeterminate spinner runs (two renders 3 s apart show the same
  spinner angle), so `NewTaskCheckoutBackRobolectricTest` checks Back blocking and the saved result, and the picker
  closing after a checkout is covered by the flow test, where the checkout answers at once.
- R5-03 (upload progress and retry chips) is not done: a native draft cannot hold attachments until lanes A8 and A6
  add the imports, and the chips belong to lane A3's `AttachmentChip`.
- NOT RUN: emulator or device, live host (M3-INT not linked).

## RN parity pass 6 (read on 50adaac9db) and pass 7

Merged `origin/goat2_native_android_trunk` at `d540490afb` (lane 11F), then at `5b208e2c0e` (lanes 12F2 and A7;
conflicts in `GoatCoreClient.kt` and the `WorkspaceDestinations.kt` imports, both sides kept). RN reference
`origin/goat2` `7f82d5cca2`, `apps/mobile/src` unchanged since `17535a5d70`. Red first: eight new Robolectric
classes ran on the old code and all eight failed on their assertion (no clickable "Show connection details", no "Add
project", no "stays on its branch", no saved draft row, an enabled Send while blocked, no Thread settings route, no
"Ask anything", the draft on the last project instead of the open thread's).

| Row | Commit | Tests |
|---|---|---|
| UI harness (enabled states, catalog override) | `9020ba4409` | used by the rows below |
| N7-201 P0 Send disabled with its reason | `6c40847da7` | `NewTaskSendGateTest`, `NewTaskSendBlockedRobolectricTest` (red) |
| N7-209 typing while models load, "Ask anything" | `263b86b71d` | `NewTaskTypingWhileLoadingRobolectricTest` (red) |
| N7-203 fleet machine stays on its branch, Local fleet start sends no branch (R5-01 part) | `39b7c39153` | `NewTaskFleetBranchTest`, `NewTaskFleetBranchRobolectricTest` (red) |
| N7-206 fleet Add project alert | `2c51024b8d` | `NewTaskFleetAddProjectRobolectricTest` (red) |
| N7-211 first half: project controls off while starting | `e9fde40259` | `NewTaskSendBlockedRobolectricTest` (written with the fix) |
| N7-205 NewTaskThreadSettings and NewTaskModelPicker routes, runtime and interaction mode | `0480132eb6` | `NewTaskRuntimeModeTest`, `NewTaskThreadSettingsRobolectricTest` (red) |
| N7-207 Environment picker details, Reconnect now, fleet loading, dots, dimming | `eb859e6953` | `NewTaskFleetOpenTest`, `NewTaskEnvironmentDetailsRobolectricTest` (red) |
| N7-208 A9 half: the split pane's thread is the current thread | `7fe0aa2e99` | `NewThreadFromSplitThreadRobolectricTest` (red) |
| N7-204 saved drafts in Threads (review finding 2) | `c73e28ccb1` | `NewTaskPendingDraftTest`, `NewTaskPendingDraftsRobolectricTest` (red) |
| N7-210 A9 part: listed PR thread first, Clone notice | `8a13d33083` | `NewTaskCachedPullRequestLinkTest` (red: compile) |
| N7-202 Usage's New thread | `fcd7afe2a2` | NOT RUN: no UI test (Usage's fleet pane has no preview data that shows "Nothing running") |
| R5-01 remember the execution machine | `645a493e70` | `NewTaskFleetStartTest` |

- Plan mode is off in RN (`packages/goat2-client/src/planMode.ts:7`), so starts send `default` and no Build/Plan
  control shows. The Runtime choice lives in the Thread settings sheet.
- Robolectric does not update a popup after it opens (lane A4's `GoatMenuTest` says the same), so the Thread settings
  test checks that the Runtime menu offers RN's four choices and sets the choice on the draft.
- In `NewTaskBranchScreen` a checkout this device may not write is a disabled row; RN returns from the tap without a
  word (`NewTaskContextPickerScreens.tsx:428`). Disabled is the visible form of the same refusal.
- Hooks in files other lanes own: `ThreadComposerBar` (A3) takes `sendAllowed`, `sendBlockedReason` and
  `placeholder`; `PickerEffortStage`, `PickerModelStage` and `ModelPickerFavoritesStore` (A3) are internal, and
  `OptionAModelPickerTest` follows; `WorkspaceShell` (A1) passes the split pane's thread; `ThreadsScreen` (A2) mounts
  `NewTaskPendingDraftSection`; `UsageDestinations` (A13) calls `startNewTask`;
  `WorkspaceDestinationsUniqueRegistrationTest` lists the new task lane.
- Left to other lanes: the split detail pane drawing the draft (A1/A10: `WorkspaceShell.kt` `createNewThread` passes
  `openDraft`, `WorkspaceRailLayout.kt` draws `NewTaskDraftDestination(draft, coreClient, onThreadStarted)`);
  project-header, branch-row and empty-state New thread in Threads (A2); the draft header's Files and Git controls
  (A6, A8); `ACTION_VIEW` forwarding in `MainActivity` (A1, on `da33f5463a`); `AddProjectSourceScreen` reading
  `environmentId` from `GoatRoute.AddProject(params)` (12G, `AddProjectDestinations.kt:20-22`, N7-505).
- Not done: N7-211's move of the new-task copy into string resources (P2); R5-03 progress and retry chips, which need
  lane A8's attachment menu on the draft (pass 7 N8-506); attachment cleanup after a fleet start, since native draft
  attachments hold no local file (`ThreadModels.kt` `ComposerAttachment`: id, name, kind, size).
- New host calls (the live client returns not attached until M3-INT): `reconnectNewTaskEnvironment`,
  `openNewTaskFleetMachine` (RN `readMachineNewThreadOptions`), `rememberNewTaskExecutionMachine`; the
  `NewTaskEnvironment` fields `canWriteSourceControl` and `nextReconnectAtEpochMs`.

Results on the code of this head (`e3426c0b0b` plus the two evidence shots in `NewTaskFlowRobolectricTest`):
`:app:testDevDebugUnitTest`, `:app:testPreviewDebugUnitTest`, `:app:testProductionDebugUnitTest` 1071 tests each,
0 failures, 6 skipped; `:app:contactSheetPreviewDebug` 30 classes, 0 failures (run on `7859f60042`; the shots class
again on this head); `:app:assemblePreviewDebug` passed. `check-discipline` 0 findings. The first gate run failed
one assertion in lane A3's `OptionAModelPickerTest` (it looked up `private fun PickerEffortStage(`); fixed in
`e3426c0b0b`. The reordered `NewTaskThreadSettingsRobolectricTest` landed inside the trunk merge commit `7859f60042`.

- NOT RUN: emulator or device (no emulator on this host by lane rule), live host (M3-INT not linked).
- NOT RUN: a UI test of Usage's New thread (N7-202).
- Open for review: in Dark the Thread settings sheet's header band is darker than its body (header uses the screen
  colour, the sheet body the card colour).



