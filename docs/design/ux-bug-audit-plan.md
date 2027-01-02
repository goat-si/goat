# UX bug audit lane plan (goat2_ux_bug_audit)

Status (2027-01-02): dated lane plan of 2026-12-07. Its ledger is readable with
`git show 1ad71be510c:docs/design/devlog/2026-12-07-ux-bug-audit.md`.

Opened 2026-12-07. Base: `48779df28a` (goat2). Owner authority via the coordinator brief of 2026-12-07.
Revision 2 (after terra plan review round 1, FAIL on four P1s; each addressed below).

## Goal

Find UX bugs a person sees in GOAT 2's web and desktop renderer (`apps/web` with its v1 seam
files, the `apps/desktop` renderer), record them in a severity-ordered ledger, and land
small UI-only fixes for the ones with a clear fix. Product decisions and non-UI causes stay ledger entries for the
coordinator. Out of scope: the Windows console work (lane W) and macOS TCC work (lane M).

## Before any render or build

- `scripts/disk-preflight.sh` runs before `pnpm install`, Playwright and vitest browser runs. Below 40 GB free the
  lane stops and reports `disk: <N> GB free on <host>, preflight refused` (AGENTS.md section 4).
- Every UI edit is preceded by reading `DESIGN.md` and `.agents/skills/goat2/references/design-system.md` (AGENTS.md,
  "Design philosophy & UI invariants").

## Method (cxc-dev-design Audit mode)

- Render real screens through the fake host (`/?fake=<scene>`, `apps/web/src/scenes.ts`; `&latency=<ms>` for
  loading states) with the repo's Playwright 1.65 chromium, in light and dark, at 1440, 1024, 768 (the DESIGN.md
  section 11 pre-ship width) and 390 px, in English and Korean (`locale: ko-KR`, which System-default language
  follows).
- Check every screen against `DESIGN.md` (tokens, FE-COLOR-RESTRAINT-01, ICON-SYSTEM-01, seams, section 11
  checklist), anti-slop and WCAG 2.2 AA (axe-core 4 injected per state from a scratch install, contrast, target size,
  focus, names).
- States per surface (UX-STATE-01 and DESIGN.md section 6.2 for Settings): loading, empty, error that keeps the
  person's input, offline, remote unavailable, permission tri-state, onboarding. A state the fake host cannot reach
  is listed as `unreachable: <reason>` in the coverage table, never silently skipped.
- Screenshots stay in the scratch folder outside the repository; PR screenshots go on the `pr-assets` branch under
  `pr/<number>/`.

## Surfaces, coverage and audit split

| Unit | Surfaces | Who |
|---|---|---|
| U1 | Sidebar (threads, projects, bots), rail, topbar, narrow layout | lead |
| U2 | Composer states, thread view, approvals and decisions, run status | terra auditor |
| U3 | Settings (4 groups, 13 pages, reached through the Settings nav), Update dialog, onboarding, sign-in, auth gate, welcome popup | terra auditor |
| U4 | Files, Git, PR panels, terminal panel, inspector, Fleet, Usage, Inbox, hosted workspace | terra auditor |
| U5 | Korean and English copy, `pnpm check:i18n`, empty, loading and error states across surfaces | terra auditor |

Each unit returns a coverage table: page or surface, states reached, states unreachable with the reason. The
`apps/desktop` renderer is the same `apps/web` bundle; desktop-only chrome (window frame, menus) that the fake host
cannot render is listed as unreachable.

## Ledger format

Severity S1 (blocks a task or fails WCAG A/AA) to S4 (polish). Each row: what a person sees, why it is wrong (rule),
`path:line`, smallest fix, and disposition: `fix` (UI-only, clear fix, this lane), or `report` (product decision or
outside UI, coordinator). The ledger lives in the devlog entry
`docs/design/devlog/2026-12-07-ux-bug-audit.md` with pinned SHAs and `NOT RUN:` lines.

## Fix rules

- One small PR per related group, to `goat2`, filled `.github/PULL_REQUEST_TEMPLATE.md`, before/after screenshots
  (light and dark, 768 px plus the width where the bug shows) via `pr-assets`.
- Before writing a fix, check GOAT 1 (`git show origin/dev:<path>`) for the same surface; a lifted piece gets a
  `docs/PROVENANCE.md` row, and every review answers what GOAT 1 does here that the slice does not.
- Every visible string goes through the i18n catalogs for every shipped locale; `pnpm check:i18n` stays green.
- Each fix has a focused test that asserts what a person sees (text, role, geometry), failing before the fix.

## Landing (coordinator brief 2026-12-07, owner authority, for this lane)

The coordinator brief sets this lane's landing path, which replaces `lane-merge.sh` here: open a PR to `goat2`, get
a light terra check on the exact head (UI-only slices per AGENTS.md review rules; only P0/P1 block; at most two
rounds, round 2 to the same reviewer with continueFrom), wait for fast CI green on that exact head, then
`gh pr merge --squash --match-head-commit <full sha>`. The diff-scoped local gate still runs before the PR:
`pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, the touched vitest and browser tests. No release,
no full CI dispatch, no other lanes' branches.

## Verification

The local gate above, the after captures of every touched screen in light and dark at 768 px and the bug's width,
and axe on the touched state. `NOT RUN:` lines for anything skipped.
