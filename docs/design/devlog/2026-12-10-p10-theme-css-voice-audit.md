# 2026-12-10 · Part 10 app fundamentals: voice capture audit and theme CSS on screen

Lane `goat2_p10_theme_css`, base `origin/goat2` @ `d0ae3f4e67`. GOAT 1 reference `916b5ccc1b2`.

## Audit

| Area | State on `origin/goat2` | Verdict |
|---|---|---|
| AudioWorklet capture (`apps/web/src/voice/pcmCaptureWorklet.ts`, `voiceCapture.ts`) | landed in `a04941caa3`: 2048-sample mono slices, flush on stop, cold-microphone zero skip, 4 s no-input stop, 5 min cap | no defect found |
| Live streaming (`speechStream.ts`, `streamingPcmEncoder.ts`) | 16 kHz PCM16 one-second frames to `/ws/speech` with a ticket, 15 pending frames, failure falls back to whole-recording transcription | no defect found |
| Model dialog and consent | landed in `f2ff0d0e89` | no change |
| Theme CSS (`appearance.theme_set` environment theme, host-stored custom themes) | host sanitizes and stores `css`; the web dropped it in `recordToImportedTheme`/`importedThemeToRecord` (`apps/web/src/v1/seam/goat2/appearanceHostSync.ts`) and never applied it | **gap, fixed here** |

GOAT 1 applied a theme's CSS through `apps/web/src/themeCss.ts` and the strict `packages/shared/src/themeCssSanitizer.ts`
(color properties on the listed `data-slot` selectors, scoped under `[data-goat-theme-root]`), and showed
`themeCssRejection.tsx` when it refused (`hooks/useTheme.ts:384-428`).

## Change

- `ImportedThemePalette.css` carries a host record's CSS both ways, in the local cache and in `themeKey`, so a CSS-only
  update is seen and a save of the theme list keeps it.
- `apps/web/src/v1/seam/goat2/themeCss.ts`: GOAT 1 `applyThemeCss` (lazy-loads the lifted sanitizer and `css-tree`),
  sets `data-goat-theme-root` on `<html>` so portaled popups match, skips repeat syncs of the same CSS, records refusals.
- `applyThemePaletteToDom` shows the active custom or environment palette's CSS only while its colors apply.
- `ThemeCssRejectionNotice` in `V1AppRootOverlay`: GOAT 2 wording, because GOAT 2 keeps the palette colors (GOAT 1
  reverted the theme) and has no background setting. Two keys in 9 locales.
- `css-tree` 3.2.1 added to `apps/web`: the v1 alias plugin resolves `packages/v1` npm imports from `apps/web`.

Not carried: CSS inside an imported GOAT 1 theme file still drops on import, because the host refuses a whole
`update_appearance` save whose CSS fails its sanitizer. Carrying it needs GOAT 1's save-time check
(`validateThemeCssForSave.ts`).

## Verification

- Red first: `apps/web/src/v1/seam/goat2/themeCss.browser.test.tsx` failed 4/4 on the original sources and passes 4/4;
  removing only the save-side `css` line fails the round-trip assertion.
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` (react-compiler-bailouts 0/0),
  `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.
- Appearance unit tests (13 files, 67 tests): pass.

NOT RUN: full `apps/web` unit and browser suites, desktop packaged-app run.

## Review

Codex `gpt-6.1-terra` xhigh at `308b02cc3e`: APPROVE, no P0/P1. P2 fixed forward in `1480deca4c`: a custom or
environment theme reusing a built-in id (`ocean`) no longer applies its CSS under the built-in colors (red-first test
added). Kept as a GOAT 2 difference: on refusal GOAT 1 restores the last valid theme (`hooks/useTheme.ts:384-420`); GOAT 2
keeps the palette colors and says so in the notice.
