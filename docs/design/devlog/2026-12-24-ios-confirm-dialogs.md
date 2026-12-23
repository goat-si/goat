# iOS confirmation dialogs that did nothing

## Goal

Build 28 audit B28-4, findings 2 and 3: after a tap on Remove, Delete, Sign out and similar buttons, the confirmed action
must run. On a simulator, Remove in Settings > Machines did nothing three times out of three.

## Baseline

`pr/ios-native-tf28-build28` at `497faf8cca`.

## Cause

SwiftUI runs the button's action, closes the dialog, and closing it clears the prompt through the `isPresented` binding. A task
started by the action runs after that. These confirm methods read the prompt inside the task, found nil and returned.

## Fixed

| Question | Confirm method |
|---|---|
| Remove machine | `SettingsMachineDetailViewModel.confirmRemove` |
| Rename thread | `ThreadsViewModel.commitRename` |
| Delete thread | `ThreadsViewModel.confirmDelete` |
| Pull request action, detail page | `PullRequestDetailViewModel.confirmPendingAction` |
| Pull request action, list | `PullRequestsViewModel.confirmPendingAction` |
| Sign out | `SettingsAccountViewModel.confirmSignOut` |
| Unbind mesh | `SettingsAccountViewModel.confirmUnbind` |
| Revoke a device | `SettingsAccountViewModel.confirmMeshRevoke` |
| Delete archived thread | `LibraryArchivedThreadsModel.confirmDelete` |
| Reset bot memory | `SettingsMemoryV2ViewModel.confirmResetBotMemory` |
| Forget selected memories (found by the sweep) | `SettingsMemoryBatchViewModel.confirmForget` |
| Clear all caches, clear one machine's cache (found by the review) | `SettingsClientStorageViewModel.acceptAlert` |
| Open settings when notifications are denied (found by the review) | `SettingsNotificationsViewModel.acceptAlert` |

## Decisions

- Each confirm method takes the prompt it answers, and the view passes the one the dialog showed. The versions without an argument
  exist only in the test target (`ConfirmPromptTestSupport.swift`), so a view that forgets the prompt does not compile.
- The revoke prompt carries the device in `SettingsConfirm.targetID`. The private pending ID it replaces is gone.
- The alert shared by the Settings pages carries its action in `SettingsDeviceAlert.action`, which replaces a private pending value
  in each of the two models.
- `ThreadsDialogs` moved to its own file, because `ThreadsTabView.swift` was at 799 lines.
- The sweep read every `.alert` and `.confirmationDialog` in `apps/mobile-ios/Sources`. It first missed the shared Settings alert, a
  `View` extension that calls `alert(` without a dot. The review found it, and a second search covered that form. The others pass the
  presented value, read it before the task starts, do not depend on it, or keep it when the dialog closes.

## Verification

Observed on 2026-12-24:

- `Build28ConfirmDialogTests` starts each confirm, clears the prompt and only then lets the task run. With the calls the views made
  before the fix, all 14 tests failed. They pass now.
- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings.
- `swift test`: 6326 XCTest tests, 88 skipped, 1 failure, and 871 Swift Testing tests passed. The failure is
  `Build24BotsTests.testTheWorkDotStopsWhenTheAppGoesAway`, which fails the same way on `497faf8cca`.
- The iOS file length ratchet passes and check-discipline has 0 findings.

NOT RUN: a simulator or phone, screenshots, an iOS build, CI. The tests drive the view models, not the dialogs on screen.

## Remaining Work

- Tap each question once on a device.
- An empty name in Rename thread now asks for an error alert while the rename alert closes. SwiftUI may drop it.
