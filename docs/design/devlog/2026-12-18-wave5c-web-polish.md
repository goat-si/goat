# 2026-12-18 — Wave 5C Web Polish: Work-Log & Panel SVGs, 1st-Class Copy Thread Link, Curved 14px Resize Highlight

- **Base:** `origin/goat2` (`f1705a93bbe3eeebbd3dab3bd824f0561d55f3f9`)
- **Lane Commits:** `be5b85dd0d4` (initial implementation), `ff573d3978a` (C-Gate R1 P1/P2/P3 fixes)

## Summary

Addressed three visual/UX polish issues on `apps/web` (disjoint from `#6318`, `#6321`, Wave 4C, and Wave 5A):

1. **Work-Log Micro-Glyph Optical Weight & Split-Screen/Panel SVG Unification**
   - Harmonized all 11 `MicroGlyphSvg` work-log glyphs in `apps/web/src/components/chat/TimelineToolActivityIcon.tsx` onto one optical weight & `2.5..11.5` bounding box inside `14x14` at `1.5px` stroke with uniform full `currentColor` ink (removing `strokeOpacity="0.55"` on `thought`, replacing heavy `r="1.5"` stroked circles on `orchestration` with sleek filled `r="1.25"` nodes, and balancing vertical proportions on `command`).
   - Unified all split-screen and panel icons (`PanelLeftIcon`, `PanelLeftCloseIcon`, `PanelRightIcon`, `PanelBottomIcon`, `Columns2Icon`, `SquareSplitHorizontalIcon`, `SquareSplitVerticalIcon`, `Rows3Icon`) in `apps/web/src/components/solar/nodes.ts` and `apps/web/src/components/solar/index.tsx` onto one shared `18x16 rx="3"` landscape outer frame with `1.75px` stroke width and flush inset dividers (`M*.5` endpoints).
   - Replaced hardcoded portrait/landscape inline SVGs in `apps/web/src/threads/ThreadFrame.tsx` with `<PanelBottomIcon>` and `<PanelRightIcon>`, and aligned `P.TopActions` in `apps/web/src/paper/parts/2R-1.tsx` to the exact same `18x16 rx="3" strokeWidth="1.75"` geometry (keeping `P.TopActions`'s inline SVG structure intentionally so `scripts/paper-parts.py --check-overlay` tokens and `hiddenControl.ts#hiddenProps` wiring remain intact).

2. **1st-Class Top-Level `Copy thread link` in Thread Context Menu**
   - Promoted `copy-thread` (`sidebar.menu.copyThreadLink`, `"link"` icon) directly above `Copy ▸` in `apps/web/src/sidebar/threadMenu.ts` while keeping `Thread ID`, `Path`, and `Branch` inside `Copy ▸` and dropping `Copy ▸` cleanly if no other copy items remain.
   - Updated `withSectionItem` to anchor `Move ▸` before `copy-thread` / `copy` / `more` so separators transfer cleanly.
   - Updated `sidebar.menu.copyThreadLink` across all 9 locales (`en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`) and recorded the update in `docs/PROVENANCE.md`.

3. **Continuous Curved 14px Resize-Edge Highlight on Docked `[data-main-well]`**
   - Replaced the straight clipped `[data-sidebar-resize-hairline]` bar with a masked curved `[data-main-well=""]::before` overlay in `apps/web/src/app.css` driven by `data-edge-hover`, `data-edge-focus`, and `data-edge-dragging` from `apps/web/src/sidebar/SidebarResizeHandle.tsx` across both `ThreadFrame` and `P.Frame` (Settings, Bots, Artifacts, Pulls, Routines, Usage, Media Studio).
   - Kept the invisible 10px pointer hitzone & keyboard `role="separator"` accessible, preserved `55ms` hover intent delay and `0ms` drag/focus response, added `data-chat-away` rail fallback when the right panel is maximized, matched state selectors under `prefers-reduced-motion: reduce` and `html[data-reduced-motion="true"]`, and stabilized the ref callback via `useState(() => ...)` so keyboard resize and mid-drag re-renders never trigger premature cleanup.

## C-Gate Review Ledger

- **Astra R1** (`gpt-6.3-astra`, `high`, `be5b85dd0d4`): `VERDICT: PASS (0 P0, 0 P1)`. Fixed P2/P3 findings (reduced-motion specificity, `chatAway` maximized fallback rail, unmount cleanup ordering, unused `ORGANISE` constant); intentionally deferred replacing inline SVG tags in `paper/parts/2R-1.tsx` to preserve `paper-parts.py` overlay tokens and `ts-orphan-exports-and-stubs` wiring.
- **Opus R1** (`anthropic/claude-opus-5-5`, `high`, `be5b85dd0d4`): `VERDICT: BLOCKED (0 P0, 1 P1)` — P1 caught unstable inline `attachHandle` ref callback cancelling mid-drag / clearing focus on re-render. Fixed with `useState(() => ...)` stable ref callback (mirroring `components/ui/sidebar.tsx:565-577`), added regression tests in `apps/web/src/sidebar/SidebarResizeHandle.test.tsx`, and resolved P2/P3 notes (`prefers-reduced-motion` specificity, `docs/PROVENANCE.md`, comments, devlog).
- **Astra R2** (`gpt-6.3-astra`, `high`, `ff573d3978a`): `VERDICT: PASS (0 P0, 0 P1)` — confirmed red-first failure of `SidebarResizeHandle.test.tsx` on R1 handle and 81/81 green on R2.
- **Opus R2** (`anthropic/claude-opus-5-5`, `high`, `ff573d3978a`): `VERDICT: PASS (0 P0, 0 P1)` — confirmed red-first failure on R1 handle, 85/85 green on R2, and `@goat2/web` typecheck green.

## Verification

- Unit + compiled-unit suites (`TimelineToolActivityIcon`, `workLogPhase09_10`, `threadMenu`, `threadMenu.open`, `SidebarResizeHandle`, `shellPolish`, `recessedPrecisionWave3c`, `recessedPrecisionGate`, `ThreadFrame`, `parts`, `narrowEntries`): PASS
- Browser suites (`recessedPrecisionGate.browser.test.tsx`, `hoverSurfaceExclusive.browser.test.tsx`): PASS
- `pnpm --filter @goat2/web typecheck`: PASS (0 errors)
- `pnpm check:ratchets`: PASS (`recessed-precision-web-invariants 0/0`, `file-lines-over-1000 0/0`)
- `pnpm check:i18n`: PASS (9 languages, 11648 keys, 0 problems)
- `node apps/web/scripts/check-web-flat.mjs`: PASS
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- `@2x` Playwright before/after screenshots rendered and visually inspected (Light + Dark, Threads + BotHome + Settings)
- `NOT RUN:` Rust workspace builds/tests (no Rust files touched), `apps/mobile` builds/tests (no mobile files touched), full repo `ci:full` suite (deferred to PR `ci:web` slice).
