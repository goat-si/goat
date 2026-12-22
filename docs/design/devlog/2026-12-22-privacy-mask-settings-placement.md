# Devlog: Privacy mask moves from the rail to Settings

- **Date**: 2026-12-22
- **Branch**: `feat/web-move-privacy-mask-toggle-to-settings`
- **Base**: `origin/goat2` (`8f169bb2952`)
- **Work class**: C2 (web UI, no contract or host change)

## Summary

The owner pointed at the eye button at the bottom of the workspace rail and asked for it to live in Settings only. The
screen-share privacy mask is off for almost everyone almost all the time, so a permanent button spends rail space on a
default state (`PHIL-02`, Default Is Silent). The button goes away while the mask is off, the setting gets its own
"Screen sharing" section in Settings › General, and a small indicator appears in the rail only while the mask is on.

## What exists today

| Entry point | Where | Finding |
|---|---|---|
| Rail footer eye button | `apps/web/src/app/Workspace.tsx`, `apps/web/src/privacy/PrivacyMaskQuickToggle.tsx` | Always visible, on and off |
| Settings row | `apps/web/src/settings/general/GeneralDisplayReadingSection.tsx` | Third of four rows under "Reading & accessibility", after math rendering and screen reader announcements |
| Settings search | `apps/web/src/settings/settingsSearchCatalog.ts`, `apps/web/src/components/settings/settingsSearch.ts` | Both reach `#privacy-mask` |
| Command Palette | `apps/web/src/privacy/privacyMaskPaletteItem.tsx` | "Toggle privacy mask" works both ways |
| Keyboard shortcut | none | No keybinding command exists for the mask |
| Store | `apps/web/src/privacy/privacyMaskStore.ts` | Saved in `localStorage` and synced across tabs, so the mask stays on after a restart |

## Decisions

1. **Off shows nothing in the rail.** The rail footer renders no privacy control and reserves no space for one.
2. **On shows one indicator that opens the setting.** The mask survives a restart and blacks out text across the app.
   With no visible sign, a person could meet blacked-out paths and not know why. `PrivacyMaskIndicator` renders nothing
   while the mask is off, as `RailHostPressureWarning` beside it does for a healthy machine. While on, it shows the
   crossed-out eye and opens Settings at the privacy mask row. It does not turn the mask off by itself: a stray click
   could reveal text in the middle of a screen share.
3. **Own section in Settings › General.** A new "Screen sharing" section sits directly before "Reading & accessibility".
   The row keeps the id `privacy-mask`, so deep links and both search catalogs keep working.
4. **An example line gives immediate feedback.** The row shows a made-up email, home path and IP address as plain text. The
   real mask covers them the moment the switch turns on, with no second masking code path.
5. **Accurate copy.** The mask covers DOM text, including the contenteditable message box. Terminals (canvas), images,
   web previews and form fields stay visible, and the description says so.
6. **No new shortcut.** None exists today, and a new default binding is outside the request. The row names the Command
   Palette for other screens. Inside Settings the same key focuses the settings search, so the hint does not claim the
   palette opens there.
7. **Browsers without `CSS.highlights`.** Nothing can be masked there, so the switch is disabled with a reason, and the
   indicator and the palette action stay away. Before, all three claimed the mask was on.

## File map

| File | Change |
|---|---|
| `apps/web/src/privacy/PrivacyMaskQuickToggle.tsx` | Replaced by `PrivacyMaskIndicator.tsx` |
| `apps/web/src/app/Workspace.tsx` | Mounts the indicator in the rail footer |
| `apps/web/src/settings/general/GeneralScreenSharingSection.tsx` | New section with the row |
| `apps/web/src/settings/general/GeneralDisplayReadingSection.tsx` | Row removed |
| `apps/web/src/settings/GeneralSettingsPage.tsx` | Mounts the section |
| `apps/web/src/settings/settingsSearch.ts`, `settingsSearchCatalog.ts`, `apps/web/src/components/settings/settingsSearch.ts` | Section anchor, section name, search terms |
| `apps/web/src/i18n/translations/*/settings.general.json` | New section, example and hint keys, revised copy, four unused keys removed (9 locales) |
| Tests in `apps/web/src/privacy` and `apps/web/src/settings` | See below |

## Acceptance and how each path is triggered

| Behaviour | Trigger | Proof |
|---|---|---|
| Rail is empty while off | Render the indicator with the mask off | Browser test finds no button |
| Indicator appears and opens the setting | Turn the mask on through the store, then click | Browser test checks the button, the callback, that the mask stays on, and removal |
| Unsupported browser | Render the section in jsdom, which has no `CSS.highlights` | Unit test checks the disabled switch and the reason |
| Settings switch masks at once | Click the switch in Settings | Browser test finds highlight ranges inside the example line |
| Row left Reading & accessibility | Render General | Unit test checks the owning section |
| Search and deep link | Query "screen share" and "화면 공유" | Unit test checks entry, section and target |
| Palette toggles both ways | Run the palette item twice | Unit test checks store and description |

Checks: `pnpm --filter @goat2/web typecheck`, focused Vitest unit and browser projects, `pnpm check:i18n`,
`pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`, and a real browser pass in Light and Dark.

## Reviews

- **Plan audit** (`anthropic/claude-sonnet-5-6`, high): GO-WITH-FIXES. One P1, the planned copy said input fields were
  the only gap and missed that the message box is masked while terminals, images and web previews are not. Five P2: the
  indicator should open the setting, example strings must match the scanner, unsupported browsers, the i18n gate, and the
  test setup. All were taken in before the build. `gpt-6.1-terra` was tried first and stopped at a capacity error.
- **Diff review** (same reviewer, on `f08a24525ec`): GO-WITH-FIXES, no P0 or P1. Taken in: clearer message box wording
  in Korean, German and French, no reset arrow on unsupported browsers, a test with the mask saved as on where the
  browser cannot hide text, and `apps/web/e2e/privacy-mask.spec.ts` for the rail link in the real workspace.

## Verification

- `pnpm --filter @goat2/web typecheck`: exit 0
- `vitest run --project unit src/privacy src/settings src/components/settings src/palette src/app`: 169 files, 1177 passed
- `vitest run --project browser src/privacy/PrivacyMask.browser.test.tsx`: 3 passed (Chromium build 1255)
- `playwright test e2e/privacy-mask.spec.ts`: 1 passed. It fails when the `#privacy-mask` link is removed.
- The unsupported browser test fails when the switch ignores missing browser support.
- `pnpm check:i18n`: 9 languages, 0 missing keys, 0 problems
- `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`, oxlint on the changed files: exit 0
- `pnpm --filter @goat2/web check:entry-bundle`: passed on `f08a24525ec`
- Looked at in the demo app at 1280 x 860, Light and Dark, English and Korean, mask on and off.
- `node apps/web/scripts/check-web-flat.mjs`: exit 1 for `hover:bg-muted/80` in `ComposerSecretChipStrip.tsx`. The base
  commit has the same class there, and this change does not touch that file.

NOT RUN: full web test suite, the other e2e specs, the packaged desktop app, Windows and Linux, Safari and Firefox.
NOT RUN: Chromium 1259, the build the repository pins. Build 1255 was installed on the machine.
