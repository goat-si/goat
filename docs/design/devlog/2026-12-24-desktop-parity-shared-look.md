# Shared look after the final audit of the desktop parity work

Follow-up to #7249, lane S. Base: 66c4f93c040 on feat/desktop-parity-finish. Owner decision, 2026-12-24: fix every point of the final audit.

## What changed

| Point | Change |
|---|---|
| Danger buttons | New tokens `--danger-fill`, `--danger-fill-hover` and `--fg-on-danger`. A palette or an imported theme picks the label that reads on its red (`appearancePaletteScope.ts`). |
| Chosen row | In light `--raised-row-selected` is the grey of every other chosen row. In dark it stays a tint of the ink. A theme whose grey is its card's own colour keeps the tint. The chosen pull request has no border. |
| Rail counts | 12px, one shape with the update count (`shell/railFooter.ts`), `99+` above 99. The text size ratchet no longer excuses `paper/parts/2R-1.tsx`. |
| Pin on a bot row | While Pin shows, the second line ends 6px before it in every language. The name and the needs-you mark keep their place. |
| Status banners | `[data-composer-lane]` gives every banner and line above the composer the width of the attached banners. Corners use `--radius-composer`. |
| Quiet text | Text no longer thins the muted ink. It uses `--secondary-label`, which reads at 4.5:1 on every surface. Icons keep the thinned ink. |

## Guards

- `apps/web/src/lib/recessedPrecisionTokens.test.ts` covers danger buttons, chosen rows and quiet text in every palette and in imported themes.
- `apps/web/src/appearance/darkBrightness.browser.test.ts` covers danger buttons and removed-line counts at every dark brightness.
- `apps/web/src/shell/railCounts.browser.test.tsx`, `BotSidebarSignals.browser.test.tsx` and `ComposerStatusBanners.browser.test.tsx` measure the real layout.
