# 2026-12-10 Native title tooltips that bypass the ratchet

Base: `origin/goat2` @ `3924c13dae`. Lane: Part 3 web UI polish (web TS only, no Rust builds).

## P: findings

`pnpm check:ratchets` reports `native-title-tooltips 0 / 0`. The rule (`scripts/lib/ratchets.ts`) counts only a literal
`title=` attribute on a lowercase JSX tag, so three native browser tooltips still reach the DOM:

| Where | Path | Text |
|---|---|---|
| `apps/web/src/usage/UsageSidebar.tsx` SidebarRow (Not set up row) | `{...(title === undefined ? {} : { title })}` on `<button>` | usage.sidebar.notSetUpTitle |
| `apps/web/src/threads/ThreadFrame.tsx` terminal drawer toggle | `<div {...bottom}>`, `bottom` built by ThreadMode `btn(..., { title })` | "Toggle terminal drawer (shortcut)" / "Terminal drawer is unavailable" |
| `apps/web/src/threads/ThreadFrame.tsx` right panel toggle | `<div {...panel}>`, same | "Toggle right panel" |

Dead `title` values that never render (`railTrigger` strips them): `apps/web/src/app/rail.tsx` inbox, usage, routines,
fleet; `apps/web/src/planned/Planned.tsx` `plannedProps`. `P.El` (`apps/web/src/paper/parts.tsx`) declares
`title?: string`, which is what lets these objects carry a native title into a spread.

## Plan

1. `P.El`: drop `title`, so TypeScript rejects a title in any spread props object.
2. ThreadFrame: new optional `bottomHint` / `panelHint`; each toggle div is wrapped in `HintTooltip` (`@v1/hint-tooltip`).
   ThreadMode passes the old title text as the hint (terminal hint with `describe` so the unavailable reason stays
   announced); the right panel label uses the existing `nav.toggleRightPanel` key.
3. UsageSidebar SidebarRow: wrap the button in `HintTooltip label={title} describe` (text stays reachable for screen readers
   through aria-description).
4. rail.tsx: remove dead titles; meta gets optional `tooltip`; Workspace's RailDestinationTooltip uses
   `meta.tooltip ?? meta.label` (usage keeps its shortcut hint, inbox shows its waiting count that was stripped before).
   `railTrigger` keeps no title logic. Planned.tsx drops `title` (aria-label unchanged).
5. Ratchet: also count a spread attribute on a lowercase JSX tag whose expression contains an object literal with a
   `title` key. Red first: a case in `apps/web/src/lib/ratchets.test.ts` fails before the rule change.
6. Ceiling stays `0`; with the stricter rule the measured count on base is 1 (UsageSidebar), after the change 0.

## Checks

`pnpm -r typecheck`, targeted `@goat2/web` vitest (UsageSidebar, rail, Planned, ratchets, RailDestinationTooltip,
ThreadFrame-related), `pnpm check:i18n`, `pnpm check:ratchets`, `v1-lift --check`, `check-discipline`, Light/Dark
Playwright screenshots of the three tooltips.
