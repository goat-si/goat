# A question that is only a summary can be answered on the web

Branch `fix/web-answer-summary-question`, base `9bb7f00c8fa`.

## Fault

`goat_ask` without `questions` writes a request without an item. The web took the missing item for one on an older page, so
the dock and the Inbox showed the question without a field and offered only to dismiss it.

## Decision

- `itemId` tells the two apart (`apps/web/src/dock/requests.ts`). Without one there never was an item: the summary, with the
  context below it, is the question, and the existing field takes the person's words. An `itemId` whose item is not loaded
  stays closed. So does a question that a restart reopened or that carries its own questions.
- The answer goes out as `text` and as `answers` under the request id, both. The host hands `text` to the agent once. With
  `answers` alone the agent would read only the word "answered", and `text` alone is refused for a thread on an older machine
  (`mcp/remote_dispatch/ui_control.rs`).
- A host accepts this answer after the asking run ended, because its "engine has stopped" refusal needs an `itemId`.

## Proof

Tests in `dock/summaryQuestion.test.tsx` and `bot-home/WorkerAnswerDock.test.tsx` check the message that goes out. They
failed on the base. With the demo host the thread, the bot chat, a thread popout and the Inbox sent the same message.

Checks on `5c96eff25d6` with Node 26.12.1: 1350 unit tests (1 skipped) and 94 browser tests of the touched and neighbouring
folders, typecheck, ratchets, i18n, frontend, parity, oxlint, web-flat, web build and entry bundle passed.

## Open

- The Inbox shows the field once the thread is read. Until then its card says that the details are on their way.
- Other places, read in the code only. Slack posts such a question without buttons and points to GOAT. Notifications of the
  browser and the desktop app have no reply field. The phones take this question as complete: the Android Inbox shows the
  summary as one question, and a notification that shows the whole text offers a reply on both systems. That reply carries
  `text`, and `answers` only when the phone knows a question id, so an older machine can refuse it. Not changed here.
- NOT RUN: a real host with a real agent, a real older machine, the packaged app, the phone apps.
