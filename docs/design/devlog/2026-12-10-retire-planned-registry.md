# 2026-12-10 Retire the planned registry (Part 3 close)

Lane P3-Close-2. Base `a063a02e24` (origin/goat2). Branch `goat2_p3-close-2-retire-planned-registry`.

## Outcome

`apps/web/src/planned/` (`registry.ts`, `Planned.tsx`, their tests) is gone; GOAT 2 draws no "not built yet" shell.
The last three entries ([audit](2026-12-10-planned-registry-audit.md)) now behave like this:

| Former id | Now |
|---|---|
| `activity` | Removed from the rail destinations (`app/rail.tsx`, `v1/seam/goat2/sidebar/railPrefs.ts`, `surfaces.types.ts`, `railPrefsEntry.types.ts`), so neither the rail nor the More popover offers a dead button. v1's lifted `destinationRail.logic.ts` never knew the id; a saved order naming it is dropped by `orderGoat2RailDestinations`. The board part `RailActivity` went with it (`scripts/paper-parts.py`, overlay entry, segment 15 removed and later segments renumbered; `--check-split` and `--check-overlay` pass). Part 10 adds the destination with the real feed. |
| `files-office`, `files-archive` | `OfficeFilePreview.tsx` and `BinaryFilePreview.tsx` render `v1/seam/components/files/NoFilePreview.tsx`: v1 `AttachmentFilePreview.tsx`'s unknown-format fallback ("No preview for this file", "Save it to open in an app that supports {extension} files."), localized as `files.noPreview.*` in all 9 catalogs. The panel's Save button stays. Viewer lifts are Part 11. |

Also: `hiddenProps` moved to `apps/web/src/ui-state/hiddenControl.ts`; `planned.json` (9 locales) and the now unused
`nav.activity` key removed; dead `[data-planned]` rules removed from `app.css`; the
`orphan:...planned/registry.ts#plannedTooltip` baseline item removed (`ts-orphan-exports-and-stubs` ceiling 301 to 300).
The non-registry guards of `registry.test.ts` moved to `apps/web/src/ui-state/noPlannedShells.test.ts`, which also
fails if `planned/` or a planned shell returns. The badge contrast browser test became
`NoFilePreview.browser.test.tsx` (same 4.5:1 and 12px floors, on the new hint line).
`docs/structure/60_planned.md`, `00_map.md`, `README.md` and `docs/PROVENANCE.md` updated.

## Verification

- `pnpm -r typecheck` (NODE_OPTIONS=--max-old-space-size=6144): exit 0.
- `pnpm check:ratchets`: exit 0 (react-effect-hooks 141/141, manual-memo-hooks 37/37, use-render-phase-calls 35/35,
  v1-seam-pkg-v1-imports 201/201, react-compiler-bailouts 0/0, unwired-stub-placeholders 35/35,
  ts-orphan-exports-and-stubs 298/300).
- `pnpm check:i18n`: 8827 keys, 0 missing, 0 problems. `python3 scripts/v1-lift.py --check`: 0 problems.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Targeted vitest (unit + unit-compiled): noPlannedShells, rail, shellPolish, MachinesSettingsPage, devDesignCompliance,
  narrowEntries, NewBot, BotOverviewTasks: 95 passed.
- Full `apps/web` `pnpm test` (unit + unit-compiled) on `7be80a173e`: 990 files passed, 7008 tests passed, 1 failed:
  `src/v1/seam/goat2/notificationSettings.test.tsx` "shows dock badge only for desktop-notification modes ...", which
  fails the same way on base `a063a02e24` (pre-existing, unrelated).
- `vitest --project browser NoFilePreview.browser.test.tsx`: 4 passed (light and dark, archive and office).
- `python3 scripts/paper-parts.py --check-split` and `--check-overlay` on `apps/web/src/paper/parts.tsx`: pass.

## Review

Codex gpt-6.1-terra xhigh, round 1 on `7be80a173e`: no P0/P1. One P3 (no test for saved prefs naming `activity`)
fixed forward: `shellPolish.test.tsx` now resolves, moves and toggles prefs saved with `activity` in order, shown and
hidden, and checks `isGoat2RailCustomized`.
