# 2026-12-19 — Android lane A7: pull requests

## Goal

Port the React Native pull request routes to the native Android app (`apps/mobile-android`) with the behavior of RN's
Android variant (`origin/goat2` `apps/mobile/src/features/pull-requests/**`, `features/threads/ThreadPullRequestsSheet.tsx`)
and a look that follows the native iOS trunk: PullRequests, ThreadPullRequests, PullRequest, PullRequestFiles,
PullRequestFile, PullRequestDiscussion, PullRequestReview, PullRequestReviewers, PullRequestLabels,
PullRequestFilterSearch, PullRequestEdit, PullRequestInlineComment and PullRequestGuideStop. Pass-2 rows U5-17..U5-21,
the destination behind U1-13, and pass-1 TICKET-32.

## Baseline

- Branch `goat2_nt_android_a7_pull_requests` from `goat2_native_android_trunk` `7122ab1cf4`, with lane A1's navigator
  (`goat2_nt_android_a1_shell_nav` `98ae355bd1`, PR #6547) and lane 12G (PR #6537 head `a66bf5f220`) merged in, both
  not yet on the trunk.
- Found on the trunk: an invented PR console (`features/pullrequests/PullRequestsScreen.kt` and friends: state pills plus
  Watched, a watch toggle on every row, an action console with Approve and Request Changes, Inspect Diff). Deleted.
- #6537's `PRInlineReviewScreen` is the thread review composer (RN `features/review`), which inserts review comments
  into a thread composer. The PR file route reuses its `ReviewDiffParser` and `ReviewWordDiff` read-only; no 12G file
  is edited.

## Plan

| Step | Owner | Files |
|---|---|---|
| Contract models, host calls with not-attached defaults, Preview data, route params, status, permissions, review drafts, chrome | lead | `features/pullrequests/data/*`, `features/pullrequests/ui/PullRequestChrome.kt` |
| Hooks in files of other lanes | lead | `core/GoatCoreClient.kt`, `core/PreviewGoatCoreClient.kt`, `ui/workspace/WorkspaceDestinations.kt`, `ui/features/thread/ThreadDetailScreen.kt` |
| List, filters, saved views, filter search, list states | worker (Gemini 4 Neon high) | `features/pullrequests/list/*` |
| PullRequest card: header menu, tabs, Overview, merge controls, agent tasks incl. Watch | worker | `features/pullrequests/detail/*` |
| Activity and Guide tabs, discussion, guide stop | worker | `features/pullrequests/activity/*` |
| Review, comment, edit, reviewers, labels, inline comment, draft persistence | worker | `features/pullrequests/sheets/*` |
| Files sheet, file diff with line selection, thread-linked sheet | worker | `features/pullrequests/files/*`, `features/pullrequests/thread/*` |
| Integration, contact-sheet walk, review, checks | lead | `PullRequestDestinations.kt`, tests |

## Decisions

- Host calls are one interface, `PullRequestCoreCalls`, which `GoatCoreClient` extends; every default returns
  `CoreValueResult.Failure(isUnavailable = true)` ("not attached") so the unbound and live clients show RN's
  unavailable states until M3-INT implements them. The Preview client delegates to `PreviewPullRequestCalls`.
  The old `loadPullRequests`/`loadPullRequestDetail`/`setPullRequestWatched`/`performPullRequestAction` calls stay
  on `GoatCoreClient` untouched (PR #6485 implements them); nothing in the app calls them now.
- Child route params ride in lane A1's `GoatRouteParams` through `PullRequestRoutes` builders and readers, so
  `navigation/` is not edited.
- `java.time` is not used (minSdk 24 without desugaring); `PullRequestTime` parses ISO timestamps.
- The thread screen's PRs pill opens the `ThreadPullRequests` sheet and is hidden while that route is closed.

## Results

Lane commits on top of the merged base: shared layer `e83306cba5`, shared-layer tests `e4fdf544dd`, files and thread
sheets `8ed89c8d8e`, list and sheets `136d4e4a03`, detail and activity `3b8a4a9d6c`, walk and navigation tests
`4d9185822e`, review round 1 fixes `dc547dda00`, review round 2 fixes `4ffe71d91b`, trunk merges `7d044cf8f7` (trunk `24a069cba7`, which holds lane A1 and #6537),
`e279873cec` (lane A4 look) and `a3ed2b7c1c` (trunk `b592a305e5`, lane A13), and `b246d230c5`, where the PR chrome
moved onto lane A4's shared header circle button, card and segmented control.

| Row | Result |
|---|---|
| U5-17 | RN filters (environment, state, involvement, labels, author, drafts, reviews, checks, sort, include upstream, project) and saved views, stored on the device and restored. |
| U5-18 | No row or header watch toggle. "Watch PR" is an agent task in the detail with RN's prompt and its open/canWatch gate. |
| U5-19 | PullRequest card with Overview, Guide (when the environment enables guides) and Activity, pull to refresh on every tab. |
| U5-20 | Header and toolbar open PullRequestReview in review or comment mode; file lines open PullRequestInlineComment; pending line comments go out with the review. |
| U5-21 | Couldn't load pull requests, Environment offline, No repositories found, No matching pull requests and Connect an environment, chosen as PullRequestsScreen.tsx decides. |
| U1-13 destination | The PullRequests card titled "Pull requests". The account menu row itself belongs to lane A1. |
| TICKET-32 | All of the above plus the ThreadPullRequests sheet ("Linked pull requests"), reviewers, labels, edit, discussion and guide stop. |

Process:
- Workers: five Antigravity Gemini 4 Neon (high) workers on disjoint folders (list, detail, activity, sheets,
  files and thread); the lead wrote the shared layer, wiring, hooks and fixes.
- Review: Codex `gpt-6.1-terra` xhigh, which wrote none of the code. Round 1 FAIL: P0 rotation lost typed text,
  P1 new-thread tasks led nowhere, P1 detail stale after writes, P1 out-of-order detail reads. Round 2 FAIL: P0 a
  closing review sheet could cancel its draft save, P1 detail reset on rotation (shell draft store in the key),
  P1 Activity and discussion reads unordered, P1 agent tasks with only archived links, P1 one file at 601 lines.
  All fixed with regression tests; the race and save tests fail with their fixes removed (observed).
- Decisions in review fixes: screen state holders live in the stack entry's ViewModelStore (`rememberRetained`),
  so they survive recreation and covering cards as RN keeps mounted screens; successful writes emit
  `PullRequestRefreshSignals`; reads are numbered; draft saves run on a process-wide scope.

Proof (observed on head `a3ed2b7c1c`, trunk `b592a305e5` merged; this devlog commit follows it):
- `:app:testDebugUnitTest :app:assemblePreviewDebug` with `--continue`: BUILD SUCCESSFUL. testPreviewDebugUnitTest 846
  tests 0 failed 6 skipped, testDevDebugUnitTest 846 / 0 / 6, testProductionDebugUnitTest 846 / 0 / 6,
  contactSheetPreviewDebug 8 / 0 / 0 (its walk opens the list, the card and the Activity tab), APK built.
- PR tests: 153 in 31 classes under `si.goat.mobile.features.pullrequests` (5 render tests skip without
  `A7_RENDER_DIR`).
- `node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`: 0 findings.
- Headless renders: 86 PNGs (43 screens and states, Light and Dark) from this head, plus six contact-sheet PR steps.
- Before the first trunk merge, 11 lane-12G tests failed in the full preview run on the old base (also on trunk
  `7122ab1cf4` merged with #6537 alone); on trunk `24a069cba7` and later they pass.
- This 15 GB host ran out of memory once when Kotlin compilation overlapped the test JVMs (the trunk now gives each
  Gradle and Kotlin daemon 4 GB); compiling first and testing second avoids it.

NOT RUN: emulator or device capture (no emulator on this host; evidence is headless Robolectric).
NOT RUN: live host calls (the live client, M3-INT, does not implement `PullRequestCoreCalls` yet).

## Fix-checks after the PR opened (#6616)

- Fix-check 1 (gpt-6.1-terra xhigh, continued from round 2, scope: the round-2 fixes): all five round-2 findings
  FIXED; one new P1: with the client out of the retained keys, a debug demo recreation (new Preview client per
  activity) left holders on the old client. Fixed in `62bbe0fde1`: `retainedKey()` includes the client's identity.
  `PullRequestRetainedClientTest` fails with the client removed from the key (observed).
- Fix-check 2 (same reviewer, scope: `62bbe0fde1`): FIXED, and one new P0: in demo mode that rebuilt the edit and
  inline comment holders on rotation and dropped unsaved text. Fixed in `a7cfcfbb47` at the source:
  `MainActivity` keeps the debug demo client in a ViewModel (as the application keeps the real client).
  `DemoLaunchDebugTest.theDemoClientSurvivesActivityRecreation` fails without it (observed);
  `PullRequestSheetRecreationTest` types into both sheets, rebuilds the activity and finds the text.
- Robolectric note: after a DropdownMenu selection the main window stops recomposing in this harness (an inline
  tab tap is also ignored), so the sheet test hosts the sheets directly instead of opening Edit title from the menu.
- Proof on `a7cfcfbb47`: preview, dev and production 849 tests each, 0 failed (production re-run with
  `--rerun`); contactSheetPreviewDebug 9 / 0; `assemblePreviewDebug` built; check-discipline 0 findings.
- Hooks added: `MainActivity.kt` (DemoClientHolder), `DemoLaunchDebugTest.kt`, lane A1's `ComposeWindowDriver.kt`
  (`typeInto`, `editableText`).

## Pass-6 follow-up (branch goat2_nt_android_a7_pass6)

Cut from `goat2_native_android_trunk` `a57dcb5ee0` after #6616 landed, then merged with trunk `a29569620c`
(one conflict, the Preview client's delegate list: both the pull request hosts and lane A8's host calls kept).
Scope: parity pass 6 rows N7-301..N7-308, the keeper's emulator finding, and lane A4's shared menu and header.
One commit per row, each with a test that failed on the code before it.

| Row | Commit | Fix | Red-first test (failure seen on the old code) |
| --- | --- | --- | --- |
| Walk finding | `bd23cb5157` | Preview PR environments are the Preview workspace's machines, so a streaming thread on an online machine lists its linked PRs | `ThreadPullRequestsMachineTest` ("Environment offline" for an online machine) |
| N7-301 | `e9b73e1b27` | A pushed list pushes the PR (and Request review) on wide screens too; only the embedded list selects the detail | `PullRequestListNavigationTest` (stack `[PullRequest]` instead of `[PullRequests, PullRequest]`) |
| N7-302 | `eaf1fb617d` + review fix | The split-pane thread shows the PRs pill and opens ThreadPullRequests | `SplitThreadPullRequestsTest` (no "PRs"), `ThreadPullRequestsRefTest` |
| N7-303 | `e5518728e2` | Overview lists changed files inline (header, breakdown, filter, viewed state, rows, footer); the toolbar Changed files button switches to Overview and scrolls there | `PullRequestOverviewFilesTest` (top route PullRequestFiles) |
| N7-304 | `b6a39bdd69` | The PR header is the first row of the Guide and Activity lists | `PullRequestTabHeaderScrollTest` (Activity title had no scrolling ancestor) |
| N7-305 | `f3c52da01e` | Guide and Activity lists end 104dp above the bottom (`PullRequestToolbarClearance`, shared with Overview) | `PullRequestTabToolbarClearanceTest` (last row 1212px, toolbar 1148px) |
| N7-306 | `3cbafa68ef` | The list loads its next page near the end (half-screen threshold) | `PullRequestListEndReachedTest` (page two never loaded), `PullRequestListPagingTest` |
| N7-307 | `fbfec05456` | A submitting review or edit sheet ignores scrim taps and drags (`GoatBeforeRemove`) | `PullRequestBusySheetDismissTest` ("busy blocks removal") |
| N7-308 | `68f33e7b07` | The wrench shows only when one of its actions can run | `PullRequestAgentWrenchTest` (wrench with archived-only links) |
| A4 look | `042ac7a95e` | Menus on `GoatMenu` / `GoatHeaderMenuButton`, card headers on `GoatTabHeader`, sheet headers on `GoatSheetHeader` | `PullRequestMenuMappingTest` |

- U5-19: the audit kept it partial only for N7-303, N7-304 and N7-305; with those closed, U5-19 is closed.
- Guide-disabled case: the assertion dropped from the walk-finding commit is covered by
  `PullRequestDetailViewModelTest.guideTabResetsToOverviewWhenGuidesDisabled` (turns guides off, refreshes, expects
  Overview).
- Known gap, asked of lane A4: `GoatMenuAction` has no tinted icon, so label filter rows lose RN's colour dot.
- Hooks in files A7 does not own: `ui/workspace/WorkspaceRailLayout.kt` (split-pane PRs pill, N7-302).
- Review: gpt-6.1-terra xhigh, round 1 FAIL with one P1 (the split pane named an empty machine for a thread missing
  from the list). Fixed by resolving the machine as the thread screen does (thread list, then the connected
  machine) and hiding the pill when none is known.
