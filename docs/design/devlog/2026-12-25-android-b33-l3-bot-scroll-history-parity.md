# Android Beta .33, lane 3: Bot Chat and thread history

Branch `goat2_android_b33_l3_bot_scroll_history_parity` off `origin/goat2` at `039284051d7dae5322ed0c14946bb1ec2e9afaa5`. Only `apps/mobile-android` and this file
change. No Rust crate, FFI, `Cargo.lock` or Gradle setting changes.

## Goal

Find out which of the history bugs the owner met on iOS Build 30 and 31 also exist on Android, and fix those. The iOS work is described in
`2026-12-24-ios-b31-l3-bot-scroll-sync-composer-logo.md`, `2026-12-24-ios-b31-l4-thread-history-oscillation.md` and
`2026-12-24-ios-b32-l3-feed-newline-find-bot-jump.md`.

## What Android had

| iOS bug | Android before | Now |
|---|---|---|
| Bot Chat stops on the way up | Yes. One failed page, a page without a row, or a page of tool calls ended it | Goes on to the first message, offers Retry after a failure |
| Position lost when a chat is opened again | Yes. Each screen kept its own position, and the newest page replaced all rows | The position is kept with the thread |
| Rows past 400 dropped | No limit | Guarded by a test with 950 messages |
| A reply and its copy on two pages show twice | Bot Chat no, thread yes | One rule for both |
| `list_bots` without a machine | Never sent | Guarded by a test |
| Loaded history goes after an absence | Yes, in Bot Chat always, in a thread when a page lands after a gap | It stays above a marked gap until the lines between are there |
| A running thread switches between all pages and the newest one | Yes, when a turn writes more than a page between two refreshes | It only grows |
| No way to the end in Bot Chat | Fixed in Beta .31 | The jump now ends at the newest row also when rows come in on the way |
| An open group of tool calls closes when an older page adds to it | Yes | It keeps its first name |

## How it works now

- `ThreadPagePlacer` decides for threads and bot chats where a newest page goes. Rows from before the page always stay, unless the computer began the
  log anew. `LiveGoatBotThreadPages` has no position of its own any more and loads older pages through `LiveThreadOlderPages`.
- `ThreadDetailSnapshot.gaps` names the lines that are missing. Live lines, replays, backfill parts and pages take their lines out of it. The feed
  and Bot Chat draw "Loading the messages in between…" there, in nine languages.
- Above a gap an open request only asks while the computer still lists it. Checkpoint numbers and "Work locally" wait until no gap is open.
- A gap is filled up to 600 lines, or 2,000 when somebody loaded older messages. After that the older rows go and "Load earlier" continues from
  there without a hole. iOS Bot Chat has the same limit.
- A line that is too large, or that the computer cannot read, costs only itself. After five failed reads the mark says that the messages did not load.
  Bot Chat offers Retry in the same row, a thread in the notice above its feed.
- An answer in the log also counts for a request that comes with an older page, or whose answer was inside a gap.
- Bot Chat asks for older messages for as long as the start is on screen, up to 12 pages for one message.
- Rows that come in below the reader do not move him. Bot Chat uses the place rule of the thread feed (`feedPlaceAfter`).
- `ThreadWorkGroupNames` keeps the first name of a tool group, in the current feed and in the older one.

## Tests that describe the old behaviour

Three tests expected loaded rows to go when a page lands after a gap, and now expect them above the mark: `c7` (renamed to
`c7_aNewestPageAfterAGapKeepsTheRowsAboveIt`) and `c8` (`c8_anOlderPageStillBelongsAboveTheRowsItWasAskedFor`) of `Beta25ScrollUpPaginationTest`, and
`nothingMoreIsLoadedForAThreadThatWasLeft` of `Beta24SlowNetThreadOpenTest`. `r13_messagesStayWhileTheThreadIsReadAnewDuringALoad` of
`Beta25BotActiveTurnReentryTest` now answers twice, because a page that was asked for before the log began anew is asked for again.

Two older Bot Chat tests changed with the older pages. `d4_botChatLoadOlderHistoryTerminatesSpinnerOnEmptyPageAndError` of `Beta14RealBugParityTest`
expected the general error message after a failed page, and now expects the Retry row at the top of the chat.
`build5_loadOlderHistoryStopsWhenHostReturnsEmptyPage` of `LiveTF5CBotsMcpLibraryTest` expected the first empty page to be the end of the history. That
was the stall. One load now goes through at most 8 empty pages, then the chat stops asking by itself and offers Retry.

## Review

Round 1 (Opus 5.6, high) read `50d129b068`: 0 P0, 2 P1, 6 P2, 2 P3.

| Finding | Result |
|---|---|
| P1: an answered request asks again after an older page or a filled gap | Fixed, two tests |
| P1: a bot chat on a Hub that no computer has listed yet hides a hole after a reconnect | Fixed, one test |
| P2: a gap that could not be read looks as if it still loads, and a line that is too large blocks it | Fixed, two tests |
| P2: a gap closes at a line the computer cannot read | Fixed, one test |
| P2: a second replay without a cursor forgets the first gap | Fixed, one test |
| P2: Bot Chat offers nothing older after the log began anew | Fixed, one test |
| P2: a page of the old log can land right after a reset | Fixed, no test: it needs two threads at one moment |
| P2: the way through another computer outlives its use | Fixed, one test |
| P3: a new gap reads lines again that are already here | Open. It costs requests, and in a very long gap older rows can go earlier than needed |
| P3: the jump to the newest message can stop when a gap fills on the way | Fixed, no test |

The nine tests failed on `50d129b068` before the fixes.

Round 2 read `3786ec9389`: PASS, 0 P0, 0 P1. It confirmed the fixes and named five more P3, all fixed after it and not reviewed again: the rest of a
stuck gap keeps saying so, the row of a gap is neither found by Find nor counted as a new message, a line that is too large is translated in Bot Chat,
and a second tap on the jump button keeps its place.

## Verification

Red on `039284051d`: 16 of the first 24 tests in `Beta33BotHistoryTest`, `Beta33BotTranscriptScrollTest` and `Beta33ThreadHistoryGapTest`. One of the 16,
`aReaderWhoFollowsTheEndAndThenScrollsUpGetsOlderMessages`, failed because of its own scroll helper and is only a guard.

Green on `2dc9321e49`, JDK 17:

- `:app:testPreviewDebugUnitTest` with the test classes compiled anew: 5,458 tests, 0 failures, 24 skipped. The task also runs
  `testPreviewDebugComposeUnitTest`: 727 tests, 0 failures, 1 skipped.
- `node scripts/check-discipline.ts`: 0 findings. `node scripts/check-native-mobile-ratchets.ts`: 4 of 4 pass.

Three full runs before that ended or hung with a full heap in `rs6_reconnectReplaysRetainedHostAndThreadSubscriptionsWithLatestCursors` of
`WaveWireAndroid5Test`. The wait before a reconnect comes from a seed counter that all tests of the process share. About one position in 300 gives
0 ms, and that test has a clock that stands still and no dial, so it tried again without end. New tests move the position. The test has a dial now. On
such a seed it dialled 200 times before, up to the limit of the proof, and once after.

NOT RUN: an emulator or a phone, so there are no screenshots. The scroll tests run in Robolectric.
NOT RUN: a real computer with a gap, a line that is too large, or a Hub that is not listed. The tests use a scripted computer.
NOT RUN: iOS, Rust and web checks. Nothing there changes.
