# iOS Build 28: release

## Goal

TestFlight 1.0.0 (28) of the native iOS app, uploaded before its pull request merges. The base and its decisions are in
`2026-12-24-ios-build28-integration.md`. The five lanes have their own entries, `2026-12-24-ios-b28-l1` to `l4` and
`2026-12-24-ios-confirm-dialogs.md`.

## Baseline & Audit Evidence

- Built and uploaded from bba27b6504, on goat2 ca14ee31d9. Later goat2 commits are left out on purpose, so the new bot faces are not in
  this build. The commits after bba27b6504 change one test and these records.
- App Store Connect build 7ae2829b-d243-469d-86a8-e514d0125789. Processed as valid and in testing for Internal and GOAT 2 Native Beta
  since 2026-12-24 05:43 KST.
- The five lanes merged without a conflict. `PullRequestDetailViewModel.swift` keeps the check for new commits of lane 1 and the
  confirmed action of lane 5.

## What the release added

- **Dialogs that did nothing (lane 5).** SwiftUI cleared the state of a dialog before the action read it. Remove computer, rename and
  delete thread, sign out, pull request actions and others now get their value when the button is built.
- **Merges.** When a merge queue disappeared while the question was open, the merge could take a commit the question was not about. It
  now stops and says that there are new commits.
- **Google apps.** All six stay shut until the app itself can ask before a sign-out deletes data
  (`googleDisconnectPurgeConfirmationUIImplemented`, false in this build). A computer cannot open them.
- **Pull to refresh** no longer calls a computer unreachable when its connection came up between two checks.
- **The slash menu** of a thread translates the header of its skills.

## Size

| Bytes | Build 27 | Build 28 | Change |
|---|---|---|---|
| Signed IPA | 85,968,120 | 87,314,982 | 1.6% larger |
| Archived main binary | 105,423,328 | 106,732,592 | 1.2% larger |
| Rust library, device slice | 56,351,944 | 56,752,464 | 0.7% larger |
| Rust library, simulator slice | 56,244,608 | 56,646,984 | 0.7% larger |

## Review

Independent review by Claude Opus 5.6 at high effort, reading only.

| Round | Range | Result |
|---|---|---|
| 1 | the five lanes together, 3176f5672e | PASS, 0 P0, 0 P1, 3 P2, 5 P3. The merge P2 is fixed in 7e67b40bc1 |
| 2 | 3176f5672e..bba27b6504 | PASS, 0 P0, 0 P1, 1 P2, 2 P3 |

The hook test in 29761394e3 came after the review.

## Verification Proofs

On bba27b6504, the uploaded commit:

- On another Mac with macOS 27.0: `swift build --build-tests -Xswiftc -warnings-as-errors` with no warnings, and the full `swift test` with
  6,419 XCTest, 88 skipped, 0 failures, and 871 Swift Testing passed. `testTheWorkDotStopsWhenTheAppGoesAway` passed 20 of 20, and the
  three link tests of `Build26NewTaskListInboxTests` passed.
- Rust framework: 2,944 exported functions in each slice, 2,902 in Build 27. No `ring`.
- Archive and both Release simulator apps with the core linked: 0 warnings. Discipline 0 findings, ratchets passed.
- Signed IPA: Apple Distribution, 1.0.0 (28), release Pen channel, signature verified, dSYM matches the binary.
- Release app of the shipping variant: opens past the splash screen into the live UI.
- Release Dev variant on the iOS 27.0 simulator, paired to isolated seeded hosts and driven through Phone Use:
  - Remove computer, rename thread and delete thread do what was confirmed.
  - An open thread stayed open for the 79 seconds it was watched after the second computer stopped.
  - Korean typed on the iOS keyboard, long Korean replies while they stream, and a bot chat left and opened again twice.
  - Gallery: opens at 2/4, swipe left 3/4, swipe right 2/4, swipe down closes it.
  - All six Google apps say "Not available yet" and Gmail has no sign-in button. Other apps keep their actions.
  - Chips of Threads and Pull requests in Light and Dark: level, 34 pt, no grey band and no cut shadow.

### Simulator tests with the Rust core linked

CI does not run these. iOS 27.0, 259 classes: 3,209 tests, 15 skipped, 15 failed. No P0 or P1 fault was found in the 15.

- 12 are in the table of `2026-12-22-ios-native-build23-release.md`. One of them is an app fault, P3: a scheduled task row shows the first
  line of its prompt and not the task name.
- `testR17C_ThreadPageProjectionLifecycleRequestsAndSuppressionParity`: the pull request of Build 26 called it an app fault. It is the test
  data. A computer sends the kind of a Codex hook request inside `item`, and the test had it one level up. With the right data it
  passes with the core linked, and the notice appears.
- `testAllSevenPullRequestMenusAre34PointsHighIn44` passes alone and fails after other suites. The image it measures is then the
  placeholder SwiftUI draws for a view its image renderer cannot draw. The running app shows 34 pt.
- `testStorageMeasuresAndClearsCacheFilesButKeepsStagedAttachments` passes alone. It compares two measurements of a cache folder that
  the system can write to in between. `testMachinePurgeEmptiesTheURLCaches`, known from Builds 23 and 26, failed once in a repeat.

## Landing on goat2

goat2 1af3058766 was merged into the branch after the upload. This part is not in TestFlight Build 28.

- One conflict, in `GoatCoreModels.swift`: `chatThreadIDs` of Build 28 and `faceFacts` of the 3D faces (#7165) stand side by side.
- The first connection page of #7165 gave four compiler warnings about actor isolation. Its constants are now `nonisolated`.

The checks on the merged head are in the pull request.

## Open Gaps

1. The feed went blank for a moment twice while long replies streamed. The app logged it (`Thread feed blank`, row `streaming-tail`), its
   rescue ran, and the text was there afterwards. How long it was blank is not known, because only the start is logged. Not compared with
   Build 27, so lane 3 is neither shown to be the cause nor cleared.
2. P2: if a later computer version deletes Google data on sign-out, this build does not warn before it. No computer does that today.
   The computer should delete only when the request says that the person agreed.
3. P2: an open thread can close at a cold start with two hubs, when only the slower one knows its computer. Older than this build.
4. P2: after a failover, the header, Board and computer use history of a new task can ask the wrong computer until the thread is
   opened again. Sending and stopping are not affected.
5. Right after both seeded hosts were paired, the first showed as offline until pull to refresh and Retry. Both ran on one Mac and
   shared a direct port, which is the likely cause. Not tried with two separate computers.
6. The Rust library has no debug symbols in App Store Connect, so its frames in crash reports have no names.

NOT RUN: a physical phone, real machines, two real paired computers, a list with real pull requests, a merge on GitHub, sign out and the
other fixed dialogs on a device, an iOS 18 or 26 simulator, and the rest of the test suite with the Rust core.
