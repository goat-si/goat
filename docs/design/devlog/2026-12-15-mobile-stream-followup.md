# Mobile Bot feed: no row work on renders that change nothing the rows read

## Goal
Long GOAT Bot conversations on the native thread feed should do no JavaScript row work when the feed renders
again without a change to anything its rows depend on. That covers scrolling, history paging and screen state
changes, both while a reply streams and when the chat is idle. Bottom lock, the unread divider, history paging,
Find, the React `<Activity>` remount and keyed revision ordering must keep working. This lane does not restructure
the feed.

## Baseline
- Base: `4e676e523da0` (`goat2_mobile1215_stream`, 2026-12-15).
- Class: C2 (one feed component, its pure row mapper and their tests; no contract, native, host or screen change).
- Scope: `apps/mobile/src/features/goat-bot/GoatBotNativeFeed*`, `goatBotNativeRowMapper*`, this devlog.

## Audit
Work done per update was read from the source and from Metro's iOS release React Compiler output for
`GoatBotNativeFeed.tsx` (babel-preset-expo with `supportsReactCompiler`):
- A text delta already does little work. `createNativeChatMapper` remaps only the streaming tail, the item cache
  reuses every other row object, and `goatBotFeedOps` sends one `appendText`.
- The compiler puts `mapChat(...)` in one memo scope whose dependencies include values the rows never read:
  `history` (GoatBotScreen builds `{ ...historyControls, onLoadEarlier }`), `page`, `heldFirst` and
  `streamingSources`. Whenever one of these changes identity, the feed rebuilds a live text map with the same
  contents and calls the mapper again:
  - idle chat: `mapGoatBotNativeRows` walks every item (input objects, cache lookups, eligibility check) and returns
    a new `rows` array. The send effect then runs again and `goatBotFeedOps` compares the whole window by identity
    to find nothing.
  - streaming chat: the tail fast path remaps the tail, copies the window and runs `replyFallback` (table,
    live-visual and media scans) over the whole live reply again.
- Theme conversion is already memoized by the compiler (`goatBotNativeFeedTheme` depends only on
  `themeVariables` and `baseFontSize`), so it is left alone.
- Visible-range events (`nativeVisibleItemIndexes`) scan the items, but native code sends them only when the range
  changes or the scroll ends (`GoatThreadFeedView.swift` `emitVisibleRange`, Android `emitVisibleRange`), so they
  are not a per-frame cost. Left for later.

## GOAT 1 comparison
GOAT 1 draws the Bot chat with `LegendList` and a memoized row (`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:113`
`GoatBotTimelineRow = memo(...)`, `renderItem` in `useCallback` at :495, streaming rows at :630, v1 `98ff572b9c2`).
A parent render there re-renders no unchanged row. GOAT 2 maps rows in JavaScript and diffs them for the native
feed, so the matching guarantee must hold for the whole window. Before this change it held only when every memo
dependency kept its identity.

## Decision
`createNativeChatMapper` now returns its previous result object when a call brings the same row inputs:
- the same `items`, `streaming`, `captions`, `settledProposals`, `opensEvent` and `now` (by identity), and
- live text with the same entries and labels with the same fields (by value, because the feed rebuilds both on
  each render).

The `rows` array therefore keeps its identity, the send effect in `GoatBotNativeFeed` does not run, and nothing is
mapped, checked or compared. Any change to an input the rows read still remaps, as before, through the tail fast
path or the item cache. `GoatBotNativeFeed` passes one shared empty array while it shows the RN feed, so that case
returns the previous result too.

Batches, revisions, the unread barrier, the history anchor, the Activity and StrictMode revive path and the
fallback rules are unchanged. They all start from the send effect, which still runs whenever the rows change and on
every effect remount.

## Verification
- Red before the fix (`git stash` of the two source files at base `4e676e523da0`, tests kept):
  `pnpm exec vp test run --project react --project unit --maxWorkers 2 src/features/goat-bot/GoatBotNativeFeed.test.tsx src/features/goat-bot/goatBotNativeRowMapper.test.ts`
  failed 2 of 81 tests:
  - `does no row work when a long chat renders again with nothing its rows read`: `expected 3 to be +0`, three
    re-parses of the streaming reply across three same-content renders.
  - `returns the previous window itself when a render brings no new row input`: the mapper returned a new object.
- Green after the fix, same command: 81 of 81 passed.
- The new feed test uses a 3,001-row chat with props built as GoatBotScreen builds them (new paging object and
  source map on each render). Three re-renders while streaming and three while idle read no item, parse no reply
  and send no batch. The next delta is sent as one `appendText`. The mapper test checks that captions, a changed
  `opensEvent`, settled proposals and labels still remap.
