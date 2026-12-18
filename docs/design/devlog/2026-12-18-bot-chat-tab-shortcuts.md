# Bot chat tab shortcuts (#6310)

## Goal

Working with several bot chat tabs from the keyboard (issue #6310, reported on the Windows desktop app connected to a
macOS host): Alt+R renames the chat tab on screen, Ctrl+W (Cmd+W on macOS) closes the active chat tab and leaves the
right panel alone, and new, close, rename, next, previous and reopen of a bot chat tab are bindable commands with
defaults that act on the active tab without clicking it first. The issue's Korean spellcheck part shipped in #6311 and
is out of scope here.

## Baseline and audit

- Baseline `origin/goat2` at `f33db24edf` (2026-12-18).
- Inferred from reading code, confirmed by a failing test: `dispatchDailyShortcut`
  (`apps/web/src/ui-state/v1ShortcutsDispatch.ts`) took the bot view's chat as `cur.bot.threadId` and read
  `cur.cards[threadId]`. A bot on the Hub (another machine; `poolMainRows`) carries the bare thread id, while its cards
  are keyed by `threadKey(id, machine)`, so the card was missing and `rename_thread` returned false with no feedback.
  A local bot's tab already worked, because its key is the bare id.
- Ctrl+W: the defaults bind `mod+w` only to `terminal.close` (terminal focus) and `rightPanel.close` (elsewhere). In the
  bot view `close_active` closed the bot's right panel. No command closed a bot chat tab.
- Desktop: `DesktopApplicationMenu.ts` registers no menu accelerator for Cmd/Ctrl+W, T, Tab, F2 or Alt+R, so those
  keys reach the renderer on every platform. Nothing in the desktop app needed to change. A new menu test keeps it so.
- GOAT 1 had one conversation per bot (no tabs), so there is no v1 code to lift. The tab keys follow browsers and
  editors.

## Decisions

- Alt+R and every other bot-view shortcut that reads the active card look it up by `botThreadKey(cur.bot)`. Alt+R keeps
  the rename dialog, as in Threads, for the session thread or the tab that is showing.
- New contract commands `botTab.new`, `botTab.close`, `botTab.rename`, `botTab.next`, `botTab.previous` and
  `botTab.reopen` (`packages/contracts/src/keybindings.ts` `BOT_TAB_KEYBINDING_COMMANDS`). Older clients drop the
  unknown commands (`ResolvedKeybindingsConfig` is forward compatible). The host stores keybindings as opaque rules.
- Their defaults hold only while a bot chat that shows its tab bar has focus (`botChatFocus`: focus inside Workspace's
  `[data-bot-chat-column]` or the tab bar itself, which sits outside the column while a Hub chat loads, or no focused
  element while it is shown). Without a tab bar the keys keep their global commands. Cmd/Ctrl+T new, Cmd/Ctrl+W close,
  Cmd/Ctrl+Shift+T reopen, F2 rename in place, Ctrl+Tab / Ctrl+Shift+Tab and Cmd/Ctrl+Shift+] / [ next and previous.
  Ctrl+Tab is Ctrl on macOS too, because Cmd+Tab is the app switcher. macOS Ctrl+W stays the text field's own key.
- `botChatFocus` is read from the key event's own target inside `resolveShortcutCommand`, as `editableFocus` is, so
  every listener resolving the same key agrees. Labels and the desktop's forwarded page chords
  (`effectiveShortcutsForCommand`) leave it unset, so Cmd/Ctrl+W and Cmd/Ctrl+Shift+T stay forwarded to the right panel
  from a focused web page.
- `thread.previous`, `thread.next` and `view.reopenClosed` defaults gain `when: "!botChatFocus"`. They never acted in the
  bot view, and the Settings conflict check counts a rule without a condition as clashing with every conditional rule
  on the same chord. Their keys are unchanged.
- The mounted `BotChatTabBar` carries out the commands through `ui-state/botTabCommands.ts`, the way
  `modelPicker.toggle` reaches the active model chip. It registers with a React 19 ref callback that returns its cleanup,
  so the frozen effect-hook ratchet does not grow. Tab operations keep the bar's busy guard, error line and remembered
  chat. A command with nothing to act on returns false. The default Cmd/Ctrl+W on the first chat, which never closes,
  keeps closing the right panel as before. A person's own `botTab.close` chord never does. Ctrl+Tab from a focused
  tab moves keyboard focus to the tab now showing.
- F2 starts the tab bar's inline rename on the active tab. Enter or Escape returns focus to where it came from (the
  composer), and a guard stops the blur that this causes from saving twice or saving a cancelled name.
