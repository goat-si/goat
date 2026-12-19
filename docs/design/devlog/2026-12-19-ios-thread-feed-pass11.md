# iOS thread feed: pass 11 live-run rows (Latest button, answered question)

Lane S7, branch `goat2_nt_ios_s7_feed_pass11` from `goat2_native_ios_trunk` `77003e56814`. Live run of #6568 round 4.

| Row | RN | Native |
|---|---|---|
| Latest showed although the feed fit | No button at the newest message (`ThreadFeed.tsx:855-856`) | Latest reads `ThreadDetailViewModel.updateFeedEnd(contentFits:nearEnd:following:)`, recomputed after every layout change and whenever following changes (a reveal, a jump, a fold). A feed whose content fits between its insets counts as at the end. The distance from the end counts the inset under the floating control band (`ThreadFeedScrollMetrics.measure`). The scroll view's own position report is never read as a find reveal while the content fits; that report could stop following for a short feed, the one path found that keeps the button up. |
| Answered question left no row | One row, question and answer (`thread-work-log.tsx:1222`, icon `lib/threadActivityIcons.ts:77-80`) | The feed already draws `ThreadFeedActivity(kind: .userInputRequest, label: question, questionAnswer: answer)` as one row; it now carries RN's message icon. The row comes from the client: #6568 head `701f79b1abc` and later project it from `request.resolved` (`LiveGoatCoreClientFeedProjection+Requests.swift:240-300`). A live build before that head sends no such row. |

Tests: `ThreadFeedPass11Tests` (red: `updateFeedEnd`, `measure` and the `contentFits` argument did not exist; the answered-row test passed at once, it guards the client contract; the icon test was written after its one-line fix). Evidence: `answered-question-row` Light and Dark.

NOT RUN: the live sequence on the paired simulator (the cause of the button could not be reproduced from source alone).
