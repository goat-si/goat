# Theme signal tokens

Base: `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`.

Dark and high-contrast selectors inherited light danger text, status and focus values. `apps/web/src/app.css` now derives theme-aware values from existing semantic colors; the light status values are also adjusted for text contrast.

`apps/web/src/appCssTokens.test.ts` failed on all three selectors before the change and passed all three after it. A browser probe checked the seven tokens against canvas and popover surfaces in light, dark and both high-contrast modes; all text ratios were at least 4.5:1 and focus ratios at least 3:1.

NOT RUN: visual proof on an affected error or status state; the Fleet demo view did not show the affected states clearly.

`pnpm run check:ratchets` exited 0; `node scripts/check-discipline.ts origin/goat2 HEAD` reported `discipline: 0 finding(s)` before this log update. No strings changed; the i18n gate was not required.
