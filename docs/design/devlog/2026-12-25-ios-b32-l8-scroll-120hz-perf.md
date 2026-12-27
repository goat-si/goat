# iOS: long threads scroll in small steps

## Goal

The owner reported on 2026-12-25, with Build 31 on an iPhone, that threads scroll without faults but feel slightly hitchy. The aim was 120 Hz without
losing the stability of Builds 27 to 31.

**Result:** the long stalls are much shorter. 120 Hz is not reached. Frames that bring rows still take longer than 8.3 ms, and there are more such
frames than before, each much shorter.

## Baseline

`origin/goat2` at `16b09f6feef96d432b06a1c33f995aa1b8146d0b`.

## Causes

1. Up to 10 rows came and up to 49 went in one frame.
2. Each of those changes evaluated the rows that were mounted already: 1,700 to 2,000 evaluations in 300 frames of a thread of short messages.
3. A long reply was laid out whole in the frame it was mounted in.

## What changed

- **Window** (`ThreadFeedWindow+Steps.swift`, `ThreadFeedTicker.swift`): one row per step at normal speed and three in a fast scroll, up to 2.6 visible
  heights or 30 rows ahead. Rows that could show within the next frames come at once. While the reader moves, far rows go only when there are too many,
  six in a frame, or as many as came when there are far too many.
- **Rows** (`ThreadFeedRowHost.swift`): a row is compared by its value, its thread and one object with its actions. A change of the window alone does not
  evaluate mounted rows.
- **Preparation** (`ThreadFeedPreparer.swift`, `ThreadCodeHighlightCache.swift`): settled replies up to two visible heights beyond the mounted rows are
  parsed and highlighted off the main thread. Their strings are built on it, in slices of about a millisecond. Leaving the thread and a memory
  warning cancel the work.
- **Long replies** (`ThreadFeedRowBuild.swift`): laid out in parts while they are off screen, and completed at once when they come near.
- **Offset** (`ThreadFeedOffsetKeeper.swift`): inside the covered range a scroll event compares two numbers and stops. A step that can move the
  reader's row is laid out in its own frame, and the row is put back in the same call. The keeper is still the only one that moves the feed.
- **Rarely used views** (`ThreadPresentsOnDemand.swift`): the fork dialog and the picture preview join a row when they are first needed.
- The display link stops in the background and when the feed is left.

## Benchmark

One recorded comparison: five alternating pairs on `GOAT Dev iPhone` (simulator, Mac Studio), app code built with `-O`, main thread CPU time per
frame. Other work ran on the Mac (load 10 to 22). The code is that of `21a46dd64d` with log lines added. The mixed thread has 128 rows (prose, lists,
code, tables), the short one 300. "Over budget" is the sum of the time above 8.3 ms in all frames of a pass. Medians, before / after:

| Pass | p95 ms | p99 ms | Longest ms | Over budget ms | Frames over 8.3 ms | Frames over 16.6 ms |
|---|---|---|---|---|---|---|
| mixed, up, cold | 47.9 / 30.2 | 130.3 / 41.0 | 214 / 53 | 1801 / 1190 | 22 / 88 | 22 / 50 |
| mixed, down | 35.4 / 29.0 | 104.6 / 44.9 | 197 / 79 | 1452 / 1198 | 22 / 78 | 22 / 52 |
| mixed, up again | 39.0 / 32.3 | 121.5 / 46.3 | 192 / 62 | 1599 / 1258 | 26 / 77 | 26 / 55 |
| mixed, slow | 5.0 / 5.6 | 17.4 / 15.9 | 89 / 44 | 171 / 137 | 5 / 17 | 5 / 3 |
| short, up, cold | 72.2 / 29.5 | 83.3 / 33.7 | 92 / 42 | 2101 / 1814 | 37 / 131 | 35 / 90 |
| short, down | 55.2 / 27.0 | 68.7 / 33.5 | 76 / 64 | 1690 / 1698 | 37 / 130 | 37 / 101 |
| short, common speed | 6.1 / 13.1 | 60.5 / 16.4 | 74 / 46 | 655 / 564 | 14 / 134 | 14 / 3 |
| short, very fast | 89.2 / 37.8 | 91.3 / 38.0 | 91 / 38 | 998 / 744 | 21 / 36 | 21 / 34 |

- Evaluations of mounted rows: 75 to 1,977 in a pass before (8 or 9 in the slow one), 0 in all 40 passes after. Most rows removed in one frame: 49 before, 6 after.
- Blank frames and rows that moved further than the finger: 0 before and after.
- **Under heavier load the short thread was worse.** In three earlier pairs, with a load up to 46 or a test suite beside them, its time over budget
  went from 1741-2332 to 2569-2682 ms (cold) and from 602-833 to 817-1072 ms (common speed). The mixed thread was better there in 11 of 12 passes.

