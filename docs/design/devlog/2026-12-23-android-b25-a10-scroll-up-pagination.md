# Android Beta .25 lane A10: scrolling up in a long thread stops early

## Goal

A person scrolls from the newest message of a thread up to its first one. When a part cannot be loaded, the list says so and offers Retry.
Reported by the owner from a phone: "it loads a few times, and then it does not go any higher", with a spinner at the top.

## Baseline & audit evidence

Branch `goat2_android_b25_a10_scroll_up_pagination`, from `547873b9b4` (lanes A2 and A7). The report came from the iOS app. Android has no
limit on loaded lines like the one lane I12 found there, but it stopped in the same way for other reasons.

| Cause | What happened at `547873b9b4` | Now |
|---|---|---|
| C1 | The list asked for the next page only when its oldest row, "there is more" or "at the top" changed. A page whose lines all belong to a closed fold changes none of them. In the test 2 of 8 pages loaded | A finished load counts by itself. One load goes on until a row shows |
| C2 | A load that met the background load of the first pages answered "done" at once. When that one failed, nothing asked again | It waits for the other one and gets its result |
| C3 | Scrolling up over a saved page, or over a replay without a page, ended the history | It waits for the newest page and reads on from there |
| C4 | A page without a readable line, or with bookkeeping only, ended the history or the load | Reading goes on before it |
| C5 | A page that was too large or too late was asked for in the same size again. A read over a replaced connection waited 30 s | 100 lines, then 1. After a timeout 25, and more again only when answers come within 5 s. A replaced connection is noticed within a second. A failed load starts again when the connection returns |
| C6 | The conversation a fork inherited had 15 s for each part, and a part that led nowhere ended without a word | The same patience as other pages, 30 to 60 s, and Retry when it does not move |
| C7 | On a return the newest page can arrive before the replayed lines. It then replaced every loaded row | The rows stay. The missing lines are remembered until the computer says it is done, and are read as pages when the replay fails. The same happens to a gap the computer reported and whose parts do not arrive |
| C8 | An older page that arrived after a refresh was put under the new rows, and the lines in between were missing without a sign | It is dropped, and reading goes on from the new place |
| C9 | After `thread_reset` the old "no more" stayed, so the new log had no older pages | The reset forgets what was known. Pages of the old log that arrive late, and its copy on the phone, are not shown |
| C10 | Rows that arrived while a load was ending asked for the next page too early, and that request was lost | The load ends first, and then counts |

## Decisions

- **`LiveThreadOlderPages` owns the older pages**: the line they end at, whether there are more, and the one read that runs. Rows and that line
  change together under one lock (`savedPageLock`, then `pageLock`, then the lock in `LiveThreadCoverage`).
- **Only the computer ends the history.** An answer that does not go back any further is a failure with Retry.
- **A line too large for any page is skipped and named.** The host always sends the first line of a page, so an answer that is too large is about
  one line. Its place says "This message is too large to load here." (nine languages).
- **An unreadable page moves back by one line only.** The host does not say which lines it left out, so a larger step could skip readable ones.
- **One load stops after 8 pages without a row**, unless the person still looks at the old end. Loading a long closed turn can take many
  pages. It goes on for as long as the person stays there, and leaving the top ends it.
- **A gap in the middle does not stop anybody from scrolling up.** It is filled beside the older pages. When neither its parts nor the pages
  arrive, the thread is marked as not up to date, and the next newest page replaces the rows it does not reach. A gap of more than 600 lines
  that has to be read as pages lets go of the rows before it, and reading goes on from there.
- **`ThreadDetailSnapshot.oldestSeq`** is new. It is the only thing a page without a message changes.
- **No host change is needed for this report.** A page stops at 1 MiB or at its number of lines, and its first line always goes, so a line of
  317 KB passes.

## Active branches/SHAs

| Branch | Owner | Scope | SHA (2026-12-23) |
|---|---|---|---|
| `goat2_android_b25_a10_scroll_up_pagination` | A10 | red tests | `9441745406` |
| | | the fixes | `66389effd4` |
| | | the fixes for review round 1 | `9f206d1672` |
| | | the fixes for review round 2 | `e665b5aacb` |

## Verification proofs

Observed on 2026-12-23, JDK 17, `previewDebug`.

- Full unit and Compose suite on `e665b5aacb`: 4,779 tests, 0 failures, 14 skipped.
- `Beta25ScrollUpPaginationTest`: 27 tests. Of the first 18, 16 failed on `547873b9b4`. The other two guard what already worked
  (`c1_aThreadThatFillsTheScreenLoadsNothingByItself`, `theWholeWayUpThroughTheAppsClient`). The expectations of C3, C4, C5 and C9 changed after
  the audit of the plan. Of the nine written later, eight were seen to fail, before their fix or with it taken out.
  `c1_aJumpToAMessageOutlastsASlowPage` was only seen to pass.
- `node scripts/check-native-mobile-ratchets.ts --android`: 0 / 0 on all three. `node scripts/check-discipline.ts`: 0 findings.
- Independent audit of the plan by claude-opus-5-6 (high): GO-WITH-FIXES, five blockers, all taken in. Its wish for a limit on loading without a
  row was taken in only in part, see Decisions.
- Independent review of the code by the same model. Round 1 on `0bf7943aa6`: GO-WITH-FIXES, one P1 (a gap that was given up without a sign), five P2 and
  four P3. The P1, all P2 and two of the P3 were fixed. Round 2 on `9f206d1672`: PASS, no P0 or P1. Its three P2 were fixed in
  `e665b5aacb`, which no review has read. That small parts stay small after one that arrives has no test of its own.

NOT RUN: emulator or device, a real 5G connection, a real computer over Pen or through a hub, a signed build, and the screenshots a PR needs.

## Open gaps

1. On a device: scroll to the first message of a thread with long turns, on Wi-Fi and 5G, and change the network in between.
2. A line above 8 MiB cannot be read by any client. That is a documented limit of the host.
3. `HostFrame::Page` does not say where a page began. With that number, a page of lines the host cannot decode could be passed in one step.
4. The web client asks 520 px before the top and also looks for jumps in the line numbers of a branched thread. Android waits for the end of the list.
5. After one timeout a fork's inherited parts stay at 25 lines until the thread is opened again. A jump to an old message gives up after 60 pages.
6. No test covers the drop after 600 lines from a reported gap, a gap without a connection, or a load that ends because the page was left.
7. Bot Chat loads its history with its own code (`features/bots`), which belongs to another lane and was not checked here.
