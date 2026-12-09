# Mobile in-conversation find: threads and the GOAT Bot chat (#4883 mobile parity)

## Goal
#4883 gave web and desktop Cmd/Ctrl+F find in threads and the Bot chat, with a Search history button into W4-1. Mobile
had none (devlog 2026-12-10-cmd-f-thread-and-bot-find.md, Open Gaps P3). This slice adds a find bar to the mobile
Thread screen and the GOAT Bot chat: opened from the header (thread actions menu, a bot header button) and Cmd+F on a
hardware keyboard, with a `1/N` counter, previous/next, scroll to the match, close, and Search history, which opens a
W4-1 history search sheet on This thread (bot: its chat thread) with the query carried over.

## Baseline
`origin/goat2` 2804afd956 (2026-12-10). Observed by reading code at that commit:

- No find in `apps/mobile/src/features/threads/ThreadDetailScreen.tsx` or `goat-bot/GoatBotScreen.tsx`; mobile has
  no W4-1 history search either (`searchGoat2Threads` in `packages/v1/client-runtime/src/goat2/searchMethods.ts`
  sends only query, projectIds, titlesOnly, limit).
- Cmd+F already reaches JS as the `focusSearch` hardware command (iOS `GoatKeyboardCommandsModule.swift:40` "Find",
  Android `KEYCODE_F`); five list toolbars register it (ThreadsTabHeader, WorkspaceToolbar(.ios), ThreadListToolbar,
  ThreadNavigationSidebar). `dispatchHardwareKeyboardCommand` runs the newest registration first, and those
  handlers re-register when their identity changes, so the order is not stable.
- A thread can scroll to a message today: `requestThreadMessageJump(threadKey, messageId)`
  (`threads/threadMessageJump.ts`), which loads older history until the message is in the feed and opens its fold.
- The thread header's actions menu (`threads/ThreadHeader.tsx`, iOS native menu + Android AppBar menus) already
  lists Copy thread, side chat and history entries. The Bot route sets no header right items.
- `@goat/shared/threadSearch` (`countThreadSearchOccurrences`, `findThreadSearchOccurrences`) is GOAT 1's matcher
  (case fold, curly apostrophe), Hermes safe (no Intl). The web's `searchableMessageSegments` runs the unified markdown
  pipeline per message, too heavy to run per keystroke on a phone.
- `apps/mobile` is outside the TS line budget (`isBudgetedFile`), but ThreadDetailScreen (1907 lines) and
  GoatBotScreen (1005) get wiring only.

