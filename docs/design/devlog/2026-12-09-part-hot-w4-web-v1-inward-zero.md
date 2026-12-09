# PART HOT W4: `web-v1-inward-imports` 3 -> 0 (v1 stylesheet allow-list)

## Goal
Close the last three `web-v1-inward-imports` findings from [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §6 and §7 and
lower the ceiling in `scripts/ratchets.json` from 3 to 0. No product or test behavior change.

## Baseline & Audit Evidence
- Base `origin/goat2` `b3a2e624ee` (#4671). Observed with `measurePartHotW4`: the three findings were
  `bot-home/BotChatGrokRhythm.browser.test.tsx:10`, `bot-home/BotReadReceipt.browser.test.tsx:8` (both
  `../v1/index.css`, `../v1/seam/v1-entry.css`) and `shell/overlayScrollbars.browser.test.ts:4` (`../v1/index.css`):
  the stylesheets `main.tsx:5-6` loads, imported so the tests lay out like the app.

## Decisions
- The allow-list names import targets: `apps/web/src/v1/index.css` and `apps/web/src/v1/seam/v1-entry.css`
  (`WEB_V1_INWARD_ALLOWED_TARGETS` in `scripts/lib/ratchet-part-hot-w4.ts`). It replaces the `main.tsx` file
  allow-list, whose only path imports into `src/v1` are those two stylesheets, so one rule covers the app entry and the tests.
  Any other v1 file, CSS or not, still counts.
- No `@v1/styles` entry: it would need a resolver entry in `vite-plugin-v1.ts` and a CSS wrapper under `src/v1`
  (postcss scopes v1 CSS to `[data-v1]` by file path, `postcss.config.js`), and `overlayScrollbars.browser.test.ts`
  loads only `index.css`, so one combined entry would change what that test loads.
- `SeamImport` gains `target` (the resolved repository path); the unit test covers allowed and counted CSS targets.

## Verification Proofs
Observed on the branch head (see PR):
- `pnpm check:ratchets` -> `[PASS] web-v1-inward-imports 0 / 0`, exit 0.
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `vitest run --project browser` on the three browser tests -> 3 files, 20 tests passed.
- `node --test scripts/lib/ratchets.test.ts scripts/lib/ratchet-part-hot-w4.test.ts` -> 19 pass, 0 fail;
  `pnpm --filter @goat2/web test src/lib/ratchets.test.ts` -> 8 passed.

- `python3 docs/lanes/PART_HOT_W4_measure.py seam` (the design-time measure, raw imports with no allow-list) -> 7
  inward imports in 4 files: the five stylesheet imports of the three browser tests and `main.tsx:5-6`, nothing else.

NOT RUN: full web unit and browser suites.

