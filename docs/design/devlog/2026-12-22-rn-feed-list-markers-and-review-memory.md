# RN bot chat: long numbered lists, and review diffs kept in memory

## Goal

Long numbered lists show every item in the React Native feed on iOS. Diff text opened in review stops
growing for the whole app session. Find why the RN bot list loads slower than the native one.

## Baseline & Audit Evidence

Base: `1b9a43e11f` (2026-12-22). Live QA (reported, iPhone 17e): a 40-item list showed 1-19, a bare "20.", then
the last paragraph. Bot list 8.9-12.2 s against 2.3-2.8 s on native. Memory 579 to 1,284 MB in 22 minutes.

1. Lists (reproduced on the simulator). `FeedTheme.swift` gave every list one tab stop at 22 pt and no default
   tab interval. A marker wider than 22 pt leaves its tab without a stop, and `UILabel` ends layout there.
   At 16 pt, 1-40 measured 536 pt (20 lines) and needs 1,076 pt. 95-140 measured one line. A tab inside an item
   and bullets at 53 pt failed the same way.
2. Memory (reproduced in unit tests). `state/reviewTurnDiffs.ts` and `state/review.ts` kept the full diff text of
   every reviewed turn and worktree in kept-alive `Atom.family` members, which never forget a key on Hermes.
   24 reviews of 1M characters kept 24M. The share of the 1,284 MB this explains was not measured.

## Decisions

- The marker column fits the widest number of the list: digit count times the widest digit, the dot, and a gap
  of 0.375 of the text size. The minimum stays 22 pt, so bullets and 1-9 look the same at the default size. The
  default tab interval is the column, so no tab can end layout. Styles are built once per theme.
- Items separated by blank lines are separate lists to the parser, so each keeps its own column.
- Each review store is one map in recency order, capped at 4M characters and 64 turns or 16 worktrees. The newest
  answer always stays, so one diff over the cap empties the rest of its store. A connected review loads an evicted
  turn again when it is selected. A disconnected one no longer shows it.
- Only a new server answer renews an entry. A turn reopened from the five-minute query cache does not.
- No trim on a memory warning: that path also runs on every move to the background, and would drop the turns a
  reconnecting review still shows.

## Verification

- Before the fixes: 6 of 6 list tests failed on the simulator, and 3 review store tests failed.
- After: all GoatMobileKit tests pass on the iOS 26.0 simulator. Mobile typecheck passes, and the state, review,
  diffs, startup graph, Hermes and React Compiler suites pass (3,251 tests).
- `scripts/perf-guards-allowlist.json` lost the two entries this fixes.
- The paired mobile test host seeds a 40-item numbered list (`--open-thread list`), so a build can show the fix. The
  pull request description records the Release simulator run on its head.
- Independent review (Sonnet 5.6, high) of `8a0b09aa1f`: PASS, no P0, P1 or P2. A second light review of
  `19a4de9d0b` (the merge with goat2 `84ee147b17` and the seeded list): PASS, no P0, P1 or P2.

NOT RUN: a Release build on a phone, bot list timing, a memory profile.

## Open Items

Bot list speed is not changed. Findings from reading the code:

- A Pool Home has no roster on disk, so a cold start waits for the connection and the bot cards. Writing it to disk
  was tried and withdrawn after review found races (2026-12-17-mobile-bot-home-pool-cache.md). A small paired host
  took 2.9 s (2026-12-15-mobile-roster-continuity.md), so the rest likely depends on the fleet or the link.
- On the Bots tab the phone dials only its entry computer. When that is not the elected Hub and the Hub is paired
  directly, `mobilePoolRoute` waits for the Hub's connection and nothing asks for it. This needs a change to the
  one-hop policy and its own review.
- No workflow runs the new list tests: `native-ios.yml` does not trigger on this package, and `swift test` on macOS
  skips UIKit tests. They run with `xcodebuild test -scheme GoatMobileKit-Package` on a simulator.
- Older differences from the native app remain: a hard line break inside an item starts at the left edge, nested lists
  are flat, and items are renumbered from the first number.
- `cachedShellSnapshotAtom` keeps the last thread list of every paired computer in memory by design. On a large
  fleet it is the next place to measure.
