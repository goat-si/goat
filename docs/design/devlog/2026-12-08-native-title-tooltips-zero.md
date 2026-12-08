# Native title tooltips 49 -> 0

## Goal
No native HTML `title=` attribute in budgeted `apps/web` JSX: every hover hint uses the app Tooltip, and
`native-title-tooltips` is locked at 0 in `scripts/ratchets.json`.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `025fedd378`, 2026-12-08. Observed: the ratchet rule (`scripts/lib/ratchets.ts`, JSX
  intrinsic elements with a `title` attribute) found 49 budgeted sites in 31 files under `apps/web/src` (GOAT 2 code
  and `apps/web/src/v1/seam`). A 50th, `apps/web/src/v1/components/sidebar/SidebarThreadRow.tsx`, is a lifted v1 file
  outside the budget and keeps its reasoned `oxlint-disable`; it is untouched.
- None of the sites are in `useTimelineFollow.ts`, `MessagesTimeline.tsx` or `useDirectoryEntries.ts`.

## Decisions
- New seam component `apps/web/src/v1/seam/goat2/HintTooltip.tsx`: the app Tooltip (`components/ui/tooltip.tsx`) on one
  element through `TooltipTrigger render`. An empty label sets the Base UI root `disabled` and keeps the tree, so a
  trigger whose hint comes and goes (send button, effort chip) is never remounted. `describe` also sets a string label
  as `aria-description` where the old title carried information beyond the element's name (disabled reasons,
  descriptions, shortcuts); it is set only when present, so a trigger's own `aria-description` is never cleared.
- GOAT 2 files import it as `@v1/hint-tooltip` (types `hintTooltip.types.ts`; `apps/web/tsconfig.json` path,
  `apps/web/vite-plugin-v1.ts` resolveId, `seam/npm-aliases.json` -> generated `tsconfig.v1.paths.json`). Inferred and
  observed in unit tests: importing the `@v1/surfaces` barrel from `providers/ui.tsx`, `providers/ModelChip.tsx` and
  `planned/Planned.tsx`, which seam code imports, evaluated the barrel mid-cycle (`providersValueAtom` undefined), and
  tests that mock `@v1/surfaces` lacked the export.
- A locked model chip turns off its inner name/speed hints: Base UI suppresses a parent tooltip over an enabled nested
  trigger (Terra review P2).
- Only `native-title-tooltips` changed in `scripts/ratchets.json`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_hygiene_native_tooltips_zero` | hygiene lane | 49 sites, HintTooltip, ratchet 0 | see PR head (2026-12-08) |

## Verification Proofs
- `pnpm -C apps/web typecheck` (GOAT 2 and v1 tsconfigs) -> pass.
- `vitest run --project unit` on the touched areas (agents, bot-home, composer, onboarding, planned, providers,
  settings/memory, app, usage and the touched seam folders) -> 279 files, 1937 tests pass; after the review fixes,
  providers + agents -> 41 files, 330 tests pass.
- `node scripts/check-ratchets.ts` -> pass, `native-title-tooltips 0 / 0`, `manual-memo-hooks 169 / 169`.
- `python3 scripts/v1-lift.py --check` -> 0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `pnpm -C apps/web build` (chunk cycle guard) -> pass.
- Playwright (fake host): `sidebar-row-title.spec.ts` passes; a hover on the New bot button shows the app tooltip.
  `side-chat.spec.ts` and `composer-effort.spec.ts` fail the same 7 tests on `origin/goat2` `025fedd378` as on the
  branch (pre-existing, unrelated).
- Review: Codex `gpt-6.1-terra` xhigh, no P0/P1; the ModelChip nested-trigger and agent-row description P2s fixed.
- NOT RUN: Rust builds (TS-only lane), browser-project vitest, `lazy-production-audit`/`lazy-real-host-audit` e2e (need
  production or real host configs), full Playwright suite.

## Open Gaps
- P2: `threadReviewComments.tsx` and `RemainingView.tsx` describe a non-focusable chip or span, so keyboard users get the
  full text only by hover; a focusable target would need a design choice.
- P3: tests assert `aria-description` or the absence of `title`; only one e2e hover proves the visible tooltip.

