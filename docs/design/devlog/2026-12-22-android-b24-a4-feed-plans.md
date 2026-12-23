# Android thread feed, plan cards and fork history (Beta .24, lane A4)

2026-12-22 · base `e04e60fa0c` (lane A1) · branch `goat2_android_b24_p0_a4_feed_plans`

## Problem

An audit compared the native Android feed with the web, React Native and iOS apps and found twelve gaps. A failed workspace
could not be retried, buttons in live visuals and generated cards did nothing, old plans could still be approved, some runs
ended without a word, and a fork opened empty.

## What changed

| Item | Before | Now |
|---|---|---|
| FR-02 | A failed workspace preparation was only an error row | Retry sends `retry_thread`. "Continue without setup" shows only when the setup script waits for approval, and names the run it answers |
| BT-03, BT-05 | Buttons in live visuals and generated cards had no handler in threads | They send into the thread or fill an empty composer |
| BT-04 | Every plan kept Approve and Revise | Only the newest open plan has them. The answer is kept by the thread, so it outlives the card |
| FR-01 | `run.finished` was dropped | A failed, stopped or unknown end has a row with the computer's reason, unless the agent already reported its error |
| FR-03, FR-04 | Raw tool ids. Code Mode calls were not shown | Names people read, and one line for each inner call |
| FR-05 | A provider's own subagent could not be opened | A read-only sheet with its task, steps and result (`get_turn_item`) |
| FR-07 | Find saw only the rows on screen | It also reads messages in closed folds and opens the fold |
| FR-09 | The plan row had no content | It opens to its steps |
| FR-15 | A provider retry looked like a plain error | "Retrying provider", "Provider recovered", "Provider error after 3 retries" |
| RP-01 | The app never asked for inherited history | It asks with `includeInherited` and loads older parts with `inheritedCursor` |

## Decisions

- **Inherited history stays apart from the fork's own lines** (`InheritedHistoryStore`). Each thread counts its lines from 1, so the
  two cannot share one order. An inherited row remembers the thread it came from, and its files, details and forks are read there.
- **An inherited question or approval is left out.** It belongs to the other thread.
- **One preparation failure counts**, the last one, and none once a run started after it. This is web's rule (`projectThread.ts`).
- **Extra facts of a row** (steps, inner calls, how a run ended) live in `FeedRowFactsStore`, beside the existing metadata store,
  because the shared feed models belong to another lane.
- **Tool names are a copy.** `GoatToolNameTable.kt` was taken from `packages/shared/src/goatMcpToolPresentation.ts` and
  `packages/contracts/src/agentSurface` at `e04e60fa0c`. A tool added later reads as its id in words until the table is updated.
- **Screen steps keep their own words** (the site, the app, what it does there) and take no name from the table.
- **An MCP app in an inherited row** reads its page from the source thread and sends to the fork. It opens inline only. The
  full-screen view works out the conversation by itself and would send to the source thread.
- **A follow-up from a visual or card joins the draft** while the thread waits for an approval or an answer, and a notice says so.
- **"Load earlier" goes on to the inherited part** when the thread's own log has nothing to add. The host reports one "there is
  more" for both. The app shows a copy of the thread that follows a moment later, so the feed waits up to 2 s for it.

## Verification

Code head `bb09d751e8`, JDK 17. After it only this file and one comment in `Beta24FeedPlansTest.kt` changed, and both test classes of this
lane passed again.

- Red first: 18 of the first 19 tests of `Beta24FeedPlansTest` failed on `e04e60fa0c`, and they cover all twelve items. The other one
  guards what already worked. Seven tests for later findings failed without their fix. The other ten in `Beta24FeedPlansPartsTest`
  test new code, so they have no earlier version to fail on. A check that Retry stands below the failure was added after a render
  showed it above, and was not run on the old layout.
- `:app:testPreviewDebugUnitTest` with the isolated Compose tests: 4,505 tests, 0 failed, 14 skipped.
- An earlier full run failed twice. One was a real mistake of this change, a screen step that lost its label, now fixed. The other,
  `Beta21DreamingProjectsMachinesAboutTest.p172`, was an uncaught error from a background preferences read. It passed in the next
  three full runs.
- Native Android ratchets 0/0. The longest Kotlin file this change touches has 797 lines. `check-discipline` against the base: 0 findings, with
  one allowed line (a poll with a deadline in the Find test).
- Headless renders of a failed preparation, run ends, tool rows, plans and the subagent sheet, in Light and Dark, and Light in Korean.
- Review (Sonnet 5.6, high, two rounds, both FAIL). Round 1 found two P1 and round 2 found the first of them still open in the
  installed app. All are fixed with a test each. There was no third round, so nobody but the author checked the last fix, `bb09d751e8`.
- NOT RUN: a device or emulator, a real host, and the Rust session with a real fork.
- NOT READY: `scripts/disk-preflight.sh` refused this machine because kache is not set up. No Rust was built here.

## Left as it was

- A comment on the diff of an inherited turn goes into the source thread's draft, because the review screen keeps drafts by thread.
- An inherited item with the same id as one of the fork's own is not shown.
- A follow-up is sent while a model change is pending. Web holds it.
- When a plan approval that was queued offline is cancelled, the card says "approved" until the thread is opened again.
- Tool names, retry wording and the plan card's buttons are English only, as the plan card already was.
