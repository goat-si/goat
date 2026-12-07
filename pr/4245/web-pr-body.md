## Summary

Four of the six items in #4245 (owner report, Korean UI, Nightly 0.1.0-nightly.20261207.3) are fixed in the web app. The host items (5: background model stuck on a turned-off `codex`, 6: English wait lines in a Korean UI) follow in a separate host PR.

1. **Bot answers no longer fold behind Show more.** Settings > Appearance has a new device setting, **Fold long bot answers**, which is off by default, so a long answer shows in full. Turning it on restores the earlier fold (Show more / Show less, find still opens a folded answer).
2. **The bot chat gets wider.** Bot bubbles now follow the existing Appearance > Reading width setting: Wide allows `min(88%, 60rem)` and Full allows 88%. Before, they were capped at 38rem (608px) whatever the setting. An answer holding a table or a code block takes the chat's full width at every setting, so columns and code lines no longer wrap inside a 608px bubble.
3. **The right panel resizes.** The docked bot panel (inspector or a worker's thread) resizes by its left edge, like GOAT 1's bot task pane (`GoatBotTaskPane.tsx` used `useResizableWidth`, 320-900px). It supports dragging, arrow keys (Shift for bigger steps), Home and End, and Enter or double-click to reset to 320px. The chat is never squeezed below 480px, and the width is kept on this device. The overlay sheet, the split thread pane and the turn diff keep their own sizing.
4. **The bottom of the bot delete screen is no longer cut off.** `SettingsPageShell` (and the legacy `BotSettings` page) stretched its column to the window's height, so a page taller than the window lost its 48px bottom padding. The Lifecycle card, with the delete confirmation and its buttons, sat right on the window's edge. The column is top-aligned now. Korean text on Settings pages also stops breaking in the middle of words ("않 / 고", "메 / 모리") by keeping words whole (`word-break: keep-all`, still wrapping overlong words). The faint disabled red button in dark mode is #4234 and is not changed here.

Lane BC's bot chat rules (#4273: spacing, anchoring, no Steer chip, bubble colours) are unchanged. The new CSS rules only set bubble widths.

## Verification

Red-first screen test `apps/web/e2e/bot-ui-4245.spec.ts` runs on the fake host with Chromium. It adds two scenes: `bot-long-answer`, a Reviewer answer with a wide table and a code block, and `settings-bot-member`.
- On `origin/goat2` `6a58c05b5a`, all four item tests failed. The fold toggle was present, the table bubble was 608px (expected > 700), there was no resize separator, and the gap under the Lifecycle card was 0px (expected >= 40).
- On this branch: `npx playwright test e2e/bot-ui-4245.spec.ts`: 6 passed (4 item tests plus light and dark screenshots).

Other commands and results:
- `pnpm --filter @goat2/web exec vitest run --project unit`: 772 files, 5,270 passed, 1 skipped. Three fold tests (BotGrokUx, BotChatCleanView, BotChatUxChips) now turn the setting on first.
- `pnpm -r typecheck`: exit 0.
- `pnpm check:ratchets`: exit 0. One new non-null assertion was removed before committing.
- `python3 scripts/v1-lift.py --check`: 1455 lifted, 0 problems.
- `node scripts/check-discipline.ts`: 0 findings.
- `python3 scripts/check-layers.py --manifests`: ok.

NOT RUN: the full Playwright e2e suite (only `bot-ui-4245.spec.ts`), the packaged macOS app, the Windows cross-check.

Screenshots (Korean UI, 1440x900, fake host):

Bot chat with a long table-and-code answer (items 1 and 2). Before: folded behind 더 보기, table squeezed into a 608px bubble. After: shown in full at the chat's width.

| | Before | After |
|---|---|---|
| Light | ![before-bot-light.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-before-bot-light.png) | ![after-bot-light.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-bot-light.png) |
| Dark | ![before-bot-dark.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-before-bot-dark.png) | ![after-bot-dark.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-bot-dark.png) |

Bot panel widened with the keyboard (item 3):

| Light | Dark |
|---|---|
| ![after-panel-wide-light.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-panel-wide-light.png) | ![after-panel-wide-dark.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-panel-wide-dark.png) |

Settings > Bots delete confirmation, scrolled to the end (item 4). Before: the card sits on the window edge and Korean breaks mid-word. After: 48px of room, words kept whole.

| | Before | After |
|---|---|---|
| Light | ![before-delete-light.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-before-delete-light.png) | ![after-delete-light.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-delete-light.png) |
| Dark | ![before-delete-dark.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-before-delete-dark.png) | ![after-delete-dark.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-delete-dark.png) |

Settings > Appearance, new switch 긴 봇 답변 접기 (Fold long bot answers):

| Light | Dark |
|---|---|
| ![after-appearance-light.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-appearance-light.png) | ![after-appearance-dark.png](https://raw.githubusercontent.com/goat-si/goat/b5b289aaee0a04bc9056c5969c8563bcb9536eea/pr/4245/24f52944f7c2-after-appearance-dark.png) |

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed (`docs/PROVENANCE.md` BotPanelDock row, devlog `2026-12-07-issue-4245-bot-ui.md`).
- [x] Security-sensitive changes: none.
- [x] Contributor attribution: not applicable.

Refs #4245

