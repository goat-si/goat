# Android Beta .25, lane A6: bots, connectors and Inbox

Branch `goat2_android_b25_a6_bots_connectors_inbox`, based on `pr/android-native-beta24` at a609bec603.

## Commits

| Commit | Items |
|---|---|
| e511dedf2f | D2-NEW-03, D2-NEW-04, D2-NEW-23 |
| b42b3463bc | CT-15, A-09, A-10, D2-NEW-10, D2-NEW-18, BO-14, GP-08 |
| f41f015694 | D2-NEW-11, D2-NEW-25, D2-NEW-26, D2-NEW-27 |
| 880c21d2f9 | D2-NEW-19, D2-NEW-20, GP-11 |
| 4f38a553c3 | D2-NEW-07, D2-NEW-21, D2-NEW-22 |
| e7b6f26960 | D1-NEW-19, D1-NEW-20, D1-NEW-21 |
| 24ae56ca1f | BO-03 |
| 2500b440d0 | BO-12 |
| 618c45807e | GP-06, GP-17, D3-NEW-14, D3-NEW-16 |
| a86bd4b69f | BO-05, BO-16 |
| 0c26a0cf96 | A-04, A-19 |
| d290e4ee89 | Fixes from review round 1 |
| aba236f9ab | Live state of bot settings is no longer read in the background |
| d17974418d | Two fixes from review round 2 |

The items have tests in `Beta25BotsConnectorsInboxTest`, written to fail before the change. The tests drive the real client, services and
pages against a scripted computer. GP-11 needed a second test, see "Found on the way".

## Decisions

- **Links in bot replies.** `features/bots/RoutedMarkdown.kt` gives the Markdown renderer a context that offers a web address to the app
  first. Lane A2 owns the renderer and adds a hook for this (`onOpenWebLink`). When it lands, `LinkRoutingContext` can go. An address opens in
  the app only when a project of that computer has the same host and repository.
- **Approval details stay plain text.** They are often commands, and Markdown could change how a command reads before it is approved.
- **An edit of a queued message** changes it on the computer (`edit_queued`), so its files and its place stay. If the message is no longer
  waiting, the text stays in the message box and nothing is sent until the person taps Send again. Changing the chat ends the edit.
- **Files written offline** wait in the outbox only for a paired computer. A Hub behind another computer takes no uploads.
- **Tool limits (BO-03)** show only on a computer that says `botTools`. That is off by default on the host
  (`crates/goat2-host-core/src/core/host_options.rs`), and the page then says that the computer cannot limit tools.
- **A read mark waits** until the newest messages have arrived. Otherwise a saved page would mark messages as read that nobody saw.
- **Tab titles** come from the chat's thread, as on Web. Without that a rename would never show.
- **D1-NEW-19, 20 and 21** were not defined in the audit files the lane received. The work follows their one-line descriptions in the brief.

## Found on the way

- GP-11 did not work for live requests after 880c21d2f9. They arrive with an empty list of answers, which counted as the request's own answers.
  The first test called a helper and missed it. d290e4ee89 has a test with a live request.

## Review

Round 1, read-only, on 0c26a0cf96: two P1 and eight P2. d290e4ee89 fixes both P1 and seven P2.

Round 2, read-only, on aba236f9ab: PASS, no P0 or P1, four new P2. d17974418d fixes two of them, and no review has seen that commit.

- Fixed: a lost connection could switch to another chat of the same bot and clear a queued edit.
- Fixed, without a test of its own: the backup model controls could stay disabled when the page opened before the bot list arrived.

Open, all P2:

- **Read marks.** When the first page read fails but live messages arrive, the read mark waits until the chat is loaded again.
- **Queued edits.** The queue revision is read at Send, as on Web. A change made on the desktop while the person types is overwritten.
- **Inbox, single calls.** The Inbox recognises an approval for a single call of a script only by its text. The structured flag is dropped in
  `features/threads/LiveInboxAndThreadsActions.kt`, outside this lane. The host refuses the wider grant.
- **Test shape.** `d2new22_anEditNamesTheQueueItWasMadeIn` puts the queue revision in a page's fold. The host sends it with the card.

## Checks

On d17974418d, JDK 17, one Gradle worker:

- `:app:testPreviewDebugUnitTest` with its isolated Compose task: 659 Compose tests (1 skipped) and 4066 unit tests (13 skipped), 0 failed.
- `node scripts/check-native-mobile-ratchets.ts`: all four 0 / 0. The longest changed production file has fewer than 800 lines.
- `node scripts/check-discipline.ts`: 0 findings.

Eight older test classes changed, without dropping a check on behaviour that still holds:

- The navigator that every real screen has: `Beta16BotsThreadsListTest`, `Wave12GDecisionHistoryTest`.
- A bot profile as the computer sends it: `Beta9SettingsKoDesignFixesTest`, `LiveTF2AndroidUnwiredSweepTest`.
- Expectations this lane changes: `Beta21BotsFullParityTest` (a snoozed or muted item leaves the briefing), `Beta22BotsAndNotesTest` (a
  message the computer holds can be edited), `Wave12FGoatBotFullTest` and `InboxQueueActionsTest` (the session grant of GP-11).

NOT RUN: an emulator or a phone, screenshots in Light and Dark, a real computer, and a Release build. The lane machine has no Android device. The
PR needs head-tied screenshots of the changed screens before it merges.