- Not changed (issue section 5, minor): Alt-only shortcuts still wait while an IME composition is active
  (`resolveDailyShortcut` keeps letting only Cmd/Ctrl chords through mid-composition), and `alt+arrowup/down` stays
  `bot.previous/next` in the composer (#4246's choice). Both are behavior choices outside this fix.

## Verification (observed on this branch)

- Red first: `apps/web/src/bot-home/BotChatTabShortcuts.test.tsx` drives the whole App over the demo FakeHost and
  presses keys in the bot composer. With the product files reverted to the base, 5 of 6 failed: Hub Alt+R, Windows
  Ctrl+W, macOS Cmd+W, Ctrl+T/Ctrl+Tab/Ctrl+Shift+]/[/Ctrl+Shift+T, and F2. The local-bot Alt+R guard passed on the base
  as expected. All 6 pass with the fix.
- `apps/web/src/ui-state/botTabShortcuts.test.ts` checks the resolver per platform (Win32, Linux, MacIntel) inside and
  outside the bot chat. `apps/web/src/browser/forwardedShortcuts.test.ts` keeps the page-forwarded right-panel chords.
  `apps/desktop/src/window/DesktopApplicationMenu.test.ts` checks that no menu accelerator takes the bot tab keys.
  `apps/web/src/defaultKeybindings.test.ts` checks that no default chords conflict on macOS, Windows and Linux.
- Web vitest over `src/ui-state`, `src/bot-home`, `src/browser`, `src/components/settings`, `src/rightPanel`,
  `src/sideChat`, `src/defaultKeybindings.test.ts`, `src/keybindingsStore.test.ts` and `src/keybindings.test.ts` on
  `1c929ea4fb`: 147 files and 919 tests passed. An earlier broad run had `sessionUiStore.test.ts` time out 3 times
  under load; it passed alone and in the later runs.
  Desktop `node --test` over `src/window/DesktopApplicationMenu.test.ts` and `src/preview/{Manager,Input,ipc}.test.ts`:
  59 passed. `packages/contracts` and `packages/shared` suites: 1098 and 1835 passed.
- Real browser: the prototype web app (`pnpm dev`, demo host) in headless Chromium on macOS. On a new Standup tab,
  Option+R in the composer opened the rename dialog for that tab, F2 started the inline rename and Cmd+W closed the
  tab, with no page errors. The PR description carries the screenshots.
- `pnpm run typecheck` in apps/web, apps/desktop, packages/contracts and packages/shared, `pnpm lint:oxlint`,
  `pnpm check:ratchets`, `node scripts/check-discipline.ts` and `git diff --check`: exit 0.

NOT RUN: a live Windows desktop app against a macOS host (the report's setup); the Playwright/browser vitest project;
the full web vitest suite; `scripts/ci-full.sh` (release-cut gate only).

## Review (Codex gpt-6.3-astra, high, default tier)

- Round 1 on `2c8a791744`: approve, 0 P0 and 0 P1. Four P2s and one P3, fixed in the follow-up commit with tests
  that failed on `2c8a791744` (3 failed, then passed):
  - After Ctrl+Tab, keyboard focus stayed on the previous tab, so F2 there renamed the wrong tab.
  - `botChatFocus` missed the tab bar of a loading Hub chat, and it claimed Cmd/Ctrl+T in a bot chat without a tab
    bar.
  - The first-tab fallback closed the right panel on a person's own `botTab.close` chord.
  - P3: a keyboard rename's return-focus target outlived a blur and redirected a later rename started on the tab.
- Open, not fixed here (P2): an older client that saves keybindings drops custom rules for commands it does not know,
  `botTab.*` included (`apps/web/src/keybindingsStore.ts`, host appearance store). This holds for any new
  keybinding command, so it is outside this fix.
