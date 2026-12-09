# Header breadcrumb: long parent title crushes the open thread title

## Goal
In a child thread, the header breadcrumb (`project / parent / current`) keeps the open thread's title readable even
when the parent title is 100+ characters (a first-message fallback), at 1280x800 and at 900x800, in light and dark.

## Baseline & Audit Evidence
- Baseline `origin/goat2` b625258970 (2026-12-09).
- Reported (owner, 2026-12-09): a 70+ character Korean parent title pushed the open child title to `[Part 6 ...` at the
  right edge.
- Inferred from code (`apps/web/src/v1/seam/goat2/ThreadHeaderBreadcrumb.tsx` at b625258970): the parent crumb was
  `min-w-0 shrink` with its full text width as flex basis, while the current title was `flex-1 min-w-10` (basis 0), so
  flex shrink kept the parent wide and left the title at its 40px floor.
- Observed now (red-first browser test on 121b97dd69, before the fix): breadcrumb 835px wide at 1280x800, parent crumb
  682px, title 40px (needs 248px); at 900x800, 475px / 354px / 40px.
- Title bound audit (inferred from code): card titles are already clamped to `CARD_TITLE_MAX_CHARS = 200`
  (`crates/goat2-contracts/src/limits.rs`) on create and rename (`crates/goat2-thread-store/src/fold.rs`,
  `crates/goat2-thread-store/src/store/create.rs`), so a 100-character fallback is a legal stored title and the fix is
  in display. No change to stored titles.
- Mobile (inferred from code): `apps/mobile` shows only the thread title in the native header
  (`apps/mobile/src/features/threads/useThreadHeaderOptions.tsx`); no parent breadcrumb, so not applicable.

## Decisions
- With a parent crumb, each ancestor crumb is capped: project at `min(12rem, 25%)`, parent at `min(16rem, 25%)` of the
  breadcrumb row; the current title keeps `flex-1` and gets the rest (the larger share: about 47% of the row at 900x800, the whole title at 1280x800). Without a parent the
  project keeps its `max-w-1/2` cap. The parent keeps the GOAT Tooltip (`HintTooltip`) with the full title; no native
  `title` attribute.
- The header shows one ancestor (the immediate parent or launcher); deeper ancestry is not rendered in this component.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/c7da2b42 | breadcrumb lane | red test 121b97dd69, fix on top | see PR (2026-12-09) |

## Verification Proofs
- `vitest --project browser ThreadHeaderBreadcrumbWidth.browser.test.tsx`: 2 failed on 121b97dd69 (red), 2 passed with
  the fix.
- `vitest --project browser ParentNavigation.browser.test.tsx` + width test: 4 passed; `vitest --project unit
  ThreadHeaderBreadcrumb.test.tsx`: 2 passed.
- `pnpm --filter @goat2/web typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `scripts/v1-lift.py --check`:
  0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Before/after screenshots (light and dark, 1280x800 and 900x800) uploaded to the PR.
- C-Gate round 1 (Grok 4.7 xhigh) on 85af19639e: READY, no P0/P1. One P3 (the "at least half the row" wording; the
  title gets 46.7% at 900x800) fixed forward in the comment and this entry. Reviewer note: v1 ChatHeader.tsx:169-188 at
  916b5ccc1b2 collapses the parent to "..." only on overflow; this slice caps the parent always and keeps its text.
- NOT RUN: full `apps/web` unit and browser suites; packaged app check on a live host.

## Open Gaps
- None known for this slice.

