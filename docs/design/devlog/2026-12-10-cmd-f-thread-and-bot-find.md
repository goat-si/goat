# Cmd/Ctrl+F find in threads and the GOAT Bot chat

## Goal
Cmd+F on macOS and Ctrl+F on Windows and Linux search inside the conversation on screen, in a thread and in the GOAT
Bot chat alike, and reach W4-1 history search from there (owner request 2026-12-10).

## Baseline & Audit Evidence
Baseline `origin/goat2` e02c13d8e7 (2026-12-10). Observed by reading code at that commit:

- A thread already opened the GOAT 1 inline find bar on Cmd/Ctrl+F through a hardcoded window listener
  (apps/web/src/threads/ThreadMode.tsx:178 at e02c13d8e7); `e2e/find-bar.spec.ts` covered it. The listener accepted
  Ctrl+F on macOS (the text-editing "forward one character" key), ignored terminal focus, and opened find by the raw
  card id, while the timeline keys find by `threadKey(card.id, card.machine)`.
- The GOAT Bot chat mounted `V1ThreadTimeline` without `enableFind` (apps/web/src/app/BotChat.tsx:575 at e02c13d8e7)
  and had no listener: Cmd+F did nothing there.
- `mod+f` binds `chat.find`, `preview.find` and `files.find` (packages/v1/shared/src/keybindings.ts:195,226,260);
  `mod+shift+f` is `projectSearch.toggle` (same file:229). The Electron menu claims no F accelerator
  (apps/desktop/src/window/DesktopApplicationMenu.ts).
- The demo host's `search_threads` read `line.item.body`, but `TurnItem` is flat on the wire
  (packages/contracts-rs/src/generated/TurnItem.ts:52), so demo history search matched titles only.
- Mobile has no in-conversation find in Thread or Bot screens (only the composer's @-mention thread picker).

## Decisions
- Option A (coordinator, 2026-12-10, after the conflict was raised): Cmd/Ctrl+F keeps the GOAT 1 find bar and gains it
  in the Bot chat; the find bar gets a Search history button that opens W4-1 on This thread with the query. Option B
  (Cmd+F opens the W4-1 dialog) would have replaced a working GOAT 1 shortcut.
- One handler for both views (apps/web/src/threads/threadFindShortcut.ts) resolves the user's `chat.find` binding and
  skips terminal, focused browser preview, open file view, dialogs/menus/popovers and shortcut capture.
- Cmd+Shift+F is not bound to history search: it is taken.
- ThreadFindBar becomes a recorded adaptation with an `actions` slot (scripts/v1-lift.d/findbar.txt).
- Mobile parity is a follow-up: adding find there is a new feature with its own simulator-evidence gate.
- Review round 1 (A-Gate and C-Gate, codex xai/grok-4.7 xhigh, on 4dc3cd05ce): BLOCK with three P1s, all fixed on top.
  A bot's split thread now finds in itself when it holds focus or covers the inert bot chat (narrow takeover). A side
  chat finds in itself, as GOAT 1's embedded side view does. Focus in the right panel (GOAT 1's \`!previewFocus\`) or in a
  file view keeps the key there, so a text field such as the Files filter keeps Cmd/Ctrl+F. Also fixed: the find bar's
  Escape leaves menus and popovers alone, and the history dialog drops a pending search when it closes.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_cmd-f-thread-and-bot-search | Cmd+F lane | web find shortcut, history button, demo search fix | 4dc3cd05ce (round 1 head), round 2 head in the PR (2026-12-10) |

## Verification Proofs
On 4dc3cd05ce:

- Red first, observed by reversing the source changes over the new tests: BotChatFind.test.tsx 3/4 fail,
  fakeSearch.test.ts 2/2 fail, e2e/find-bar.spec.ts 3 new tests fail; the 3 GOAT 1 find-bar tests pass on base.
- `pnpm exec vitest run` over find, history search, bot-home, shortcuts, threads, IME and keybinding suites: 95 files
  pass; BotChatFind.test.tsx 4/4, ThreadFindHistory.test.tsx 2/2, fakeSearch.test.ts pass.
- `pnpm exec playwright test e2e/find-bar.spec.ts`: 8/8 pass, including Light and Dark screenshots of a thread and the
  Bot chat.
- `node --test src/window/DesktopApplicationMenu.test.ts` (apps/desktop): 4/4 pass.
- `pnpm -r typecheck`, `pnpm check:ratchets` (file-lines-over-1000 0, react-effect-hooks unchanged),
  `pnpm check:i18n` (9 languages, 0 missing), `python3 scripts/v1-lift.py --check` (0 problems),
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings): pass.

After round 1, on the working tree that became the round 2 head: the new side chat and split thread e2e tests fail on
4dc3cd05ce and pass after the fix; BotChatFind.test.tsx 5/5; 96 vitest files pass; find-bar.spec.ts 10/10 and
split-view.spec.ts pass; \`pnpm -r typecheck\`, ratchets, i18n and v1-lift pass. Already failing on e02c13d8e7 and unchanged
here (observed by running them on the base source): 5 tests in e2e/side-chat.spec.ts and "the shortcut focuses the
visible question and a custom key opens Inbox" in e2e/needs-answer-shortcut.spec.ts.

NOT RUN: full Playwright suite; Electron packaged-app keyboard check on Windows and Linux; cross-platform full CI.

## Open Gaps
- P3: mobile Thread and Bot screens have no in-conversation find; scope a mobile find bar separately.
- P3: in the demo layout the find bar sits over the thread details card (already so at e02c13d8e7).

