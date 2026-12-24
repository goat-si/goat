# iOS: a running thread keeps its history and its reader's place

## Goal

Reported by the owner on 2026-12-24 with Build 30 on an iPhone: a running thread that is opened for the first time switched between all loaded
pages and only the newest one, with "Load earlier messages" on top (4 pages, 1, 5, 1, 6). A drag up was undone, or ended at the first message.

## Baseline

`pr/ios-native-tf31-build31` at `d5cc3eefae830c5cc195b79190e094c844b374af`.

## Causes

The pages:

1. A turn can write more than one page between two refreshes. `ThreadHistoryPageStore` then replaced the held lines by the newest page until the
   lines between had arrived. A first open makes this likely, because the replay of the subscription shares the connection with those reads.
2. When nobody had paged back yet, the held lines were dropped for good.
3. More than four such gaps in a row dropped the oldest lines, the ones the reader had loaded.
4. An older answer that came after a newer one was taken for a log that had started again.
5. A thread that was dropped from memory while another screen covered it came back as one page.

The reader's row:

6. The page of a long turn starts after `run.started`. The feed then knew the running turn only from a tool in progress, so between two tools all of the
   turn folded away, and unfolded with the next tool.
7. "Working" stands above the first loaded row. `ThreadFeedOffsetKeeper` held on to it, and an older page moved it, with the reader, to the top.
   The loader saw the same first row and read on, up to the first message.
8. A tool group was named after its first call. Earlier calls gave it a new name, so its row was lost and an open group closed.

## What changed

- Held lines stay above a gap (`ThreadHistoryGap.swift`). A notice marks the gap until its lines arrive. Requests, plans and runs above it are
  shown only as far as the missing lines cannot have settled them.
- The Inbox, the queue and the saved page still read the newest unbroken lines only.
- A page names the epoch of its log. Another epoch replaces everything. The same epoch with an earlier end is a late answer and takes nothing away.
- An open screen holds its thread in the store, also while it is covered and after a memory warning.
- The running turn comes from the `activeRunId` of the thread's card, also while a request waits. A turn whose end is in the log is over.
- "Working" and folds that are open before and after a page no longer say where the reader is.
- A tool group keeps the name it was first shown with. The parts of a group that a notice splits have names of their own.

## Decisions

- A thread that is followed at its end is trimmed at 800 lines (300 before), so earlier messages can be offered again there. It is never trimmed
  while its reader is away from the end or has paged back. Without a limit every refresh of a long run would project all of it.
- Hosts name the epoch since `e4b263fa05` (2026-12-23). For older ones a line that both pages have tells the logs apart. When an older host shortens
  a log and keeps the lines before the cut as they were, the app shows the old end until the log has grown past it.
- Two tests changed because they described the old behaviour or an impossible log: `Build26ScrollUpPaginationTests` expected one page during a gap,
  and `Build26LiveVoiceWebRTCTests` started a log again under the same epoch.

## Verification

Red on the baseline:

- Message counts of 400, 100, 600, 100, 800, 100 while newest pages arrived. After a late answer 471...570 were left of 101...570.
- With the rule for "Working" taken out of the fixed code, the simulator test of the older pages failed.
- The offline case of the second review failed before its fix (`testATurnThatRunsStaysOpenWhenTheConnectionDrops`).

On `f4bd76131ac45e6901c0061523d6ed8827649ec5`:

- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings.
- `swift test`: 6,791 XCTest tests, 92 skipped, 0 failures, and 904 Swift Testing tests, 0 failures. An earlier run on the same commit had one failure,
  `testP0_3_LiveClientAndMemoryHandlerDeallocateCleanlyAfterSoakBursts`: a handler this branch does not change was not released within 40 yields.
  It passed 25 of 25 times alone.
- `GOAT Dev iPhone` simulator: 623 tests of 66 classes (Build 27, 29, 30 and 31, `ThreadFeed*`, `Build26ScrollUpPaginationTests`, `Build25WorkLocallyTests`), 1 skipped, 0 failures.
  They drag the real feed on a first open and load three older pages while newest pages arrive.
- Native ratchets for iOS and the discipline check: 0 findings.

Reviews by Claude Opus 5.6 at high effort, two rounds:

- Round 1 on `2e758feddb`: 0 P0, 1 P1. A turn folded between two tools while a request waited. Fixed in `2658479473` with its four P2.
- Round 2 on `2658479473`: 0 P0, 1 P1, 0 P2. A turn folded when the connection dropped. Fixed in `f4bd76131a`. No third round was run, so this last fix has only its test.

NOT RUN: three tests of `Build26NewTaskListInboxTests` on macOS, which hang there waiting for a mouse-up (`testALinkInADecisionOpensItsThread`,
`testALinkInAQuestionOpensItsThread`, `testALinkInThePastDecisionsOpensItsThreadAndTheRowOpensItsOwn`).
NOT RUN: the steps of the report on an iPhone with a live host. The tests use a scripted host.
NOT RUN: screenshots in Light and Dark. The PR that takes this branch needs them.

## Known limits

- `LiveGoatCoreClient+OlderPages.swift`: when another refresh replaced the window during a read that failed, one extra refresh follows.
- When the card names the next run before the page does, the feed says running one page early.
- No test checks that a late answer is not saved for the next start.
