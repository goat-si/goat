# Android Beta .33: threads in a folder start again, and folders are browsed instead of typed

## Goal
Choose project > Folder path lets a person find a folder on the chosen computer by tapping, typing a path or searching a name, and
the thread starts there. No project starts in the computer's default folder.

## Baseline & Audit Evidence
Baseline: `goat2` at `039284051d` (2026-12-25). Reported by the owner: a start in a folder failed with
`no project goat2-folder:~/developer/...`. The new wire tests ran on the old code first: 9 of 10 failed.

| Finding (at `039284051d`) | Before | Now |
|---|---|---|
| `LiveNewTaskAndHistoryCalls.kt:186` sent the app's own id as `projectId` | the host answers "no project" | left out |
| `cwd` was `~/x`, and the host opens `cwd` as written (`execute_0_1.rs`) | no such folder | the full path `browse_directory` answers |
| No project sent `cwd: "~"` | no such folder | left out, so the host uses its default folder |
| Starts saved by earlier versions | repeated word for word | the folder is corrected on delivery, and a draft whose saved start named a folder as project gets a new key |
| Relayed computer | same id sent | full path only. `~/x` is refused before anything is sent |

Inferred from reading: the other callers of `start_thread` (terminal, bots, `createThread`) never name a project.

## Decisions
- (lane) `LiveNewTaskStartFolder` is the one place that turns a draft's project into `projectId` and `cwd`.
- (host rule) `browse_directory` lists a folder only for a path that ends with a separator. Without one it completes the last name in
  the folder above. The browser opens and checks folders with the first and completes a typed path with the second.
- (host rule) `phone_policy.rs` does not let a phone browse a relayed computer. The sheet then takes a full path and says that it
  cannot check it. It does the same when the host refuses with `local_ui_only` or `permission_denied`.
- (lane) Hidden folders come last. The host lists them first, which would fill the first screen of a home folder.
- (lane) The texts are in the nine languages the app ships, in `strings_beta33_l7.xml`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_android_b33_l7_folder_browser_and_start_fix` | AND-B33-L7 | Android | code `359db6de5b`, tests `d878c3fec1` (2026-12-25) |

## Verification Proofs
- `:app:testPreviewDebugUnitTest` on the content of `d878c3fec1`, JDK 21, in its two tasks: 5,442 tests with 1 failure and 24 skipped, and
  727 tests with 0 failures and 1 skipped. The failure is `Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc`. It also fails on
  `039284051d`: JDK 21 writes a narrow space before AM.
- `Beta33FolderStartTest` (11) and `Beta33FolderBrowserTest` (19) cover the table, the browser's states and late answers.
- `:app:contactSheetPreviewDebug` for the New Task and New Thread classes: 0 failures. `NewTaskFolderBrowserRobolectricTest` goes through
  the registered screens from Choose project to the draft in Light and Dark, on a relayed computer, and in Korean at 320dp with font
  size 1.8. Its images are in `build/outputs/folder-browser/` and were looked at.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- Code review (Opus 5.6, high) on `9135a0f896`: PASS, no P0 or P1, three P2 and four P3. `359db6de5b` answers them, the first gap below
  aside. No review read `359db6de5b`.

NOT RUN: an emulator or a phone, TalkBack, a live computer, a Windows host, and the dev and production variants.

## Open Gaps & Blockers
- The host answers an empty list for a folder it may not read, so the sheet cannot tell it from an empty one and says "No folders to
  show". A flag in `DirectoryBrowse` would let it say why.
- A host does not check `cwd` when a thread is made. A wrong path typed for a relayed computer shows only when the first turn fails.
- A typed path keeps its case. On a Mac `~/developer` opens `Developer`, and the thread shows the path as it was typed.
