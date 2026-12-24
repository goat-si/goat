# Shared look after the final audit of the desktop parity work

Follow-up to #7249, lane S. Base: 66c4f93c040 on feat/desktop-parity-finish. Owner decision, 2026-12-24: fix every point of the final audit.

## What changed

| Point | Change |
|---|---|
| Danger buttons | New tokens `--danger-fill`, `--danger-fill-hover` and `--fg-on-danger`. A palette or an imported theme picks the label that reads on its red (`appearancePaletteScope.ts`). |
| Chosen row | In light `--raised-row-selected` is the grey of every other chosen row. In dark it stays a tint of the ink. A theme whose grey is its card's own colour keeps the tint. The chosen pull request has no border. |
| Rail counts | 12px, one shape with the update count (`shell/railFooter.ts`), `99+` above 99. The text size ratchet no longer excuses `paper/parts/2R-1.tsx`. |
| Pin on a bot row | While Pin shows, the second line ends 6px before it in every language. The name and the needs-you mark keep their place. |
| Status banners | `[data-composer-lane]` gives every banner and line above the composer the width of the attached banners. Corners use `--radius-card`: with the composer corner a banner of two lines looked like a capsule. |
| Quiet text | Text no longer thins the muted ink. It uses `--secondary-label`, which reads at 4.5:1 on every surface. Icons keep the thinned ink. |
| Diff toolbar | The base branch reads at every panel width. Tools that do not fit move, in order, into a menu at the end (`changes/diffToolbarLayout.ts`). |
| Toasts | They stand at the top left of the main column and cover neither the details card, the top bar nor the composer (`popup/toastPlacement.ts`). |
| Corners | Every fixed corner derives from the corner scale. With normal corners each value is the same as before. Avatars, dots, bars, app icons and phone frames stay fixed. |
| Group By Project | Its rows have the inset, the title size and the status ink of the usual list. |
| Scroll bars | The sidebar's resize handle stands beside the list, so its scroll bar can be dragged. A shown thumb has 3:1 on every surface and takes the system colour in forced colours. |
| Reduce motion | Motion started by script reads `lib/reducedMotion.ts`, which knows the system setting and the app's own switch. `settings/settingsLayout.tsx` belongs to the settings lane. |
| Panel animation speed | The setting was visible and did nothing for the docked right panel, on goat2 too. The row that holds the chat and the panel now sets `data-panel-animations`. The default stays off. |
| Loading bars | Bars on a card use `--goat2-surface-muted` everywhere, so in dark they are lighter than their card in Settings too. Bars on the Inbox sidebar use `--segment-track`, like the bars on the page floor. |
| First run | The speech bubble ends before the close button (`--welcome-close-room`). |
| Skills & MCP | The page scrolls to the window's edge; its top space is inside the scroll area. |
| Memory labels | Section labels are in sentence case. |
| Inbox while loading | No number until the host has answered. Its rows also stand while the Inbox's own code loads, where the sidebar was blank before (`inbox/InboxSidebarLoading.tsx`). |
| Delete dialog | A caller can name the confirming button (`confirmLabel`). Deleting a thread or a bot's task says "Delete". |
| Korean back button | "(으)로" is settled by the page's name (`i18n/koreanParticles.ts`). Other messages with both forms are unchanged. |

## Open for the owner

- "Sign in needed" has a red dot in the first run and a blue one in Providers. `DESIGN.md` says red, `providers/view.ts` uses blue on purpose since #4258. Both stay as they are until the owner decides.

## Guards

- `apps/web/src/lib/recessedPrecisionTokens.test.ts` covers danger buttons, chosen rows and quiet text in every palette and in imported themes.
- `apps/web/src/appearance/darkBrightness.browser.test.ts` covers danger buttons and removed-line counts at every dark brightness.
- `apps/web/src/shell/railCounts.browser.test.tsx`, `BotSidebarSignals.browser.test.tsx` and `ComposerStatusBanners.browser.test.tsx` measure the real layout.
- `apps/web/src/appearance/cornerSurfaces.browser.test.tsx` and `settings/settingsCorners.browser.test.tsx` compare sharp, normal and soft corners.
- `apps/web/src/appearance/scrollbarContrast.browser.test.tsx` measures scroll bar thumbs and placeholders at four brightness steps and in forced colours.
- `apps/web/src/sidebar/sidebarResizeScrollbar.browser.test.tsx` drags at the scroll bar and at the handle.
- `ConfirmDialogHost.browser.test.tsx`, `onboarding/welcomeShell.browser.test.tsx` and `inbox/inboxLoading.browser.test.tsx` in `apps/web/src` cover the delete button, the first run and the loading Inbox.
- `apps/web/src/panelAnimations.browser.test.tsx` checks the docked panel's motion for threads and bot chats.
