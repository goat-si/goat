# Bot lists sorted by latest activity

## Goal

On the web, desktop, iOS and Android, the bot that last got or sent a message is the first one in the Bots list. The main
bot and the pinned bots keep their places above it.

## Baseline and audit

Baseline `0c1534da02`, 2026-12-24. Read from code at that commit unless a line says otherwise.

Reported by the owner with a screenshot: the unpinned bots read Dec 16, Dec 14, Yesterday, 10:34 PM from top to bottom.

| List | Order today | Change |
|---|---|---|
| Web and desktop sidebar (`layoutDesktopRoster`, `packages/goat2-client/src/botRoster.ts`) | main, needs you, working, then the order the bots arrived in | newest first |
| Bot shortcuts, next, previous and jump (`botNavigationIds`) | the sidebar's | follows the sidebar |
| Bots in the rail's More popover (`Workspace.tsx`) | the order the bots arrived in | same as the sidebar without pins |
| Phone Bots tab, iOS and Android (`layout_phone`, `roster_layout.rs`) | main, then by name | unpinned bots newest first |
| Android bot search (`botSearchSections`) | main, then by name | pinned bots, then the list's order, as on iOS and the web |
| Stand-ins for builds without the Rust library (`RustBotSessionStoreStandIn.swift`, `BotRosterStandIn.kt`) | copy of the core | same change |
| Saved phone rosters (`BotRosterDiskCache`, `NativeHotShellBotSummary`, `BotRosterPersistence`, `CachedHotShellBot`) | no time is saved | save the time, so an offline list keeps its order |
| Tray menu (`deriveTrayBots`) | main, then pinned bots in the person's order | none, it lists no other bot |
| Command palette, mention pickers, settings pages, shared rooms | search rank, name, setup order, room time | none, these are not the Bots list |

The host sends cards and profiles and does not order bots, so no host crate changes. #6063 changed how phones refresh
profiles and cards. It added no order.

### Which time

`crates/goat2-thread-store/src/fold/event.rs` sets both candidates.

- `updatedAt` moves with every log line, so a rename, a pin or a model change moves it.
- `lastActivityAt` moves only when the person sends a message and when a run starts or finishes. A reply ends with the
  finish of its run. Opening or reading a chat writes no log line and moves neither.

The sort key is `lastActivityAt`. A card can lack it for two reasons:

- Nobody wrote in the chat yet. Such a card has `createdAt`, because the store learned to fold `lastActivityAt` first. The
  bot counts from the day it was made, and an empty chat tab does not count. `updatedAt` would be wrong here: a new model
  moves it.
- The card is older than both times. `updatedAt` stands in, as `card.rs` tells clients to do.

iOS keeps the time from the card. Android does not: `applyThreadEventToCard` raises
`updatedEpochMs` to the newest log line of a batch, so opening a renamed chat would move its bot. Android therefore gets
`ThreadSummary.lastActivityAtMs`, which only cards set. The host sends the card again when a run starts or finishes.

Known differences from "latest message", which need a time the host does not record yet:

- A message posted without a run, such as one from a webhook, changes the preview line and not `lastActivityAt`.
- A message the bot sends during a run counts when the run finishes. The person's message counts at once.
- A scheduled run that ends without a message still counts, so a bot with a frequent silent routine stays near the top.

Auto-settling reads `lastActivityAt` too, so changing what moves it in the store is a separate decision.

## Decisions

- A bot's time is the newest one of its session and its open chat tabs. Archived chats and closed tabs do not count. The
  phones already add up activity and unread marks over the same chats.
- The time on a web row is the time it is sorted by. Otherwise a renamed bot would show a new time in an old place.
- The web list no longer puts bots that need the person or work above the others. A reply could not reach the top past such a
  bot. Those rows keep their label, and the requests stay in the Inbox.
- Pinned bots do not move. On a phone that also covers the pins chosen before the person picks any: the main bot and the
  first two members by name. Sorting those by time would swap the tiles with every reply.
- With several main bots in one phone roster only the first is fixed, as before. The others are sorted by time.
- Bots without a time come last. Equal times are ordered by bot key on the desktop, and by name, computer and bot id on the
  phones. Neither depends on the order in which frames arrive. On a phone a rename can therefore swap two bots whose times
  are equal or missing.
- At launch, Android gets the bots before their cards. Until its card arrives, a bot keeps the time from the saved roster.
- Times are compared as milliseconds, because two hosts may write the same moment differently.

## Plan

1. Core: `BotRosterRow.last_activity_at_ms`, read from cards and saved bots. `layout_desktop` and `layout_phone` sort by it.
2. Web: the same rule in `botRoster.ts`, `BotRowData.updatedAt` from the bot's open chats in `botRows` and `poolMainRows`,
   and the More popover.
