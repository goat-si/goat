# Message minimap visibility (#7645)

## Goal and audit

FEAT-7645 started from `origin/goat2` at `ebfcb0ba2d80caa34db1fedb7242155d744b4a15`. In the Web demo
`v1-minimap` I observed three marks with opacity 0 at rest. At that base,
`apps/web/src/lift-entry.css:321-332` hides even the wide rail. GOAT 1 at `916b5ccc1b2`,
`apps/web/src/components/chat/TimelineMinimap.tsx:130-143`, shows the rail in wide gutters from two messages.

## Plan and decisions

Use the existing per-device boolean storage in `apps/web/src/hooks/useLocalStorage.ts:187` in both the shared
Web/Desktop timeline and the Appearance interface section. Index the switch for Settings search and translate it in
all nine catalogs. Keep the default quiet, let the timeline own the resting opacity, and preserve the measured
gutter, hover, focus and selection behavior. The host patch in `packages/goat2-client/src/hostClient/settings.ts:24`
covers onboarding and model selection. No host or protocol change is needed.

## Verification

On the base plus the regression check, `pnpm --filter @goat2/web test src/appearanceSettings.test.tsx -t 'applies typography'`
failed at the missing switch (expected `aria-checked="false"`, received undefined). Check the full Appearance, search
and minimap suites, Web types, frontend, i18n, discipline and ratchets, then capture both themes in the running client.

## Implementation and results

After fetching the next train, `goat2_feat_7645` starts at `fdf5020d277546f37dc11bd88f3a2c9fbf56e843`.
Implementation `41cf441d8ac7c36661fdb2a9a73e515b880c6215` connects the switch at
`apps/web/src/AppearanceSettingsScreen.tsx:896` and the timeline at
`apps/web/src/components/chat/TimelineMinimap.tsx:46` to `apps/web/src/hooks/useAppearancePrefs.ts:53`.
The old opacity override in `lift-entry.css` is gone. A browser reporting no primary hover device still
matched `:hover`, so the rail uses that selector directly. Resting marks clip to the measured strip in
a narrow chat. Hover and keyboard focus let the preview extend over the chat.

Observed on the implementation commit:

- `node scripts/check-discipline.ts` reported zero findings. `node scripts/check-frontend.ts --changed origin/goat2`
  reported zero new violations. `node scripts/check-web-i18n.ts` found no missing keys or problems in nine languages.
- `pnpm --filter @goat2/web test` passed 49 tests across Appearance settings, both Settings search suites,
  bot answer folding, minimap items and Markdown marks.
- `pnpm --filter @goat2/web test:browser minimapAvailability minimapIdentity minimapScroll --no-file-parallelism`
  passed all four Chromium tests. `node apps/web/scripts/check-web-flat.mjs` passed and
  `node --test apps/web/scripts/check-web-flat.test.mjs` passed 11 tests.
- In the running Web renderer, three marks remained at opacity 1 without hover or focus after reload.
  Clicking the first and last marks moved the scroll position between 0 and 309 at 1440 × 540.

NOT RUN: packaged Electron and live host builds. This change is confined to the shared renderer.

## Narrow chat follow-up

An independent review of `d3e16704ce` flagged a possible inset mismatch. With a 20 px interface font and
a 390 px viewport I measured the clickable strip ending at x=64 while the message column began at x=61.
Using the existing geometry constant for both width and position brought the right edge to x=61.
In the working tree, `pnpm --filter @goat2/web test:browser minimapScroll --no-file-parallelism`
passed with checks for a hidden rail, keyboard reveal and the actual Appearance switch followed by a return
to chat. `pnpm --filter @goat2/web test src/appearanceSettings.test.tsx` passed all 16 tests.