## Plan
1. `features/conversation-find/conversationFindStore.ts`: one external store `{ key, query, openId }` (open in at
   most one conversation, like the web's threadFindStore). `useConversationFindOpen(key)` returns a boolean, so the
   screens re-render on open/close only; the query lives in the bar.
2. `conversationFindMatches.ts` (pure): a plain-text projection of a message (markdown link targets, fences,
   emphasis and heading markers dropped), cached by message text; matches = every occurrence
   (`findThreadSearchOccurrences`), in feed order, with an excerpt; `stepFindIndex` wraps.
   Adapters: thread feed (`type: "message"` entries, excluding nothing else; the jump store takes the message id)
   and bot rows (`user` / `bot` rows with text).
3. `ConversationFindBar.tsx`: TextInput (autofocus, returnKey "search", submit = next), `1/N` / "No results",
   previous/next, Search history, close. Matching runs on a 120 ms debounced query in a `useMemo` over (entries,
   query); the screen never re-renders for a keystroke. Selecting a match calls `onReveal(match)` once per step or
   settled query. A "Loaded messages" note shows while the thread has older history. Tokens only (`bg-card`,
   `border-border`, `text-foreground(-muted)`), AppSymbol icons, 44/48 px targets.
4. Thread: `ThreadDetailScreen` renders `<ThreadConversationFind>` over the feed top (key, feed, history flag);
   reveal = `requestThreadMessageJump`. `ThreadHeader` adds "Find in thread" to the actions menu (not for drafts).
5. Bot: `GoatBotScreen` renders `<BotConversationFind>` with `unread.items`; reveal =
   `listRef.scrollToIndex({ viewPosition: 0.2, viewOffset: top overlay })`. iOS header right item (magnifying glass,
   "Find in chat"); Android gets the same button beside the bot chip (`MobileBotHomeChip` trailing slot).
6. Cmd+F: `useHardwareKeyboardCommand` gains an optional priority; a focused, visible conversation registers
   `focusSearch` at priority 1 (opens or refocuses its bar), so it wins over list search deterministically; a
   hidden one returns false and passes the key on.
7. Search history: `packages/v1/client-runtime/src/goat2/historySearchMethods.ts` adds `goat2.history.search`
   (W4-1 `search_threads` with `scope`, `threadId`, `hitsPerThread`, `contextMessages`, `limit`; remote hits keep
   their machine in the thread id like `searchGoat2Threads`). Mobile `HistorySearchSheet.tsx` (RN Modal page sheet):
   query field prefilled, This thread / Subtree / All (web parity: the find bar opens W4-1 without a project),
   hits with role, time and snippet; a hit in this conversation jumps there and reopens find with the query, a hit
   elsewhere opens that thread at the message. Shown only on a GOAT 2 (Pen) connection and for a thread on the
   paired machine (W4-1 refuses `thread`/`subtree` for another machine; web hides the button there too).
8. i18n: every new `gt()` string in all 9 catalogs (`apps/mobile/src/i18n/translations`).

## Verification floor
Red-first Vitest: matcher (occurrences, fold, markdown projection, wrap), store, bar (counter, step, close, debounce,
history action), thread header entry, bot header entry, priority dispatch, `goat2.history.search` frame and hit
mapping, history sheet (prefill, scope request, open hit). Gates: `pnpm --filter @goat/mobile typecheck`, targeted
`@goat/mobile` + `@goat/client-runtime` tests incl. `hermesRuntimeSafety`, `colorClassCoverage`, `AppSymbol`,
i18n catalogs; `pnpm check:i18n`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
`node scripts/check-discipline.ts origin/goat2 HEAD`. Simulator evidence: this Mac has no Xcode (NOT RUN, needed
before merge per AGENTS.md section 8).

## Audit (A-Gate, codex xai/grok-4.7 xhigh, on the plan above): BLOCK, three P1s, all addressed before code
- P1 a second match inside one message cannot move the view: the jump store scrolls a message's row, not an
  occurrence (web marks the exact text, useThreadFindNavigation.ts:213). Decided: each step re-reveals the row (the store
  takes the same message again after the previous jump finished) and the bar shows an excerpt of the exact occurrence;
  scrolling inside a row would need text layout measurement. The bar opens on the newest match (the reader of a chat
  sits at its end) where the web starts at the viewport (ThreadFind.tsx:74); Return steps to the older match. Bot
  rows scroll with `scrollToIndex`, as the chat's unread pill already does next to `maintainScrollAtEnd`.
- P1 older history: the web pages older history while the query is open (ThreadFind.tsx:57). On a phone that would load a
  whole thread for one keystroke, so the bar searches loaded messages, says so ("Searching loaded messages", "No
  results in loaded messages") and offers Load older; Search history covers the whole thread on the host.
- P1 Cmd+F while covered: list handlers return true while covered. Find registers `focusSearch` at priority 1 and only
  claims the key while its screen is the one on screen (`useIsFocused` for a thread, the chat's `visible`,
  `foreground`, no file opener over it and Home closed for the Bot); otherwise it passes the key on. A thread pushed over
  the Bot chat is the focused route, so it wins there.
- P2 `goat2.history.search` stays off `OrchestrationV2SearchThreadsInput`, records peer machines like
  `searchGoat2Threads`, enforces two characters, and the button shows only on a Pen connection for a thread on the
  paired machine: as built.

## Decisions
- Find state lives in `conversationFindStore` (one bar at a time); screens subscribe to a boolean only, and the bar to the
  query. Matching waits 120 ms after the last keystroke and is memoized over (messages, settled query); plain text is
  cached per message text.
- Text projection: `plainFindText` drops link targets, fence lines, emphasis, inline code ticks, heading and quote
  markers, without GOAT 1's unified pipeline.
- Entry points: thread actions menu "Find in thread" (iOS native menu, Android AppBar menu; any saved thread, remote
  ones included); Bot chat header magnifying glass on iOS, a 48dp button after the chip on Android; Cmd+F / Ctrl+F.
- Search history sheet tabs: This thread (This chat) / Subtree / All chats, the web's set when opened from find
  (no project). A hit in this conversation reopens find with the words and jumps to the message; a hit elsewhere opens
  that thread at the message with find open on the same words (web `openThreadFindQueryForId`).
- Screen suites that render GoatBotScreen or ThreadDetailScreen mock the two find modules (they mock state/session and
  navigation partially); find is covered by its own suites.

## C-Gate (codex xai/grok-4.7 xhigh)
Round 1 on 95592c9767: BLOCK, two P1s, fixed red-first in 9193d0c670.
- P1 a history hit was overwritten: reopening find with the hit's words made the bar reveal the newest match after the
  feed's jump, so an older hit (still loading) was dropped. The store now carries `start` (the hit's entry, cleared on
  typing); the bar starts there and leaves the move to the caller's jump.
- P1 Bot hits looked rows up by turn item id while W4-1 names the message id. Bot `user` / `bot` rows keep
  `messageId` (`packages/v1/client-runtime/src/goatBot/rows.ts`, pin in `scripts/v1-lift.d/v1_packages.txt`);
  `botRowIndexOfMessage` resolves the hit.
- P2 Load older now reveals once when it brings the first matches (once per settled query; streaming never moves the
  view); Load older and Search history are 44 pt / 48 dp; P3 failure copy neutral.
- `ConversationFind.test.tsx` mounts the real thread and Bot wrappers (the screen suites mock them): 2 of its 3 tests
  fail on the pre-fix code and pass after.
- Not taken (P3, recorded): hit context lines in the sheet, Bot find loading earlier rows, exact-range highlight.

## Verification Proofs
On 9193d0c670: mobile 364 files / 4251 tests pass (threads, goat-bot, keyboard, conversation-find, workspace, home,
hermesRuntimeSafety, colorClassCoverage, reactCompilerCoverage, i18n); client-runtime goat2 + goatBot 121 files / 1255
tests; web face tests (bot rows) pass; `pnpm -r typecheck` clean; `check:i18n` 0 missing, `check:ratchets`,
`v1-lift --check` 0 problems, `check-discipline` 0 findings.

Earlier, on 57d89ca4ed:

- Red first: the new suites failed before their modules existed (import errors); the priority test fails on the base
  dispatcher ("runs a higher priority handler first, whatever registered last": list ran first) and passes after.
- `pnpm --filter @goat/mobile typecheck`, `pnpm --filter @goat/client-runtime typecheck`: pass.
- `vp test run` over apps/mobile features threads, goat-bot, keyboard, conversation-find, workspace, home: 356 files,
  2496 tests pass. hermesRuntimeSafety, colorClassCoverage, reactCompilerCoverage, dependency-graph, i18n catalogs: pass.
  client-runtime `src/goat2`: 73 files, 582 tests pass (historySearchMethods 4/4, mobileRpcMethods).
- AppSymbol.test.tsx: 1 failure (`smartphone` in src/lib/composerChipPresentation.ts), the same on base 2804afd956;
  the symbols this slice uses (magnifyingglass, xmark, chevron.up/down, clock.arrow.circlepath) map.
- `pnpm check:i18n` (9 languages, 0 missing), `pnpm check:ratchets` pass, `python3 scripts/v1-lift.py --check` 0
  problems, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: iOS Simulator / Android emulator run and screenshot (this Mac has no Xcode; AGENTS.md section 8 needs it before
merge); hardware keyboard Cmd+F on an iPad; full CI.

## Open Gaps
- Simulator evidence (`scripts/mobile-paired-e2e.ts`, find bar open with matches in a thread and the Bot chat, and the
  history sheet) on a Mac with Xcode, uploaded with `scripts/pr-evidence-upload.sh`.
- P3: matches are not highlighted inside rows (the excerpt shows them); occurrence-level scrolling needs text layout.