3. iOS and Android: carry the time from the core's rows to the layout, include it in the layout cache keys, save it with the
   roster, and change both stand-ins.
4. Tests that fail first, on each surface: the reported order, a reply that moves the lowest bot to the top, and equal or
   missing times. The shared vectors in `bot-roster.json` and `bot-roster-native.json` hold the clients to one rule.
5. No CSS changes and no change under `crates/goat2-host-core`.

## Plan audit

Independent review of this plan by Claude Opus 5.6 at high effort, reading code only. Verdict: fail, with one P1.

- P1, Android moves a bot when its chat is opened. Fixed as described under "Which time", with a test that replays an old run
  followed by a newer rename.
- P2, cases where `lastActivityAt` is not the latest message. Listed above.
- P2, the iOS launch snapshot is only written when its signature changes, and the signature had no bot times. Added.
- P2, Android layout input, save signature and search. Added to the plan.
- P3, compare keys with `<` in TypeScript, and say what happens to a second main bot. Both done.

## Checks

Observed on macOS on 2026-12-24 and 2026-12-25. "First commit" is `626833a715`. "Final" is the commit after it, which
fixes the review findings.

| Check | Result |
|---|---|
| New tests before the change | failed on the web, in Rust, on iOS and on Android with the reported order |
| `cargo test -p goat2-client-core -p goat2-client-ffi`, final | 1,533 passed |
| Clippy with warnings denied, client core, FFI and cache, first commit | clean |
| `@goat2/client` tests, first commit | 4,096 passed |
| `apps/web` unit and performance tests, first commit | 11,456 passed, 5 files failed on a loaded Mac. Alone, 4 passed at once and `notifications.perf.test.ts` on the second try |
| `apps/web` browser tests of `src/bot-home` and `src/app`, first commit | 83 passed |
| `apps/web` unit tests of the changed areas and typecheck, final | 895 passed, clean |
| Android `testPreviewDebugUnitTest`, first commit | passed |
| Android roster and shared vector tests, final | passed |
| The same Android tests with the real Rust library in place of the stand-in, first commit | passed |
| iOS `swift test --skip testALink`, final | 6,687 run, 0 failed |
| Parity, frontend, discipline, `cargo fmt` | passed at the first commit |
| Ratchets | one regression, `host-core-src-lines` (88,049 of 88,000), which the baseline has too |

- The iOS tests that open a link hang on this Mac. `testALinkInADecisionOpensItsThread` hangs at the baseline too.
- `Beta12FastSyncAndParityTest.retryBotRosterInPlaceOnConnectedHostAcceptsBotChangedUnderNewSubIdWithoutCardsReset` fails with
  the real Rust library (`FfiCloudAuthException.Conflict`). It passes with the stand-in. Not checked at the baseline.

NOT RUN: CI, the remaining web browser tests, Windows and Linux, and paired phone apps. This Mac has no iOS Rust targets and no
Android NDK, so the phone images are renders with preview data and the stand-in core: iOS in the Simulator, Android in
Robolectric.

### 2026-12-25, after merging `goat2` at `e7168acd8a`

iOS Build 31 (#7279) and Android Beta .31 (#7276) landed first. The one conflict was in `NativeHotShellSnapshot.swift`, where both
sides added a field to the saved bot. Both fields stay. Observed at the merge commit `adba8f5a5d`:

- iOS `swift test --skip testALink`: 6,837 run, 0 failed.
- Android `testPreviewDebugUnitTest`: passed.
- `apps/web`: 617 unit tests of the changed areas and 69 browser tests of `src/bot-home` passed. Typecheck is clean.
- Shared roster vectors in TypeScript, parity, frontend, discipline, `cargo fmt` and all ratchets passed.

NOT RUN at the merge commit: Rust tests and Clippy, and paired phone apps.

## Code review

Independent review of `0c1534da02..626833a715` by Claude Opus 5.6 at high effort. Verdict: pass, no P0 or P1. Its four P2 findings
(unused chats, Android at launch, this file, missing tests) are fixed in the final commit, which was not reviewed again. One
suggested test is still missing: that the iOS launch snapshot is written again when only a bot's time changes.

Left open from P3:

- The Rust store's own saved roster is not refreshed by `card_changed`. No screen reads it.
- iOS writes its saved roster on every change of a time. Android waits two seconds and groups them.
- The iOS launch snapshot skips an update within two seconds of the last one and does not catch up.
- Rust and TypeScript order keys with characters outside the Basic Multilingual Plane differently. Bot ids are ASCII.
