# 2026-12-10 · Theme CSS in imported theme files

Branch `goat2_theme-import-css`, base `origin/goat2` @ `2ded46dda8`. Follow-up to #4961. GOAT 1 reference `916b5ccc1b2`.

## Audit

| Path | State on base | Verdict |
|---|---|---|
| GOAT 1 theme file import (`apps/web/src/v1/seam/goat2/themeFileImport.ts` `importedThemeFromDefinition`) | `parseThemeFile` keeps `css`, the conversion to a GOAT 2 palette dropped it | **gap, fixed** |
| GOAT 2 role JSON import (`appearanceThemeImport.ts` `readThemeSource`) | `css` ignored | **gap, fixed** |
| Import-time CSS check | none; GOAT 1 refuses a file whose CSS fails `sanitizeThemeCss` (`ThemeImportDialog.tsx:44-47`, `286-296`) and asks the host (`validateThemeCssForSave.ts`) | **gap, fixed** |
| Host save of imported CSS | the host sanitizer (`crates/goat2-host-kit/src/appearance_sanitizer`) also refuses low-contrast rules the client sanitizer accepts (probe: `background-color:#ffffff;color:#fefefe` -> `NEEDS_CONTRAST_LOW`) and then refuses the whole `update_appearance` save; `persistPatchToHost` swallows the refusal | **gap, fixed** |
| Built-in palette ids | imported ids are always `custom-`; GOAT 1 files with reserved ids are refused; `resolvePaletteCss` keeps built-in precedence | no change |

## Change

- Imported themes keep `css`; non-string or oversized `css` in role JSON refuses the file.
- `importThemeJson` / `importThemeFiles` run the lifted strict `[data-goat-theme-root]` data-slot sanitizer (lazy, as on
  apply) before a theme is accepted; refusals map to `css_invalid` / `css_resource` (a sanitizer chunk that fails to load
  refuses too). Batch files are checked before Light/Dark pairing so a refusal names the file.
- `addImportedCustomThemeThroughHost`: each theme with CSS joins the list at once (unselected), so any other change made
  while the host answers saves a list that includes it; if the host refuses, only that theme leaves the list as it is by
  then (a theme it replaced comes back) and the corrected list is saved. Checked one theme at a time, so one refusal in a
  batch keeps the rest; the kept themes are then selected as before, unless the person chose another palette while the
  host answered (they are then added unselected) or removed the theme meanwhile (it stays removed). Without a synced host
  a theme with CSS is refused with a connect message. CSS-free themes save as before.
- `ThemeImportRow`: request id taken at selection or paste and dropped on unmount (review P2), so a slower earlier read
  never replaces a newer import.
- Four messages in 9 locales: `settings.appearance.import.errorCss{Invalid,Resource,HostRefused,Offline}`.
- `FakeHost.refuseAppearanceUpdates` answers like the host's refused save, for tests.

## Verification

- Red first, each in its own commit before the fix: `themeImportCss.browser.test.tsx` failed 4/4 on the base (CSS not
  painted, unsafe CSS accepted); the stale-read test, the host-refused / no-host tests (2/2), the concurrent-change /
  batch-refusal tests (2/2) and the chosen-palette / removed-theme tests (2/2) each failed against the sources before
  their fix. `themeFileImport.test.ts` (8) is new API coverage.
- Now: browser `themeImportCss` + `themeCss` 16/16; unit `src/v1/seam/goat2/` + `src/host/` 3298/3298;
  `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` (react-compiler-bailouts 0/0),
  `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`: pass.

NOT RUN: full `apps/web` unit and browser suites, packaged desktop app, a live host round trip (the host refusal is
exercised through FakeHost and a host-kit sanitizer probe).

## Review

Codex `gpt-6.1-terra` xhigh at `5ed68a4221`: APPROVE, no P0/P1. P2 (request id taken after the file read; no unmount
guard) fixed forward with a red-first test. Round on `7d1970fd89` (host-confirmed save): BLOCK, P1 a full-list snapshot
taken before the awaited host save lost changes made meanwhile, P2 one refusal failed a whole batch; both fixed in
`f61a573b2e` with red-first tests. Round 2 on `f61a573b2e`: BLOCK, P1 an accepted reply still selected (or re-added) the
theme after the person chose another palette or removed it while the host answered; fixed with red-first tests in the
next commit. Repo review rules allow two rounds, so that fix has no third review round.

Kept as GOAT 2 differences: on an id conflict GOAT 1 asks to update or keep a renamed copy
(`ThemeImportDialog.tsx:381-405`); GOAT 2 replaces, as before this change.
