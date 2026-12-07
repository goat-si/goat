---
name: goat2-design
description: "Apply GOAT 2's Recessed Precision / Layered Neutral design system, OLED/carbon tokens, 14px dual left-arc pane seams, single-column Settings IA, Live WYSIWYG Memory, SVG iconography, pure CSS hover, and zero-flicker rendering rules. Activate before creating, modifying, or reviewing any UI in apps/web, apps/desktop, apps/mobile, or Inline Visualize."
---

# GOAT 2 Design System Skill

Read the repository's canonical specification in [`DESIGN.md`](../../../DESIGN.md) before modifying any UI surface, token, layout, or navigation flow. For the condensed operational reference inside the main dev skill, see [`goat2-skill/references/08_design_system.md`](../../../goat2-skill/references/08_design_system.md).

## Mandatory Pre-Edit Checklist

1. **Freeze existing UX:** Preserve existing control order (topbar 4-chip right cluster, 44px rail, Threads sidebar rows, composer footer), keyboard shortcuts, and host calls unless explicitly asked to change them.
2. **Use exact surface tokens (zero raw literals):**
   - Light pure carbon: Shell `#F5F5F5` -> Sidebar `#FAFAFA` -> Well `#FFFFFF`, Code Well `#F7F7F8`, Bottom Merge `#FAFAFA`.
   - Dark OLED deep black: Shell `#0B0B0C` -> Sidebar `#070708` -> Well `#020203`, Code Well `#0A0A0B`, Composer `#0E0E10` + `--composer-float`, Bottom Merge `#020203`.
3. **Preserve pane geometry & depth budget:**
   - Dual `14px` left-arc panes (`border-top` + `border-left` ONLY, zero bottom/right border) on both Sidebar and Main Well.
   - `96px` 3-pane bottom merge fade (`z-index: 12`) with fixed bottom controls crisp at `z-index: 30`.
   - Tactile keycaps (`KEYCAP-DEPTH-01`): uniform 4-side `1px` border + interior `inset 0 1px 0 var(--bevel-highlight)` (never double inset shadows). Keep agent prose, tool logs, resting rows, inner composer chips, and topbar icons flat and borderless.
4. **Enforce monochrome primaries & SVG craft:**
   - Primary buttons, active tabs/rows, and Inline Visualize controls are monochrome ink (`FE-COLOR-RESTRAINT-01`). Reserve color for Needs-you/Unread (`#0169CC`/`#3B9EFF`), Needs sign-in/repair/destructive (`#D83A3A`/`#F05252`), links/focus rings, `@goat2/bot-face`, `@goat2/provider-icons`, syntax/diff/chart series, and Fleet machine health.
   - Use unified `1.75px` stroke `currentColor` monochrome UI SVGs. Never render 2-letter uppercase monograms, emoji icons, or side-accent stripes (`border-s-2`).
5. **Respect Chrome, Sidebar, Composer, Settings & Memory contracts:**
   - Topbar (`40px`): `[● ● ●][◧][<][>]` beside traffic lights, `[GOAT logo SVG]` flush to sidebar edge, no topbar bell, lineless breadcrumb alignment.
   - Threads Sidebar (`236px`/`168px` min): Row 1 Search+Folder / Row 2 `+ New chat` + Activity View; `Pinned` -> `Priority` (`12px` 1-line truncated launch fold) -> clickable `Threads N ^` shelf; no fake `Recent`; strict 2-line row truncation (`ROW-TRUNCATE-01`).
   - Composer & New Chat: single-layer `14px` unified composer, GOAT logo above `What should we build in [project v] ?`, and `NEW-CHAT-MODEL-01` last-used model pre-selection.
   - Settings IA: 4 groups · 13 pages (with `Fleet`, `Machines`, and `Devices` as separate first-class pages under `System`); `720px` single-column vertical stack + `>` inner drill-down sub-settings (plus responsive workspace layouts for `Providers`, `Memory & Storage`, `Fleet`, and `Machines`); `<- Back to [prev] (Esc)`; preserve `?scopeMachine=`.
   - Memory: folder-accordion file tree + open editorial TipTap 3 Live WYSIWYG canvas (zero `B/I/H2` developer toolbar, zero `WYSIWYG | Markdown` toggle).
6. **Enforce snappy motion, zero-flicker streaming & zero-stub hygiene:**
   - Pure CSS `:hover` (`0ms` enter / `90ms` leave), zero `onMouseMove` hover state, `55ms` intent-delay resize handles.
   - `RENDER-STABILITY-01/02`: stable markdown block keys on stream finish, no `opacity: 0` code-block replay, `min-h-[28px]` Thinking slot, 2-frame pin-to-end on bot send.
   - Unified code well, `11–13%` AA diff washes, synced Web/Rust Inline Visualize bootstrap, zero raw literals, zero stale stubs, and green `pnpm check:ratchets`.
   - Do not modify `apps/mobile/` during Phase 1 Desktop slices (Phase 2 follows `DESIGN.md` §10.2 with `GOAT Dev iPhone` verification).
