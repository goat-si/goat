# Android Beta .25 lane A2: thread detail, composer, links and the outbox

## Goal

In a thread on Android, a mention is a chip and never its address, links open inside the app where a screen for them exists, the
controls that led nowhere work, and an answer or a message is not lost or repeated while its computer is away.

## Baseline & audit evidence

Branch `goat2_android_b25_a2_thread_detail`, from `a609bec603` (`pr/android-native-beta24`). Findings are reported by the brief and
by three later audits the coordinator sent (composer tokens, in-app links, `BT-08`). Causes below were confirmed by reading the code
at `a609bec603`.

| Finding | Cause at `a609bec603` |
|---|---|
| Owner report, CT-08 | A thread mention was a Markdown link inside the text field. A backtick in the thread's title made the whole link count as code, so the field showed it raw and the send lost its record |
| CT-13 | `ThreadComposerBar` took `onSelectionChange`, and nobody passed it. A suggestion replaced text at the end of the draft |
| D1-NEW-01 | `canTurnIntoProject` was derived from the card, though the computer has no command that moves a thread into a project |
| D1-NEW-02 | The leading `/` of an absolute path was dropped |
| D4-NEW-01 | Only `goat.json` was read, never the scripts saved in GOAT |
| N-02, RP-05, D1-NEW-06 | The setup card waited for a `preparing` run. The computer only sets `card.workspace.preparation` |
| N-03 | Merge back waited for `launchedBy.kind == "fork"`. The wire only has `launch` and `promotion`; a fork is `card.forkedFrom` |
| D5 | An unreachable computer behind the hub, a timeout and a closed connection counted as refusals; a failed outbox read as an empty outbox |
| D4-NEW-13 | An input from `system` was dropped, also when a schedule had sent it |
| RP-11 | `text_append.offset` was ignored for answers, and `resync_item` had no caller |

## Decisions

- **Mentions and review comments.** The draft keeps its links and `<review_comment>` blocks, because saving, sending, context records
  and the diff viewer read them there. The field only gets the words. References come after the words once the draft is edited.
- **Links.** `RichContentScope.onOpenWebLink` is filled in by `ProvideRichContent`, so threads, bot chats, live HTML and static HTML
  previews share one opener. A pull request or issue opens in the app when a project on that computer has its repository.
- **`localhost`** in a message is the thread's computer. Over a direct route the address is rewritten. Over a relay the app says where
  the page runs, because a relay carries no web pages.
- **Work locally** follows iOS: read and upload the waiting files, stop the old thread, start a new one in the project folder. The stop
  is sent before every start, whatever the card shows, because it holds the queue on the computer (`crates/goat2-host-core/src/core/actor/stop.rs`).
  A start whose answer got lost is repeated word for word under the same request id until the computer refuses it.
- **`/feedback`** is no longer caught by the app. A GOAT 2 computer has no upload for it, so the words go to the agent like any message.
- **Answers to requests** end only when the computer decided against them. The core gives up after five attempts, so an exhausted answer
  is queued again and retried every minute while the connection lasts. Messages of that thread wait behind it.
- **Saved scripts** replace those of `goat.json`, as on the computer. With the project's file actions turned off nothing of the file is offered.
- **Another provider picked during a turn** waits for its end, with "Switch now" beside it, as on the web.

## Known limits

- `pullRequestLinksOpenInApp` is a client setting of the web app that Android does not have, so its default (on) always applies.
- `GoatRoute.PullRequest.host` and `navigationUrl` are filled in for links, but the pull request screen does not read them yet.
- The New Task screen does not take a drop. Its files belong to another lane, so the pane no longer invites one there.
- What "Work locally" remembers about a lost start lives in memory. If Android ends the app in between, the next tap is a new start.
- If the old thread's turn begins just before the stop and its events arrive after the answer, its messages start again in the new thread.
- A thread link pasted into the middle of a message leaves the caret at the end of the text.
- An image over 10 MB picked in a bot chat is still refused (NQ-05). That screen belongs to another lane.

## Verification proofs

Observed on 2026-12-23, JDK 17, one worker, `previewDebug`.

- Full unit and Compose suite: 4,704 tests, 0 failures, 14 skipped on `6a98330c8a` (658 mounted-screen tests and 4,046 others).
  Two full runs just before each had one failure, a different one each time: `Beta17BotsHubActionsTest` (preferences read while the test
  app was going away) and `Beta22ToolsMediaTextSizeTablesTest.toolScreenshotsAreNeverCropped` (an image not loaded within 10 s). Both
  passed in three separate runs. Whether they also fail now and then on `a609bec603` was not checked.
- New tests: `Beta25ThreadDetailTest`, 49 tests. Most of them use code that does not exist at `a609bec603` and cannot compile there. So 25
  changes were taken out of `f106ec426d` in one run instead: 27 of its 46 tests failed, and all 46 passed with the changes in place.
  Four tests were written after that run and were not part of it.
- Earlier full runs found two regressions of this lane, both fixed: a saved answer that ran out of tries held the messages behind it
  (`Beta23Perf20HostAndCoreTest`), and an old expectation of `/feedback` (`Beta18SlashSteerForceStopPasteTest`).
- `src/uniffiDirect` compiled against Kotlin bindings generated from `crates/goat2-client-ffi`. The unit tests use the stub bindings, so the
  mapping of `Delivered`, `PendingSubagentRequest` and `PendingGuestMessage` is compiled and not tested.
- `node scripts/check-native-mobile-ratchets.ts --android`: 0 / 0 on all three. `node scripts/check-discipline.ts`: 0 findings.
- The thread, composer chips, review card, setup card, restore list and script approval were rendered headless in Light and Dark and looked
  at. The first render showed chips without a visible edge in the dark, which was fixed.
- Independent review, two rounds (the limit). Round 1 on `81962d98fe`: FAIL, one P0 and one P1. Round 2 on `36c3e76abc`: FAIL, three P0 and
  one P1. All were fixed in `36c3e76abc` and `f6199f8624`. No review has read `f6199f8624`.

NOT RUN: emulator or device, real Korean keyboard, a real computer over Pen, signed build, and the screenshots a PR needs.

## Open gaps

1. The fixes for round 2 have had no independent review. They touch when a message is sent twice, so a short check of
   `ThreadWorkLocally.kt` is worth it before the merge.
2. On a device: Korean typing beside a chip, a file dropped on a tablet, a tap on a link in an HTML preview, and "Work locally" with a file.
3. The pull request screen does not use the host and address a link now passes along (A-21).
