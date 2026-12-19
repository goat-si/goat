# iOS thread feed: pass 10 rows and #6667 review follow-ups

Lane S7, branch `goat2_nt_ios_s7_feed_pass10`, stacked on #6667 (`05486da9944`) with `goat2_native_ios_trunk` merged at `d4f7bd09345`.
Red-first tests: `ThreadFeedPass10Tests`, `ThreadPendingQuestionsTests.testAnAnswerStillInFlightIsNotReturnedToTheComposer`.

| Row | RN | Native |
|---|---|---|
| P10CD-05 (P1) | The footer formats the message's `createdAt` / `updatedAt` (`thread-feed/renderMessageEntry.tsx:80`) | `ThreadFeedSourceResolver.merge` carries the typed feed message's times onto the merged item when the item has none, and keeps the message's attachment count, which the merge also dropped. The host's own item times stay. Screen side of the client row L9-10. |
| P10T1-09 (P1) | | The demo side chat's first message has real dates and no worded time, and the demo client now opens its side chat threads (it said "Thread not found" before). |
| #6667 review P2: find near the end | Following stops for a find jump (`ThreadFeed.tsx:430-433`) | `ThreadScrollAnchorState.findReveals` and `markFindReveal()`; the feed stops following on each reveal. The call belongs in the find bar's `onReveal` in `ThreadDetailView.swift` (S6's file), requested from S6. |
| #6667 review P2: receipt race | Unanswered means cancelled or expired (`client-runtime state/threadRequests.ts:460-478`) | A question whose answer is still being sent from this phone counts as answered, so its text is not returned to the composer. |

Evidence: `typed-feed-message-times` (Light, Dark), headless.

NOT RUN: a simulator pass of the find reveal near the end (needs S6's hook); live client.
