# Ring-only context usage in the composer

On `ef4f6cc278d0`, the button in `apps/web/src/threads/ContextUsageRing.tsx:225` grew to fit a percentage.
The revised 25% and 96% cases in `ContextUsageRing.test.tsx` both failed with width `auto` on that implementation.
GOAT 1 used an icon trigger with a spoken percentage at `916b5ccc1b2:apps/web/src/components/chat/ContextWindowMeter.tsx:53-69`.

`67438e2553c7` restores a centered 24×24 button and removes the two obsolete narrow-width overrides from
`apps/web/src/composer/V1ThreadComposer.tsx`. The SVG, accessible name and popover are unchanged.
A search of Web and Mobile found only negative test assertions for the retired percentage selector.

## Verification

- `pnpm --filter @goat2/web test ContextUsageRing.test.tsx V1ThreadComposer.test.tsx` passed 47 tests.
- `pnpm --filter @goat2/web test:browser ContextUsageRing.browser.test.tsx ComposerNarrowLayout.browser.test.tsx ComposerPrimaryActionPolish.browser.test.tsx LaneDReview.browser.test.tsx` passed 7 tests.
- A temporary Chromium fixture based on `ComposerPrimaryActionPolish.browser.test.tsx` measured a 24×24 button and a centered 14×14 SVG at 360, 480, 560, 561 and 760px in Light and Dark. Hover, focus and click showed the 23% details. Escape closed the popover.
- Web typecheck, oxlint, ratchets and `node scripts/check-discipline.ts origin/goat2 HEAD` passed.
