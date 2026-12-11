# Automatic earlier-turn loading at the top of threads and Bot chats

## Goal
Scrolling up in a thread or a Bot chat, on Web/Desktop and Mobile, loads the earlier turns by itself:
nothing while the timeline opens at the bottom, one request per page however long the reader keeps
scrolling, the row being read held still while a page lands (also while an answer streams below), a
failed page that waits for Retry, and a Load earlier button that stays reachable for keyboard and
screen reader users and for lists too short to scroll.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `6a2386c01f9` (2026-12-12). Inferred from reading code at that commit:

- Web and Desktop draw threads (`apps/web/src/threads/thread-mode/ThreadColumn.tsx`) and Bot chat
  (`apps/web/src/app/BotChat.tsx`) through one `MessagesTimeline` (LegendList 3.3.5), whose header
  `TimelineHistoryControl` was a manual button only. The client already refuses a second
  `read_page` while one is in flight (`packages/goat2-client/src/threadCommands.ts` `planReadOlder`).
- `MessagesTimeline.tsx` is a GOAT 1 lift pinned byte for byte by `apps/web/src/timeline/rowsFilter.test.ts`;
  every adaptation is recorded there as a reversible hunk.
- Mobile coding threads already auto-load on upward scroll (`apps/mobile/src/features/threads/useThreadFeedHistoryAndEndPin.ts`,
  `thread-feed-landing.ts` `nextAutoLoadEarlierPageKey`). Mobile Bot chat
  (`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx`) had no earlier-history control even though its
  conversation pages through the same thread store (`environmentThreadDetails.historyAtom`).

Observed (browser probe, App + FakeHost long thread, Chromium): with only LegendList's
`maintainVisibleContentPosition`, the reading row's offset stayed at 0 px in all 45 sampled frames of a
prepend, idle and while an answer streamed below, at 300 px and at 0 px from the top.

## Decisions
- Web prefetch listens only to the viewport's upward navigations (detected upward scroll, upward wheel or
  key), so opening, resizes, scroll clamps and LegendList's own adjustments never ask
  (`apps/web/src/components/chat/timelineEarlierHistory.ts`). Prefetch distance 520 px, re-arm below 1040 px.
- Anchor restore: the row being read is captured before the request (and followed while it is out), and its
  DOM offset is checked after the prepend commits. A check inside the parent `useLayoutEffect` read a 3010 px
  page as -3010 px drift, because LegendList corrects scrollTop in that commit but moves its rows in a store
  update after the parent's effect; so the check runs in the next animation frame (still before that frame
  paints) and corrects residual drift through LegendList's `setVisibleContentAnchorOffset`, never by a
  `scrollHeight` delta. The scroll node keeps `overflow-anchor: none`.
- The history slot keeps one height through idle, loading and done (a 28 px loading row that left with the
  page moved the reader for one frame in the streaming case).
- Mobile Bot chat reuses the thread feed's guard (`nextAutoLoadEarlierPageKey`) and arms only on the person's
  drag or its fling after the list's `onLoad`; it holds visible rows with LegendList's
  `maintainVisibleContentPosition` while reading above the end.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_feat-chat-auto-top-scroll` | this lane | web + mobile | see PR (2026-12-12) |

Commits: `b73b0e3b1a3` red web browser suite (4 of 5 red), `81d4e4b0e63` web implementation,
`7c91ceb8c6d` red mobile tests, `69b1d274b91` mobile implementation.

## Verification Proofs
On `69b1d274b91` unless stated:

- `pnpm --dir apps/web exec vitest run --project browser src/timeline/autoLoadEarlier.browser.test.tsx src/timeline/olderPagesKeepPosition.browser.test.tsx`: 8 passed. On `b73b0e3b1a3`: 4 of 5 new tests failed (no request sent).
- Web unit: `timelineEarlierHistory.test.ts`, `TimelineHistoryControl.test.tsx`, `rowsFilter.test.ts`: 16 passed.
- Mobile unit: `reactCompilerCoverage`, `colorClassCoverage`, `useGoatBotEarlierHistory`, `ThreadFeedSyncAndPaging`, `src/i18n/`: 1870 passed.
- `pnpm -r typecheck`, `pnpm run check:ratchets`, `pnpm run check:i18n` (0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings): exit 0.
- Mobile react project `src/features/goat-bot/`: 24 files / 44 tests fail identically on the baseline and on this branch (`__DEV__ is not defined` from Expo's async-require setup, a session mock without `usePreparedConnection`); 743 pass in both.

NOT RUN: iOS Simulator / Android emulator capture of the Bot chat and thread feed loading earlier history (no paired device session in this lane).

## Open Gaps
1. Mobile: no screen-level test renders `GoatBotScreen` with paged history, because every full-screen
   GoatBotScreen test already fails on the baseline (above). Next: repair that harness, then add a screen test.
2. Mobile: Simulator proof of the Bot chat auto-load and anchor hold (NOT RUN above).