## Verification

Red first: the frame tests fail on the baseline (repeated evaluations, rows per frame). `testAClosedThreadIsFreed` fails with the store as it was before
the review.

On `21a46dd64dfe02e18a9eeceb899894a67be88c4d`:

- `swift build --build-tests`: 0 warnings.
- `swift test`: five full runs, each with 6,905 XCTest tests, 92 skipped and **1 failure**, and 904 Swift Testing tests without one. **No run was free of
  failures.** It was another test each time. The first three also fail now and then on the baseline when run alone:

  | Test | Failed on the baseline | Failed on this branch |
  |---|---|---|
  | `Build16SoakMemoryLeakKillerTests.testP0_3_…` (handler not released within 40 yields) | 2 of 25 | 1 of 25 |
  | `Build26LiveVoiceWebRTCTests.testThePageTalksWebRTCWithTheSystemWebView` | 4 of 25 | 1 of 10 |
  | `Build31HistoryOscillationTests` (`testARefreshAfterTheStoreLostTheThreadReadsItAgain`) | 6 of 25 | 4 of 25 |

  The fourth, `testCGateR1_P1_3_WatchdogRespectsHealthyExponentialBackoffWithoutClobbering`, failed in 2 of 25 runs alone on this branch. The fifth was
  `testReconnectRetriesPastThree4404FailuresAndShowsOfflineWhileDown`. Neither was compared with the baseline. The load was 20 to 50. The record of
  Build 32 has a full run without a failure on another Mac, for the other eight lanes without this one.

  The history test uses the store and the view model without a feed, and this branch changes neither.
- `GOAT Dev iPhone` simulator, debug build: 1,289 tests of 116 classes (Builds 15 to 32, `ThreadFeed*`), 2 skipped, 0 failures.
- Native ratchets for iOS and the discipline check: 0 findings. No touched Swift file has more than 800 lines.

The commit after it (`d0539361e9`) changes this file and the wording of one test comment. Build 32 took the branch there.

Reviews:

- The plan was audited twice by Terra. Both rounds failed it. The findings were answered in the code, and no third audit was run.
- Code, Claude Opus 5.6 at high effort. Round 1 on `8a4c7fbe91`: 1 P1 (closed threads stayed in memory), 2 P2, 4 P3. The P1, both P2 and two P3 were fixed.
  Round 2 on `21a46dd64d`: PASS, no P0, P1 or P2, 3 P3.

NOT RUN: a real iPhone. All times are from the simulator, so 120 Hz on a device is not shown.
NOT RUN: three tests of `Build26NewTaskListInboxTests` on macOS, which hang there waiting for a mouse-up (`testALinkInADecisionOpensItsThread`,
`testALinkInAQuestionOpensItsThread`, `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`).
NOT RUN: screenshots in Light and Dark. The PR that takes this branch needs them.
NOT RUN: tests after a merge with the current `goat2`.

## After Build 32: the first thread of a process

Not in Build 32. For Build 33.

The runs above had twice evaluated mounted rows again, both times in the first launch after a build. On the joined Build 32 code (`3ebdadcc79`, debug
build) it could be reproduced with the mixed thread as the first test of its process. SwiftUI reported `ThreadFeedRowHost` as changed at nearly every
step of the window, although it was equal. It was seen only early in a process. Runs with other tests before it did not show it.

| `ThreadFeedRowHost` holds | First launches with repeated evaluations |
|---|---|
| the row itself (Build 32) | 6 of 9 |
| one object, a new one each time, compared by its content | 5 of 10 |
| one object, the same one while nothing changes | 0 of 13 |

So the actions of the feed now remember, weakly, what each mounted row is made from. The numbers show that the same object
matters. Why is a guess: SwiftUI may compare bytes until it knows the layout of a type. The palette had a similar fault (`009d00126f`).

`testAFastScrollThroughAMixedThread` checks the first pass again. It only proves this as the first test of its process, so run it alone and
several times before a release: `xcodebuild test-without-building ... -only-testing:GoatMobileiOSTests/Build32ScrollFrameTests/testAFastScrollThroughAMixedThread`.

Verification: `swift build --build-tests` with 0 warnings and 47 focused macOS tests with 0 failures on this branch. On `3ebdadcc79` with this change,
476 simulator tests of 59 feed and Build 32 files, 3 skipped, 0 failures.

