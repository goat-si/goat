# iOS: scrolling up stops after a few pages (Build 26, I12)

## Goal

Owner report from an iPhone on 5G: in a long thread older pages load a few times, then the feed goes no higher and a spinner
turns at the top. Scrolling up has to reach the first message of any thread.

Base: `986f950aa8` (I4, I8, I2 and I9). iOS only.

## Causes

1. **The ceiling.** `ThreadHistoryPageStore` kept 300 lines per thread. Pages are 100 lines, so the third one filled it. The next
   page was merged, cut off again as the oldest part, and `hasOwnMore` was set to false. A run followed live to 300 lines ended the
   history the same way, without any scrolling.
2. **Forks at the ceiling.** The parent's history was still pending, so `hasMore` stayed true and the same page was read and thrown
   away on every scroll (41 requests in the test).
3. **Pages that show nothing.** A page of a long folded turn adds no row. The scroll position does not change, so nothing asked for
   the next page. What changed within 0.35 s after a load was ignored as well.
4. **A load slot that stayed taken.** The feed took its slot before it checked whether another load was running. If one was, nobody
   gave the slot back, and neither scrolling nor the retry button loaded again.
5. **Lines the machine cannot decode** count toward a page but are not sent. An empty page with more before it was read as the end.
6. **Answers over the frame limit and timeouts** were asked for again in the same size.
7. **A lost window.** A memory trim, other threads or a refresh more than one page ahead dropped what the reader had loaded.
8. **Lines of another place.** The work of a folded turn far above moved the position to read from past the unread lines between.
9. **A parent's history that does not advance or cannot be read** loaded forever or looked like the beginning.

The spinner in the screenshot has no "Loading earlier messages" label. At the ceiling that header is gone, so it is most likely the
pull to refresh. This is an inference from the source and the picture.

## What changed

- A thread nobody scrolled up keeps its newest 300 lines, and what left them stays reachable. A thread its reader paged back is not
  cut. The three used last are kept, and the one on screen always is, also in a memory trim.
- A refresh far ahead keeps the reader's lines aside and reads the lines between. New messages wait at most 5 s for that.
- Pages grow from 100 to 500 lines while they show nothing new, at most 12 in a row. After that the next touch goes on.
- A refused page is asked for with 10 lines, then 1. A single line that no frame can carry is stepped over and marked in the feed.
  A page that timed out is asked for in a quarter of its size.
- `history_backfill` reads past lines the machine cannot decode.
- Older rows no longer move a reader who scrolled on: the row on screen is measured when the page arrives and put back.
- A failed page is tried again once there is a new connection.

## Decisions

- **No limit on lines for a thread that was paged back.** Any limit is the same ceiling further up. Web keeps all lines too. In a
  debug build on a Mac, one refresh with 8,000 loaded lines took 0.20 s in the background and 0.08 s on the main thread.
- **The search for the active branch stops after 10 pages.** The old ceiling had stopped it by accident.
- **An oversized line of a parent is not stepped over.** Its position belongs to the host. The header offers a retry.
- **A fork whose parent is gone** shows "Couldn't load earlier messages" at its top, where it silently ended before.
- **After 5 s without the lines between, the new messages show alone.** The reader's place is lost then. The older messages come back
  when the lines arrive.

## Changed tests

Two older tests asserted the ceiling and changed with it: `LiveTF2LinksFoldingHeaderTests` (a page past the cap ended the history) and
`LiveTF3MediaAndAlignmentTests` (paging ends at the memory cap). Both now assert that paging goes on to the first line.

## Verification Proofs

- Commits: `0af14583f7`, `ed93f7dda5`, `3d74fd909b` (review round 1) and the commit that adds this file (review round 2).
- Red first: all 14 tests of the first version of `Build26ScrollUpPaginationTests` failed on the base. A thread of 1,200 lines stopped at
  line 901. Later tests that use new functions have no red run on the base. The test for the finding of round 2 failed before its fix
  (seven equal requests in 2 s).
- The real feed on a simulator, on the base sources: 300 of 900 messages after scrolling to the top until nothing more came, and a long
  folded turn that never let the reader past. Both pass with the fix.
- `swift build --build-tests`: 0 warnings. Full `swift test`: 5,563 XCTest, 86 skipped, and 871 Swift Testing, 0 failures.
- `GOAT2Native` Debug for the iOS Simulator: build succeeded.
- On `GOAT Dev iPhone`: `Build26ScrollUpFeedTests` (5), `Build26ScrollUpPaginationTests` (30) and
  `Build22LiveUXKeyboardScrollTableTests` (30) pass.
- `check-discipline`: 0 findings. `ios-swift-file-lines-over-800`: 0 / 0.
- Plan audit and two review rounds (Claude Opus 5.6, high). Round 1 found 2 P1, both confirmed fixed in round 2. Round 2 found 1 P1: a
  gap page that timed out was asked for again without end. It is fixed with a test, together with two P2. No reviewer has read that fix.
- NOT RUN: a phone, a live host, a relay or 5G. The host in the tests is a fake that pages like `read.rs` and `replay_gap.rs`.
- NOT RUN: a finger on the screen. The simulator tests move the real scroll view from code.

## Open

- Host, not in this lane: `fork/history.rs:117` answers "incomplete" without a cursor when a parent's page holds only lines it cannot
  decode, and `:192` refuses a parent's line larger than one frame. A client cannot page past either.
- A newest line larger than one frame still fails the opening of the thread.
