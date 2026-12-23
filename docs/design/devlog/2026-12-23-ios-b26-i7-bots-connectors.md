# iOS Build 26, lane 7: bots and connectors

## Goal

The native iOS bot chat, bot settings, channels and connectors do what Web does for the gaps listed in the Build 26
audits: nothing a person attached is lost, every request has its own card, links open in the app, and settings
never overwrite what another device changed.

## Baseline & Audit Evidence

- Baseline `2f3c2e15df` (2026-12-23). Observed there with Xcode 27.0 on macOS 27.0: 5,344 tests, 86 skipped, 0 failures.
- Reported by the audits (2026-12-23): D2-NEW-01, 02, 07, 10 to 17, D3-NEW-03, 16, D1-NEW-19, BO-03, 05, 12, 16, GP-06, 09, 11,
  the composer findings CT-04, 21, 22 and the link findings I-03, 04, 09, 10, 11, 14, 23.
- Inferred from the host sources: `edit_queued` changes words only; `update_bot.tools` and `cachePolicy` replace the whole
  object; `proactiveBot` in `update_settings` replaces the whole object; the connector routes and bodies in
  `crates/goat2-contracts/src/connector.rs`; the briefing `status` in `crates/goat2-host-bot/src/bot/proactive/store.rs`.

## Decisions

- **Queued message:** Edit fills the composer and leaves the message in the queue. Send calls `edit_queued`. If the bot took
  the message meanwhile, the words stay in the composer as a new message and a notice says so.
- **Requests:** secret, handoff and resend have cards and answers of their own, from one parser for the loaded page and live
  lines. A kind this app does not know can only be dismissed. A failed secret answer never repeats the host's words.
- **Changed elsewhere:** a queued edit, a tool list and connector instructions compare with what the computer has before they
  are saved. A difference is said once; saving again replaces it. A queued edit also sends `expectedQueueRevision`.
- **Links:** a pull request or issue opens in the app only when a project here has that repository, the bot's own computer
  first. Everything else opens in the browser. From Bot Home the sheet closes before the destination opens.
- **Tools and cache:** a save changes one list or the time, and sends the rest as the computer has it at that moment. A list in
  a form the app does not know cannot be saved. Taking tools away asks first, because it stops the bot's work.
- **Briefing:** opening an item marks the briefing read without waiting, and its other items stay. Snoozed and muted items are
  remembered per computer, bot and briefing.
- **Slow connections:** saved messages, then a page of 30, then the subscription, then the rest of the first 100.
- **Photos:** only a photo over 10 MB is made smaller, away from the main thread. Send waits for it.
- **Dates:** a source test keeps `<=` and `>=` on dates out of the bot code, because some iOS 27.2 betas lack those operators.
- **Copy:** new words use `BotL10n.text` with all nine languages. `Localizable.xcstrings` is unchanged.
- **Older test changed:** `Build20BotsCrossProviderTests` expected Edit to cancel the queued message. That was the defect.
- **Pulse test:** `testTheWorkDotStopsWhenTheAppGoesAway` now reads the dot's own start and stop, because a Mac whose display
  sleeps draws no frames.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_ios_b26_i7_bots_connectors` | iOS Build 26 lane 7 | Bots, bot settings, their tests | see branch tip (2026-12-23) |

## Verification Proofs

- Red run: 15 old behaviours put back in a scratch copy, one per item where the old code could be restored in place. 22 of 58
  Build 26 tests failed, and each of the 15 was caught.
- Review round 1 of `0d3e67fe70` (independent, read only): FAIL with one P0 and two P1. Renaming a chat tab never reached the
  host, because the app's wrapped client did not pass the call on; Web's `thread:` links were plain text in bot replies; a
  setting for all connectors sat inside one connector. All findings, P2 and P3 included, are fixed in the next commit.
  `Build26AppClientTests` now makes the new calls through the wrapped client.
- Second red run: six of those fixes removed one by one in a scratch copy. Five were proven by their tests. The sixth, the
  computer of a thread link in an edited message, was not: its test also failed on `93ee791df6` itself, because the fix
  there did not work. The full run of that commit shows it (5,410 tests, 86 skipped, 1 failure).
- Review round 2 of `93ee791df6`: FAIL with one P0. The tools and cache sections never appeared, because the task that loads
  them sat on a view with nothing in it. It also found the same cause behind the missing "saved messages" notice, save errors
  that vanished, a notice far from its button, and thread links with other labels. All are fixed in the commit after it, with
  the thread link. `Build26ScreenTests` hosts the two views on a real window.
- Third red run, after all Build 26 tests passed on the real sources: each of the five testable fixes removed, and each one
  made its test fail.
- Review round 3 of `97183b7249` (a new reviewer, allowed by the coordinator beyond the usual two rounds): PASS, two P2 and
  three P3.
- On `97183b7249`: a build from nothing with 0 warnings and the Debug Simulator build succeeded. The full suite had one
  failure. `Build15Live21HostP0FixesTests` looked for a line of source text that had only matched the failed-reply branch;
  it now looks for the call that draws streaming and finished replies.
- Full suite after that change and a longer delay in `Build26ScreenTests`: 5,413 tests, 86 skipped, 0 failures. Only tests
  and this entry differ from the reviewed commit.
- The pulse test alone: 20 of 20 runs passed on a loaded Mac.
- Ratchets: every row at or under its ceiling. Discipline on the branch: 0 findings.

## Open Gaps

- Review round 3 left these open. None of them blocks:
  - P2: an edited queued message can be refused each time while the phone holds an old queue revision
    (`LiveGoatCoreClient+BotPersonRequests.swift`). The words stay in the message box. Next step: read `list_queued` after a
    mismatch and use its revision.
  - P2: after a tools save that failed for another reason, such as a lost connection, the editor accepts a list changed on
    another device without saying so, and the next Save replaces it (`SettingsBotToolsSection.swift`). Next step: take the
    new list only after `SettingsBotToolsChanged`.
  - P3: `thread:` links in a failed reply that has a card stay plain (`GoatBotGenUi.swift`).
  - P3: a failed manual Refresh of the connectors drops instructions that were typed and not saved.
- NOT RUN: the new screens on a Simulator or phone against a paired host. No screenshots were taken.
- NOT RUN: the pulse test on the Mac where it used to fail.
- An older Slack host has no connection to list channels from, so its channel picker takes a typed ID only.
