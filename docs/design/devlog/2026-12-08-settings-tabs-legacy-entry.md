# Settings tabs stuck after a legacy entry path (2026-12-08)

Lane: FIX-SETTINGS-TABS-LOCK, branch `goat2_fix_settings_tabs_lock`, base `6cc02e8920`.

## Problem

The rail Memory button and the Bot Inspector open Settings at the legacy path `/settings/memory`
(`apps/web/src/App.tsx`). `resolveSettingsRoute` maps every legacy tab path (`/settings/memory`,
`/settings/storage`, `/settings/archived`, `/settings/notifications`, `/settings/keybindings`,
`/settings/voice`, `/settings/secrets`, `/settings/permissions`, `/settings/developer`,
`/settings/diagnostics`, `/settings/about`) to a fixed tab and ignores `?tab=` and the hash
(`apps/web/src/settings/SettingsMode.tsx`). The tab handlers in `SettingsRouteContent.tsx` changed only
`settingsSearch`, so `settingsPath` stayed legacy and the pinned tab won. The pages render
`tab ?? localTab`, so the router's pinned prop overrode the click: Storage and Archived threads only took focus.

## Fix

All four tabbed pages (General, Memory & Storage, Security & System, Fleet) now select a tab through
`selectSettingsTab`, which writes the canonical page path together with `?tab=` (scope preserved).
The resolver is unchanged, so a fresh legacy entry still opens its own tab and the existing redirect
expectations in `SettingsUnifiedIA.test.tsx` hold.

## Verification

- Red first: `src/settings/SettingsTabsLegacyEntry.test.tsx` (13 tests) failed 13/13 on the base; passes 13/13 with the fix.
- `pnpm --filter @goat2/web typecheck`: exit 0.
- `pnpm --filter @goat2/web exec vitest run --project unit src/settings/ src/ui-state/`: 73 files, 549 tests passed (before adding the new file).
- `pnpm check:ratchets`, `node scripts/check-discipline.ts` (0 findings), `python3 scripts/check-layers.py --manifests`: pass.

NOT RUN: packaged-app click-through and browser (Playwright) e2e.
