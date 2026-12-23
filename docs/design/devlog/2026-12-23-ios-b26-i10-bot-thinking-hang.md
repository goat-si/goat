# iOS Build 26, lane 10: bot chats that never stay on Thinking

## Goal

A native iOS bot chat shows the reply while it is written, and its status always follows the turn: for a bot on a paired
computer and for one behind a Hub.

## Baseline & Audit Evidence

- Baseline `4c5915be4a` (Build 26 lane 7). The audit (2026-12-23, source reading) named five causes, B1 to B5. All five were
  reproduced there by tests before any fix.
- B1: no bot screen claimed the active surface, so Rust passed no reply text on
  (`crates/goat2-client-core/src/pipeline/runtime/mod.rs`, `is_thread_visible`).
- B2: every event cancelled the page read in progress.
- B3: an event between the first page and the start of the stream was lost.
- B4: a page holds an item only once it completed, so a running tool looked like Thinking.
- B5: after 100 lines the page no longer has `run.started`, and a busy bot looked idle.

## Decisions

- **Surface:** the chat claims it through the same stack as a thread screen, under the bot's own computer, which is how Rust
  files relayed text. A switch claims the new chat before it lets the old one go, so Rust's text is not dropped in between.
- **Exact text:** Rust drops the start of a reply when its chat is left, and its copy has no Markdown marks. The bot chat now
  builds the text from the pieces and their offsets. When a piece is missing it asks the host for the whole reply
  (`resync_item`) and shows nothing that starts in the middle.
- **Reads:** one at a time. Changes during a read ask for one more after it. After a failed read a change ends the wait early.
- **Opening:** the chat listens before it asks for the first page and hands what arrived to the stream.
- **Tools:** the running items that thread details already keep also count for the bot's status, until they complete.
- **Card:** only a run that the card names counts, and not on a card whose computer stopped writing. The list status is wider: it
  also says working for a process that a finished turn left running, and for a queued message. As on Web
  (`cardActiveRun`), with one addition: a page that continues without a gap after the card's newest line
  and has no end of the run also counts. Web would show the bot idle until the next card.
- **Finished replies:** a page that was asked for before a reply ended does not have it, so the chat keeps the reply until a later
  page arrives. A reply that uses the id of an earlier message (older computers) gets a row of its own.
- **Paused replies:** on opening a busy chat without text, the chat asks for the message whose text it heard last. Nothing else
  would show that text is missing.
- **Shared reads:** two equal page reads share one request, so a refresh can get a page from before it was asked for. The chat then
  reads once more.
- **Closing words:** text the agent writes after it gave its answer is hidden on the page, so it is hidden live too.
- Rust, Core, Navigation and Threads are unchanged.

## Review

Round 1 (independent, on `2bf0481452`): FAIL with one P1, three P2 and three P3. All seven are fixed, each with a test that fails on
the reviewed sources.

| Finding | Fix |
| --- | --- |
| P1: a finished chat stayed on Working for a left-over process or a queued message | the card counts only with a named run |
| P2: Thinking under a reply that is being written | a page that gets the live reply says Working |
| P2: a finished reply vanished behind an older page | kept until a page asked for after its end |
| P2: a reused item id overwrote an earlier answer | the live reply gets its own row |
| P3: a paused reply stayed cut off after a return | asks for the whole reply on opening |
| P3: old tools came back as the newest step | tools from before the page are left out |
| P3: two loads at once mixed up their events | a load takes only a feed whose page was read, or reads once more |

Round 2 (independent, on `36a72efcfc`): PASS with no P0 or P1, one P2 and five P3. Fixed afterwards in `cbf88f952c`, each code fix with a
test that failed before it. That commit had no review of its own.

| Finding | Result |
| --- | --- |
| P2: a refresh during a read kept a page from before the turn ended | fixed, reads once more |
| P3: no host sends `item_started` for a message | that code is removed, see Open Gaps |
| P3: a reply with the words of the answer before it vanished for one read | fixed |
| P3: a finished message showed twice when its page was first | fixed |
| P3: a used item id before the first page stops the live text | open, see Open Gaps |
| P3: this file described an older head | fixed |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_ios_b26_i10_bot_thinking_hang` | iOS Build 26 lane 10 | Bot chat live replies and status | see branch tip (2026-12-23) |

## Verification Proofs

- Red run: `Build26BotLiveChatTests` on the baseline sources, 6 of 6 tests failed (26 assertions). They use the live client, and
  the real chat view for B1. Same tests with the fixes: 6 of 6 passed.
- `Build26BotLiveReplyTests`: 18 tests for chat switches, overlapping and missing pieces, silent replies and card edge cases.
- On `cbf88f952c`: a clean `swift build --build-tests` with 0 warnings, then the full suite three times: 5,442 XCTest tests, 86 skipped,
  0 failures each time, and 871 Swift Testing tests passed. The 29 tests of this lane passed ten times in a row.
- GOAT2Native Debug build for the Simulator succeeded on the same commit. `check-discipline`: 0 findings.
- Tests that fail now and then: in earlier full runs of this branch `testBug4_EnqueueBotHydrationPrioritizesActiveMachineFirstBehindCap3Queue`
  and `testTheSameBotsAreSavedAgainAfterPairingAgain` failed once each. Neither opens a chat. Five full runs of the baseline had one
  such failure, in `testS2_P0_2_NativeDispatchHonorsBackoffReconcilesStaleInFlightAndRequeuesAbortedBatch`. The cause was not looked for.
- A scratch Rust test on this Mac, not committed, ran the host frames through the real client core, direct and relayed: no text
  without a claim, text after it, a late piece after a return, and the whole reply after `replace`.
- Native ratchets: `ios-swift-file-lines-over-800` 0 / 0.

## Open Gaps

- A reply that begins while the chat is not on screen and pauses before the person returns shows with its next piece or when it is
  finished. The phone does not learn its id earlier.
- A computer from before 2026-11-30 can use an item id again. If such a reply sends text before the chat's first page arrives, it shows
  only when it is finished.
- NOT RUN: the app on a Simulator or phone against a paired host, and no screenshots. This Mac has no iOS Rust targets, so its
  Simulator build has no client core and cannot connect.
- NOT RUN: `scripts/check-ratchets.ts` (needs `node_modules`). No TypeScript, Rust or web file changed.
