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

The sort key is `lastActivityAt`. A card without one was folded by an older host, and `card.rs` tells clients to use
`updatedAt` there. iOS keeps this time from the card. Android does not: `applyThreadEventToCard` raises
`updatedEpochMs` to the newest log line of a batch, so opening a renamed chat would move its bot. Android therefore gets
`ThreadSummary.lastActivityAtMs`, which only cards set. The host sends the card again when a run starts or finishes.

Known differences from "latest message", which need a time the host does not record yet:

- A message posted without a run, such as one from a webhook, changes the preview line and not `lastActivityAt`.
- A message sent during a run counts when the run finishes.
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
  phones. Neither depends on the order in which frames arrive.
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

NOT RUN: everything. The change is not written yet.
