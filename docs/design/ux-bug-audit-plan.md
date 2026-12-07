# UX bug audit lane plan (goat2_ux_bug_audit)

Opened 2026-12-07. Base: `48779df28a` (goat2). Owner authority via coordinator brief of 2026-12-07.

## Goal

Find UX bugs a person sees in GOAT 2's web and desktop renderer (`apps/web`, the v1 seam under
`apps/web/src/v1/seam/goat2`, the `apps/desktop` renderer), record them in a severity-ordered ledger, and land
small UI-only fixes for the ones with a clear fix. Product decisions and non-UI causes stay ledger entries for the
coordinator. Out of scope: the Windows console work (lane W) and macOS TCC work (lane M).

## Method (cxc-dev-design Audit mode)

- Render real screens through the fake host (`/?fake=<scene>`, `apps/web/src/scenes.ts`) with the repo's Playwright
  1.65 chromium, in light and dark, at 1440, 1024 and 390 px, in English and Korean (`locale: ko-KR`, which the
  System-default language follows).
- Check every screen against `DESIGN.md` (tokens, FE-COLOR-RESTRAINT-01, ICON-SYSTEM-01, seams), the UX state
  contract (UX-STATE-01: empty, loading, error, onboarding), anti-slop and WCAG 2.2 AA (axe-core 4 injected per page,
  contrast, target size, focus, names).
- Screenshots stay in the scratch folder outside the repository; PR screenshots go on the `pr-assets` branch under
  `pr/<number>/`.

## Surfaces and audit split

| Unit | Surfaces | Who |
|---|---|---|
| U1 | Sidebar (threads, projects, bots), rail, topbar, narrow layout | lead + terra auditor |
| U2 | Composer states, thread view, approvals and decisions, run status | terra auditor |
| U3 | Settings (4 groups, 13 pages), Update dialog, onboarding, sign-in and auth gate, welcome popup | terra auditor |
| U4 | Files, Git, PR panels, terminal panel, inspector, Fleet | terra auditor |
| U5 | Korean and English copy, empty, loading and error states across surfaces | terra auditor |

## Ledger format

Severity S1 (blocks a task or fails WCAG A/AA) to S4 (polish). Each row: what a person sees, why it is wrong (rule),
`path:line`, smallest fix, and disposition: `fix` (UI-only, clear fix, this lane), or `report` (product decision or
outside UI, coordinator).

## Fix rules

- One small PR per related group, to `goat2`, filled template, screenshots via `pr-assets`.
- Every visible string goes through the i18n catalogs for every locale the app ships.
- Each fix has a focused test that asserts what a person sees (text, role, geometry), failing before the fix.
- UI-only slices get a light terra check; only P0/P1 block; squash-merge after fast CI is green on the exact head.

## Verification

`pnpm -r typecheck`, `pnpm check:ratchets`, the touched vitest/browser tests, and the after captures of the touched
screens. NOT RUN lines for anything skipped.