Review by Claude Opus 5.6 at high effort on `07329435e3`: PASS, no P0 or P1. One P2 (the test of the weak reference proved nothing) and the wording here
were corrected after it.

`swift test` on `1d0ca86e26` (load 26 to 82 on the same Mac): 6,906 XCTest tests, 92 skipped, 2 failures, and 904 Swift Testing tests, 0 failures.
The failures were `testP0_3_…` from the table above and `testARefreshThatGetsAnOlderAnswerCatchesUpByItself`, a history test that was not compared
with the baseline.

The Native iOS job on a GitHub Mac (run 51746109232, `aff7b029d1`, macOS runner with Xcode 27.2): the build with warnings as errors passed. 6,909 XCTest
tests, 93 skipped, 3 failures, and 904 Swift Testing tests, 0 failures. The six tests that failed now and then on the loaded Mac passed, and so did the three that hang there. The failures:

- `HostMarksRenderTests.testThreadRowsInTheComputersArrangement`: ImageRenderer on macOS 27.2, corrected on the Build 32 branch (see
  `2026-12-25-ios-build32-ship.md`). This branch is older than that.
- `Build28PerfPacingTests`, two tests just over a limit of time: 0.102 s of 0.1 s, and 12 page reads of 11. They test the pace of events and not the feed.
  They were not compared with the baseline.

The job stopped there, so its iOS Simulator build has no result. No run of this branch has been free of failures.

NOT RUN: a benchmark against the baseline with this change, a Release build, and a real iPhone.

## What is left to 120 Hz

A profile of the thread of short messages (main thread, app code built with `-O`, without the time of the test itself): about 63 % of the busy time is
SwiftUI updating its graph, and about 5 % is the creation of text views. More caching of text would not change much.

Two experiments on `1d0ca86e26`, each in three alternating pairs, load 40 to 190. Neither is in the code. Median time over budget, now / experiment, in ms:

| Pass | Rows in groups of about 8 | A hosting controller for each row |
|---|---|---|
| mixed, up, cold | 2382 / 2259 | 1747 / 2655 |
| mixed, down | 2145 / 1865 | 1435 / 1764 |
| mixed, up again | 1767 / 1686 | 1602 / 1566 |
| mixed, slow | 186 / 153 | 153 / 134 |
| short, up, cold | 2859 / 2703 | 2703 / 2205 |
| short, down | 1928 / 1708 | 1794 / 1940 |
| short, common speed | 1021 / 907 | 931 / 885 |
| short, very fast | 1067 / 1043 | 928 / 1223 |

Groups save 2 to 18 %, and separate rows help in some passes and hurt in others. A step with one short row took 11 to 15 ms in all of them, and the limit
is 8.3 ms.

What it costs to show one row by itself, outside of the feed and with all text prepared (simulator, app code with `-O`, load 26 to 54). The range of the
medians of three runs with 36 rows each, in ms:

| Row | New SwiftUI row | Reused SwiftUI row | New text view | Reused text view |
|---|---|---|---|---|
| short question | 5.8 to 6.4 | 5.9 to 7.6 | 2.8 to 3.1 | 1.2 to 1.5 |
| short answer | 6.6 to 8.2 | 5.4 to 7.0 | 2.4 to 3.2 | 1.1 to 1.3 |
| question in the mixed thread | 5.5 to 6.9 | 4.8 to 6.5 | 2.2 to 2.7 | 1.0 to 1.3 |
| long answer in the mixed thread | 55 to 56 | 57 to 60 | 19 to 20 | 19 to 21 |

- To use a SwiftUI row again saves little or nothing, so a list that reuses its cells would not be enough while the rows are SwiftUI.
- One SwiftUI row takes most of a frame before the feed has done anything. Rows of plain text views leave room for the rest.
- A long answer is too much for one frame in every form. It has to come in parts.
- The text views are a lower bound. They show the bare text without its Markdown, bubble, buttons or time.

So 120 Hz needs the usual messages drawn without SwiftUI, and long answers split into parts. That is a change of how messages are drawn, with a risk for
the stability of Builds 27 to 31 and for selection, links and VoiceOver. It needs the owner's decision, and numbers from an iPhone first.

## Known limits

- The end of the display link after a feed change removes a half built reply was checked by reading only.
- The test for a setting that changes under the parser changes the text size, which clears the same caches. It does not change Render math itself.
- Times on delivery cards and titles of scheduled tasks can stay old a little longer, because a drag no longer draws every row again.
- A setting that changes while a very long reply is parsed ahead waits for that reply.
