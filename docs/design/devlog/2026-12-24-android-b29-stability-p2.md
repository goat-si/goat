# Android Beta .29: the open P2 of Beta .28

Branch `goat2_android_b29_l1_stability_p2`, based on `goat2` at 2634dfb309, which has #7213 and #7217. Commits 031cc16a6f and 59d713a76c.
The list comes from [Beta .28](./2026-12-24-android-beta28-store-rc.md). Texts and translations belong to the sibling lane, so no string resource changed.

## What changed

- **An id that two computers list.** `DirectInboxUniFfi.find` gives nothing for an ambiguous id, and the app then chose a computer by the id alone. Now
  `answerById` asks `answerTarget` of the shared core why nothing was found. Only "not found" may go on to the thread that shows the request, and only when
  exactly one computer and thread does. The lookup in the saved Inbox items is gone.
- **A secret that only a hub lists.** The hub sends a summary without a request id. The thread screen used the id of the Inbox card in its place, which no computer
  knows. `ThreadListedRequests` now reads the request from its thread, as an open Inbox card does. Until then the thread shows a summary, with Retry when the thread
  cannot be read, and sends nothing.
- **A handoff that only a hub lists** had the same fault (found in the review) and has the same fix.
- **Deleting an account.** Without a connected computer the deletion page starts with `https://trygoat.ai/account/delete/`. The steps that need a computer follow
  below it. Settings > Account shows the same card while no computer is connected and the status of the account is unknown (a P3 of Beta .28).
- **Connect apps.** For an app the catalog calls unavailable, the shared core replaces "sign in" with the reason it is unavailable, so Android missed the sign-out and
  counted the app. It now reads the accounts. The JVM stand-in did not have that rule and hid the fault. It has it now, and `CoreGoldenVectorsTest` no longer
  skips such apps. `GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED` stays `false`.
- **`InboxInteractionTest`.** Beta .26 gave a request that cannot be answered here a sentence of its own. The test expects both sentences now.

## Review

Independent review of 031cc16a6f (claude-opus-5-6, high, reading only): PASS. No P0 or P1, two P2, five P3. Fixed in 59d713a76c, which had no review of its own because
there was no P0 or P1:

- P2: a card this phone had answered before was not followed again after the person left the thread and came back.
- P2: the handoffs above.
- P3: one computer named by its node and by its environment counted as two.

Open:

- P3: the Inbox and the thread share one reader for a card. When both are open, the thread closes and this phone answered that card before, the Inbox has to open it again.
- P3: a bare request id that one computer lists and another only shows goes to the one that lists it. No screen sends one today.
- P3: before the lists arrive, an answer by id alone is refused with a text that does not say so. No screen sends one today.
- P3: a secret the Inbox shows as closed or out of reach can still have an input form in its thread. The computer refuses the answer.
- P3: no test draws the summary card or sends a hub-only secret through `SecretCardConnector`.
- P2 of Beta .28, not in this slice: a report about an AI answer still opens a page, because a form in the app needs a server endpoint.

## Proofs (observed 2026-12-24, JDK 17, stub bindings)

- Before the fix: eight tests of `Beta29StabilityTest` and, with the corrected stand-in, the new one of `ConnectAppsProjectionTest` fail. With the three
  rules of 59d713a76c undone, their three tests fail.
- On 59d713a76c `:app:testPreviewDebugUnitTest`: 5,060 unit and 729 Compose tests, 0 failed, 20 and 1 skipped. 103 of them are in Bot Face test classes, which covers #7217 on
  Android.
- `:app:contactSheetPreviewDebug`: 120 tests, 9 failed, 2 skipped. `InboxInteractionTest` passes. The same nine fail with the same messages on 2634dfb309:
  `ThreadScreenEvidenceTest` (4), `DemoContactSheetTest`, `RichContentEvidenceTest`, `ThreadsRenderTest`, `ThreadsRosterAndEmptyRenderTest` and
  `WorkspaceNavigationRobolectricTest`. Most look for texts that the demo no longer shows. They are not part of this slice.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.

NOT RUN: the real Rust library through the Android bindings, the dev and production variants, a device or emulator, screenshots, a real hub with a second computer, and the
live deletion page.
