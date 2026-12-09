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

## Audit (A-Gate)
Pending.

## Verification Proofs
Pending.

## Open Gaps
Pending.
