# 2026-12-09 Bot answer fold on by default (desktop/web)

## Decision
Owner 2026-12-09: Settings > Appearance > "Fold long bot answers" is on by default on desktop/web, matching mobile
(`GoatBotCollapsibleBubble`). This reverses the default-off choice in [2026-12-07-issue-4245-bot-ui.md](./2026-12-07-issue-4245-bot-ui.md).

## Change (base `fa78adffd9`)
- `apps/web/src/ui-state/botAnswerFold.ts`: an unset key or unavailable storage reads as on; off is stored as `"0"`,
  on as `"1"`; the server snapshot is on. A device that had turned folding on keeps `"1"`; one that never chose (or
  turned it off under the old code, which removed the key) now folds.
- Settings copy in all 9 locales describes On and Off without naming a default, so it is unchanged.

## Proofs
- Red-first: `apps/web/src/ui-state/botAnswerFold.test.ts` (new), the new toggle-off case in
  `apps/web/src/bot-home/BotChatCleanView.test.tsx`, and the fold suites in `BotGrokUx.test.tsx` /
  `BotChatUxChips.test.tsx` (no longer set the flag) failed 9 of 34 on the base; all pass after.
- `apps/web/e2e/bot-ui-4245.spec.ts` first test (default folded, Settings switch on, off shows the answer whole) failed on
  the base and passes after; the spec passes 6/6.

