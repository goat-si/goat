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

## B/C: result (`24ad395b84`)

- Red first: the new ratchet case (`apps/web/src/lib/ratchets.test.ts`) and the UsageSidebar assertion failed on the base
  code; `apps/web/src/threads/ThreadFrame.test.tsx` needs the new `bottomHint` (aria-description) and fails without it.
- Ratchet measured with the stricter rule: base `1 / 0` (UsageSidebar), after `0 / 0`. Ceiling unchanged at `0`.
- `spreadsLiteralTitle` lives in `scripts/lib/ratchet-source.ts` so `scripts/lib/ratchets.ts` stays under 1000 lines.
- `apps/web/e2e/native-title-tooltips.spec.ts`: hovers each control in Light and Dark, asserts no `title` attribute and a
  visible app tooltip, and saves the PR screenshots (4 passed).
- Gates: `pnpm -r typecheck` 0, targeted `@goat2/web` vitest 58 files / 343 passed, `pnpm check:i18n` 0,
  `pnpm check:ratchets` all PASS, `python3 scripts/v1-lift.py --check` 0, `node scripts/check-discipline.ts` 0 findings.
- Pre-existing, unrelated: `apps/web/src/ui-state/shellPolish.test.tsx` "wires fluid gutters ..." fails the same way on
  `3924c13dae` without this change.
- A-Gate on `codex / xai/grok-4.7 / xhigh` stopped with HTTP 402 (Grok Build balance exhausted); the gate reran on
  `codex / gpt-6.1-terra / xhigh` (the repository's default reviewer) over the plan and the diff together.

NOT RUN: cargo (web TS only), full Playwright suite (only the new spec), the cross-platform full CI.

## Gate review (Terra xhigh): PASS, no P0/P1

- P2 fixed: `spreadsLiteralTitle` now follows only the paths that end up in the spread object (parentheses, `as`,
  `?:`, `&& || ??`, nested spreads); a `{ title }` inside a callback or a nested value no longer counts. Negative and
  nested-spread cases added to `apps/web/src/lib/ratchets.test.ts`.
- P2 noted: a named object (`const p = { title }; <div {...p} />`) or a structurally typed value is still out of reach
  of the ratchet; the 0 count covers literal attributes and literal spreads, and dropping `title` from `P.El` covers
  fresh object literals typed as `El`.
- P3 fixed: `ThreadFrame.test.tsx` checks focus, Enter and click still reach the wrapped toggles.
- GOAT 1 parity gaps noted for later (not added by this slice): v1 `PanelLayoutControls.tsx` shows the right panel
  shortcut in its tooltip and places it below the control.