- Per-update work on the same long fixture: 3,001 rows, a reply streamed in 300 deltas to 10,863 characters, React
  `Profiler` `actualDuration`, Node V8, React Compiler build. Three runs each:

  | update | before (ms) | after (ms) |
  |---|---|---|
  | text delta | 0.255-0.343 | 0.211-0.246 |
  | render with nothing the rows read, streaming | 0.148-0.199 | 0.081-0.088 |
  | render with nothing the rows read, idle | 0.817-1.128 | 0.063-0.069 |

  No batch was sent during these renders, before or after. Hermes without a JIT is slower than V8, so the absolute
  numbers on a device will be higher.
- Wider set, after the fix: `GoatBotScreen.nativeFeed`, `GoatBotScreen.longReply`, `GoatBotScreen.unread`,
  `GoatBotScreen.stability`, `GoatBotNativeFeed`, `goatBotNativeRowMapper`, `goatBotChatRows` and
  `reactCompilerCoverage`: 8 files, 2,173 tests passed (`--maxWorkers 2`).
- `pnpm exec tsc --noEmit` (apps/mobile): exit 0.
- `pnpm lint:oxlint` on the four changed files: exit 0, no findings.
- `pnpm check:ratchets`: exit 0.
- `node --experimental-strip-types scripts/check-discipline.ts`: 0 findings.

NOT RUN: iOS Simulator or Android emulator run and screenshot. The brief forbids device use here, and the parent
owns integration and device proof.
NOT RUN: Hermes timing on a device. The numbers above are from Node V8.
NOT RUN: Codex Terra review. The brief forbids launching more agents.

## Open
- `nativeVisibleItemIndexes` could use an id-to-index map built once per `items`. It runs only on visible-range
  changes, so it was left out of this slice.
- Each streamed delta still reaches the feed through an effect in `LiveReplyText` followed by a feed state update
  (two commits). Removing that step would change how live text reaches the feed, which counts as a structural
  change, so it is not done here.

## Follow-up: new labels or time format with the same items
An integration audit found that the row cache and the held streaming window did not account for labels.
`mapGoatBotNativeRows` reuses an item's rows when its own inputs are unchanged, and the streaming fast path reuses
the held window. Neither checked `labels` (the words from `gt` and `formatTime`). After a language change with the
same items, kept rows still showed the old words and times. This also happens at base `4e676e523da0`, so it predates
`f5a94a8742d`. That commit's own check compared labels correctly, but the caches underneath it did not.

- Reproduced red, with the mapper and feed at both `4e676e523da0` and `f5a94a8742d`:
  - `goatBotNativeRowMapper.test.ts` `remaps every row for new labels or a new time format, then streams the next
    token as one row`: on the held streaming window the day and user times stay "12:00" after the time format changes.
  - `GoatBotNativeFeed.test.tsx` `redraws kept rows in a new language without remapping them again on the next token`:
    the `useSafeGT` mock now reads a translation table. After a switch to Korean the context-cleared separator and the
    untitled artifact chip stay in English.
- Fix: `createNativeChatMapper` remembers the labels it mapped with. When a call brings labels with different words or
  a different `formatTime`, it starts a new row cache and drops the held window, so the whole window is mapped once
  with the new labels. It checks this with the same `sameLabels` comparison its unchanged-input check uses.
- After the change the relabeled window sends one `updateItem` per changed row. The next token keeps every other row
  object and sends one `appendText`; both tests assert this.
- Cost on unchanged streaming: the mapper alone takes 3.45-3.57 µs per delta before the change and 3.66-4.39 µs after,
  on a 3,001-row window with labels rebuilt each call (Node V8, 3 runs each). The only added work is the label
  comparison.
- `pnpm exec vp test run --project react --project unit --maxWorkers 2 src/features/goat-bot/GoatBotNativeFeed.test.tsx src/features/goat-bot/goatBotNativeRowMapper.test.ts`:
  83 passed. With `GoatBotScreen.nativeFeed`, `longReply`, `unread` and `stability` added: 6 files, 106 passed.
  Mobile `tsc --noEmit` exit 0. oxlint on the changed files exit 0.
- `goatBotTime` uses a formatter created once when its module loads, so in the app only the `gt` labels change at run
  time. The `formatTime` path is covered for callers that pass a new formatter.

NOT RUN: simulator or emulator language switch (owned by the parent).
