# Android Beta .27, first slice: fewer redraws, one set of reply rules, small parity gaps

Branch `goat2_android_b27_perf_core_dedup_parity`, based on `pr/android-native-beta26` at 2f2214628a. No pull request: the Beta .27
integration takes the branch.

## Goal
A long running turn costs a phone less, the list of browser tabs and the answer to a request follow what the computer says, and Android stops
keeping its own copy of rules that the shared core has.

## Baseline & Audit Evidence
Two read-only audits of 2026-12-23, "FFI and wire compatibility" and "performance, memory, battery and network". A third one, on omissions and
parity, was named in the brief but did not arrive, so its items were done from the brief alone.

Observed on 2f2214628a with the new tests:

- 1,000 pieces of thought and command output in one second made 1,000 thread snapshots. Each one projects the whole feed.
- One piece of a thought cost 0.26 ms at 4,000 characters and 25.7 ms at 400,000, to keep a line of 120.
- Five words at the end of a Markdown reply drew 55 blocks, of which 5 had changed.
- A second list on one subscription left closed tabs open, and a list that was not complete removed open ones.
- With a computer and its hub both paired, a request id led to the hub's summary.

## Decisions
- **48 ms for thoughts and command output** (`core/rpc/LiveTurnWriter.kt`). One window per thread. The first piece shows at once, a new row
  too, so rows keep the order in which they began. What waits is shown before an item or a turn ends and before a page or a caught-up frame
  is put in. A piece that waited never restarts a turn that ended meanwhile, but a new one does.
- **The line of a thought** (`LiveGoatCoreClientFeedParser.thoughtLine`) comes from the first 2,000 characters, without a link that is cut off
  there, and from the whole text when those give too little. The start read last is kept with its line. Finished thoughts use it as well.
- **Bot replies** (`GoatBotReplyText.kt`) ask the shared core what is silent and what is shown. `GoatBotReplySanitizer.kt` (684 lines) is
  gone. A settled reply is asked about once and kept in the cache that is cleared when memory runs low, because the chat is projected for every
  update and each question crosses into Rust. The old check for a silent beginning is the `streaming` flag of the shared function.
- **No second pass in Kotlin after `sanitize_assistant_reply`**, also for threads. The core says that none is needed, and the second one could
  cut words about a tag that the core keeps on purpose.
- JVM tests have no Rust library. `Beta18NoReplySuppression` stands in for it there, with about 25 more lines.
- **Browser tabs**: only a list whose end says `tabsComplete` removes tabs. With a computer that does not send it, a tab whose close was lost
  stays until the connection starts again.
- **Request ids** lead to the computer that asks, and to a whole record before a summary. A connected hub still comes before a computer that
  is not connected. The id of a card always leads to its own record.
- **Menu headings** are translated where they are drawn, in all three menus, also for "/", "$" and "#". The descriptions of rows are still English.
- **Find** opens the row of another bot in the bot chat. Threads have no Find over messages on Android.

## Verification Proofs
- Red first: 12 regression tests failed on the code before their fix. Two of the faults came from this slice itself: a late piece that brought
  back an ended turn, found while reading the diff, and a line that froze with half a link, found by the review. Four more tests (the first
  and the last piece, a finished thought, the unchanged line, one question to the core for each reply) guard what is new or stays.
- After: 22 snapshots for the same second (21 windows and one new row), 2 to 6 microseconds for a piece of a thought at both lengths, 5 blocks.
- The two shared functions were called in a Linux build of the Rust library from 7fed93807d with 35 texts of the Android tests and the 27 shared
  vectors of `botNotifyDedup.parity.json`. All answers match. `internal_delivery` did not change between that commit and the base.
- Full `:app:testPreviewDebugUnitTest` on JDK 17 with stub bindings at 102e954b79: 4,806 unit and 678 Compose tests, 0 failed, 14 skipped. After
  it only a test and this file changed: `Beta27PerfUiTest` waits for the text in place of a fixed time, and its 3 tests pass.
- Independent review of d3c884b619 (claude-opus-5-6, high, reading only): PASS, no P0, P1 or P2, five P3. Three are fixed in 102e954b79, which no
  reviewer has read: a piece that arrives during a reset, the line with half a link, and a tight time limit in a test. Two stay as they are, see below.
- Main Kotlin code against the base: 305 lines added, 761 removed (-456). 684 of the removed lines are the reply rules.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings. The largest changed Kotlin file has 786 lines.
- NOT RUN: the app with the real bindings, a device or emulator, a live host, frame times, battery, the Compose compiler report, screenshots, and
  CI. No Rust or iOS file changed.

## Remaining Risks & Next Steps
- The feed is still projected on the main thread, about 21 times a second while a turn runs. Moving it needs `ThreadFeedState` without
  mutable sets first.
- A reply that is still written asks the core twice for each of its texts. The cost on a phone was not measured.
- A tab opened from the phone that closes before the computer knows it survives one complete list. That protects a tab that was just opened.
- The comment in `GoatBotHandles.kt` says that iOS reads the same endings. That is so on `goat2_ios_bot_cross_thread_ux` (4a013a0e58), which is
  not in this base.
- iOS has the same two faults with tabs and request ids (P1-1 to P1-3 of the audit). They are not part of this branch.
