# iOS Build 33, lane 9: start a thread in a folder, and find that folder

Branch `goat2_ios_b33_l9_folder_browser_and_start_fix` off `009d00126f`. Only `apps/mobile-ios` and this file change.
`Localizable.xcstrings`, `GoatAppDestinations.swift`, `phone_policy.rs` and `apps/mobile/` are untouched.

## 1. The bug

Reported by the owner on 2026-12-25: Choose project > Folder path with `~/developer/new/700_projects/cli-jaw` was refused on Send with
`no project goat2-folder:~/developer/new/700_projects/cli-jaw`.

A draft in a folder has an ID of the app's own, `goat2-folder:<path>`. The app removed it from `start_thread` only for `goat2-folder:~`.
The host itself expands `~` in `cwd` when it makes a thread (`home_path.rs`, since 2026-12-04), so only the ID was refused. The app still
asks for the full path of `~/x`, so a missing folder is noticed before the thread starts.

| Way to start | Before | Now |
|---|---|---|
| New thread, and another computer of the fleet | the ID as `projectId` | `cwd` only |
| No project | `cwd: "~"` | neither field |
| `~/x` | sent as written | full path from `browse_directory` |
| Another computer of the fleet, `~/x` | the ID as `projectId` | `cwd: "~/x"`, expanded by that computer |
| Queued offline, by this or an earlier build | the ID as `projectId` | corrected when it is delivered |
| Work locally | the ID as `projectId` | `cwd` only |

The rule is in `NewTask/LiveGoatCoreClient+StartFolder.swift`.

## 2. The folder browser

`NewTaskFolderBrowserSheet` replaces the alert. It opens in the home folder of the computer. A name in the field filters the open folder, a
path lists what the computer has there, and Start here opens the folder once more before it is accepted.

Decisions:

- The answer uses the names on disk. `~/developer` works on a Mac although the folder is `Developer`, and threads are grouped by path.
- The host shows folders to a phone only over their own connection (`phone_policy.rs`, `BrowseDirectory` with a `machine`). For a computer
  reached through another one the sheet says so and takes a full path, which is checked when the thread starts.
- The texts are in `NewTaskFolderBrowserL10n.swift`. Besides the nine requested languages it has Russian, which the app offers. The app has
  no Traditional Chinese setting yet, so that text appears only for a locale that asks for it.
- `LiveProjectFolderBrowsingClient` now passes on the host's reason. Add project and Settings use the same client.

Known limits:

- The host answers a folder it may not read with an empty list (`browse.rs`), so the sheet cannot tell it from an empty folder.
- The host lists at most 1,000 folders. One beyond that is not suggested, but its full path can be typed.

## Checks

On `40669fa7f6`, the last commit with code, unless another one is named:

- Fail-first, on `d3b8ecd20c` (tests only): 10 of 11 tests of `Build33StartFolderTests` failed on the old code. The one about ordinary
  projects and worktrees passed.
- `swift build --build-tests` with warnings as errors: 0 warnings. The generic iOS Simulator build with warnings as errors passes too.
- `Build33StartFolderTests` (14) and `Build33FolderBrowserTests` (29): 0 failures on macOS, where the picture test is skipped, and 43 of 43 on
  `GOAT Dev iPhone` and on `GOAT Dev iPad`. The iPad needed three attempts: it did not boot once, and once a system service hung before
  any view of this branch was drawn.
- `swift test` without the three known hanging link tests of `Build26NewTaskListInboxTests`, on a very busy machine: 7,117 XCTest tests, 95
  skipped, 3 failures. 904 Swift Testing tests, 0 failures.
- `check-native-mobile-ratchets.ts --ios` and `check-discipline.ts`: 0 findings.
- 62 pictures of the sheet from the Simulator, in Light and Dark, English and Korean, narrow and with large text, were looked at.

Failures of the full runs. The branch changes none of these test files.

| Test | Alone | Base |
|---|---|---|
| `Build25SlowNetThreadOpenTests.testASavedApprovalWaitsForTheMachine` | 2 of 10 fail | not run |
| `Build31BotHistoryTests.testARefreshThatGetsAnOlderAnswerCatchesUpByItself` | 0 of 10 fail, 2 of 40 on `c1e8af1c78` | 1 of 40 fails |
| `Build26LiveVoiceWebRTCTests.testThePageTalksWebRTCWithTheSystemWebView` | 0 of 10 fail | not run |
| `SettingsProviderDraftRaceTests.olderResponsePreservesNewInteractionDraft`, only in a run on `c1e8af1c78` | 0 of 10 fail | 0 of 10 fail |

The approval test answers the held page before it is certain that the page was asked for, and then meets its own limit of 300 ms. This is
inferred from reading the code. It sends no message and starts no thread, so it does not reach the code changed here.

## Review

Opus 5.6 at high, one round on `e42dfbe2eb`: 0 P0, 0 P1, 4 P2, 9 P3. The four P2 and most P3 are fixed in `c1e8af1c78`. No review ran on the
later commits, because a second round follows only a P0 or P1.

Left open:

- A folder start that Build 32 saved after a lost answer goes out once more as it was. The host refuses it and the same Send starts it.
- New terminal sends a typed `~/x` as it is. The host expands it.
- `source:Enter a folder on %1$@. The thread starts there.` has no caller any more. The string catalog belongs to another lane.
- On an iPad the text for a computer whose folders cannot be listed still says "this phone".

NOT RUN: the app paired to a live Dev host (no iOS build of the native core was available on the build machine), a real device, a spoken
VoiceOver pass, CI, TestFlight, and a pull request with its screenshots.
