# GOAT Bot right panel: resize, document and artifact links (web)

Base: `fb8783cac0773671b07170190d73156f72151cd7` (`origin/goat2`).

Owner report 2026-12-12 on the web: the GOAT Bot right sidebar could not be resized, document links in bot messages did not open, and artifact links never appeared in the bot chat.

Causes, reproduced in the demo host at 1440x900:

- **Resize.** The inspector dock (`BotPanelDock`) already resized. A document opened from the chat swaps in the bot thread's own panel (`V1ThreadRightPanel`), mounted with `container={null}`. Its width cap then came from its own parent, which is as wide as the panel, so the cap equalled the 320 px minimum and a 200 px drag left it at 319 px. The handle also had no label, keyboard or double-click.
- **Document links.** In the bot timeline, folder, file, `file://` and `#L` line links open the bot thread's panel (since 2026-12-11), also for a bot on another machine. The chat's fallback transcript (before the thread view loads) drew bot answers without their thread or folder, so a link there had no panel to open in.
- **Artifact links.** The bot chat's row filter (`apps/web/src/bot-home/botChatRows.ts`) dropped the `artifact-cards` row the timeline derives from a turn's artifact calls, and the bot layout swapped the thread panel in only for file and Files tabs (`botPanelFileOpens.ts`), not for an artifact tab.

Change:

- `Workspace.tsx` passes the row the bot chat shares with its panel (`SplitThreadLayout` `rowRef`) as the thread panel's `container`, with `siblingMinWidth` 480 so the bot chat keeps its R13 minimum (`usePreviewPanelInlineSize`, `V1ThreadRightPanel`).
- `useResizableWidth` / `RightPanelResizeHandle`: a labeled, focusable separator with its width and bounds; arrow keys step 16 px (Shift 64), Home / End go to the bounds, Enter and double-click reset to the default. The width stays per device (`goat:preview-panel-width`). This is the thread view's handle too.
- `botChatRows.ts` keeps `artifact-cards`; `botPanelFileOpens.ts` also swaps the panel in for an artifact tab.
- `BotChat.tsx` fallback transcript passes the thread (machine-keyed) and folder to `V1BotMarkdown`.
- Demo host: scene `bot-file-links` adds a `file://` line link and a study guide the bot saved as an artifact; `bot-file-links-remote` runs the same bot on another machine.
- i18n: `rightPanel.resize` in nine languages.

Verification:

- RED on the base (fixed sources reverted, tests and scenes kept): 4 of 12 unit tests failed (`botChatRows`, `botPanelFileOpens`, `RightPanelResizeHandle`), 5 of 5 `e2e/bot-panel-links.spec.ts` failed (no labeled handle; no artifact chip).
- GREEN: those unit files 12/12; `e2e/bot-panel-links.spec.ts` (light and dark: drag, 480 px chat bound, 320 px minimum, keyboard, reload keeps the width, double-click reset, `file://` line link, artifact chip opens the viewer; remote bot), `e2e/bot-file-links.spec.ts` and `e2e/bot-ui-4245.spec.ts`: 13 passed. Related unit 78/78, browser 35/35 and `V1ThreadRightPanel.browser` 16/16.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm check:i18n` (0 problems), `node scripts/check-discipline.ts origin/goat2 HEAD`.

NOT RUN: a live remote machine (the demo host's remote files answer "update GOAT 2", so the remote case checks that the panel opens, not the file's content); desktop (Electron) app.
