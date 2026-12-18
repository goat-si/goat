# 2026-12-18 — Wave 5C Web Polish: Work-Log & Panel SVGs, 1st-Class Copy Thread Link, Curved 14px Resize Highlight

## Summary

Addressed three visual/UX polish issues on `apps/web` (disjoint from `#6318`, `#6321`, Wave 4C, and Wave 5A):

1. **Work-Log Micro-Glyph Optical Weight & Split-Screen/Panel SVG Unification**
   - Harmonized all 11 `MicroGlyphSvg` work-log glyphs in `apps/web/src/components/chat/TimelineToolActivityIcon.tsx` onto one optical weight & `2.5..11.5` bounding box inside `14x14` at `1.5px` stroke with uniform full `currentColor` ink (removing `strokeOpacity="0.55"` on `thought`, replacing heavy `r="1.5"` stroked circles on `orchestration` with sleek filled `r="1.25"` nodes, and balancing vertical proportions on `command`).
   - Unified all split-screen and panel icons (`PanelLeftIcon`, `PanelLeftCloseIcon`, `PanelRightIcon`, `PanelBottomIcon`, `Columns2Icon`, `SquareSplitHorizontalIcon`, `SquareSplitVerticalIcon`, `Rows3Icon`) in `apps/web/src/components/solar/nodes.ts` and `apps/web/src/components/solar/index.tsx` onto one shared `18x16 rx="3"` landscape outer frame with `1.75px` stroke width and flush inset dividers (`M*.5` endpoints).
   - Replaced hardcoded portrait/landscape inline SVGs in `apps/web/src/threads/ThreadFrame.tsx` with `<PanelBottomIcon>` and `<PanelRightIcon>`, and aligned `P.TopActions` in `apps/web/src/paper/parts/2R-1.tsx` to the exact same `18x16 rx="3" strokeWidth="1.75"` geometry while preserving `paper-parts.py` overlay tokens.

2. **1st-Class Top-Level `Copy thread link` in Thread Context Menu**
   - Promoted `copy-thread` (`sidebar.menu.copyThreadLink`, `"link"` icon) directly above `Copy ▸` in `apps/web/src/sidebar/threadMenu.ts` while keeping `Thread ID`, `Path`, and `Branch` inside `Copy ▸` and dropping `Copy ▸` cleanly if no other copy items remain.
   - Updated `withSectionItem` to anchor `Move ▸` before `copy-thread` / `copy` / `more` so separators transfer cleanly.
   - Updated `sidebar.menu.copyThreadLink` across all 9 locales (`en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`) and recorded the update in `docs/PROVENANCE.md`.

3. **Continuous Curved 14px Resize-Edge Highlight on Docked `[data-main-well]`**
   - Replaced the straight clipped `[data-sidebar-resize-hairline]` bar with a masked curved `[data-main-well=""]::before` overlay in `apps/web/src/app.css` driven by `data-edge-hover`, `data-edge-focus`, and `data-edge-dragging` from `apps/web/src/sidebar/SidebarResizeHandle.tsx` across both `ThreadFrame` and `P.Frame` (Settings, Bots, Artifacts, Pulls, Routines, Usage, Media Studio).
   - Kept the invisible 10px pointer hitzone & keyboard `role="separator"` accessible, preserved `55ms` hover intent delay and `0ms` drag/focus response, added `data-chat-away` rail fallback when the right panel is maximized, matched state selectors under `prefers-reduced-motion: reduce` and `html[data-reduced-motion="true"]`, and stabilized the ref callback via `useState(() => ...)` so keyboard resize and mid-drag re-renders never trigger premature cleanup.

## C-Gate Review Ledger

- **Astra R1** (`gpt-6.3-astra`, `high`): `VERDICT: PASS (0 P0, 0 P1)`. Fixed all P2/P3 polish findings (reduced-motion specificity, `chatAway` maximized fallback rail, unmount cleanup ordering, unused `ORGANISE` constant).
- **Opus R1** (`anthropic/claude-opus-5-5`, `high`): `VERDICT: BLOCKED (0 P0, 1 P1)` — P1 caught unstable inline `attachHandle` ref callback cancelling mid-drag / clearing focus on re-render. Fixed with `useState(() => ...)` stable ref callback (mirroring `components/ui/sidebar.tsx:565-577`), added regression tests for keyboard-resize focus persistence and mid-drag re-render stability, and resolved P2/P3 notes (`prefers-reduced-motion` specificity, `docs/PROVENANCE.md`, comments, devlog).
- **Opus R2**: pending re-verification on updated HEAD.
