# Design system and UI invariants

Canonical specification: root [DESIGN.md](../../../../DESIGN.md), plus [MOTION.md](../../../../docs/MOTION.md) and
[DECISIONS.md](../../../../docs/DECISIONS.md). This module is the operational checklist; where it and `DESIGN.md`
differ, `DESIGN.md` wins.

Read `DESIGN.md` before creating, changing or reviewing anything under `apps/web/`, `apps/desktop/`, `apps/mobile/`,
`packages/provider-icons/`, `packages/bot-face/` or `crates/goat2-host-assets/` (Inline Visualize). New surfaces
derive from the specification; never invent local colors, radii, layouts or interaction patterns.

## Pre-edit checklist

1. **Preserve existing UX and control order.** Never reorder topbar chips (right 4-chip cluster), the `44px` rail,
   sidebar controls, composer footer controls or keyboard shortcuts unless explicitly asked. Keep `origin/goat2`
   behavior and host calls intact.
2. **Tokens, not literals.** Consume semantic tokens only (`--surface-*`, `--fg-*`, `--border-*`, `--signal-*`,
   `--composer-float`, `--bottom-merge`). Zero raw hex, rgb or arbitrary pixel literals in view code.
3. **Pure carbon Light and OLED deep black Dark.**
   - Light: Shell `#F5F5F5` -> Sidebar `#FAFAFA` -> Main Well `#FFFFFF`, Code Well `#F7F7F8`, Bottom Merge `#FAFAFA`.
   - Dark: Shell `#0B0B0C` -> Sidebar `#070708` -> Main Well `#020203`, Code Well `#0A0A0B`, Composer `#0E0E10` +
     `--composer-float`, Bottom Merge `#020203`.
4. **Pane geometry and depth budget.**
   - Sidebar and Main Well both use dual `14px` left arcs: `border-top-left-radius: 14px;
     border-bottom-left-radius: 14px; border-top: 1px solid var(--well-rim); border-left: 1px solid var(--well-rim);`,
     never `border-bottom` or `border-right`.
   - Keep the `96px` 3-pane bottom merge fade (`z-index: 12`) with the fixed bottom controls (`<>`, avatar,
     `Threads N ^`, Composer) crisp at `z-index: 30`.
   - Active keycaps and the single-layer `14px` composer use a uniform 4-side `1px` border plus one interior
     `inset 0 1px 0 var(--bevel-highlight)` (`KEYCAP-DEPTH-01`); never stack two inset shadows. Agent prose, tool
     logs, resting rows, inner composer chips and topbar icons stay flat and borderless.
5. **Monochrome ink primaries (`FE-COLOR-RESTRAINT-01`).** Primary CTAs, send buttons, active tabs/rows and Inline
   Visualize controls are monochrome ink. Color only for Needs-you/Unread (`#0169CC` / `#3B9EFF`), Needs
   sign-in/repair/destructive (`#D83A3A` / `#F05252`), focus rings and links, `@goat2/bot-face`,
   `@goat2/provider-icons`, syntax/diff/chart series, and Fleet machine health. Failed and done states stay neutral.
   No side-accent bars (`border-s-2`) or panel gradient washes.
6. **SVG discipline.** Unified `1.75px` stroke `currentColor` monochrome UI SVGs, `@goat2/provider-icons` on every
   model/agent surface, `@goat2/bot-face` on every bot. Never 2-letter uppercase monograms or emoji/ASCII icons.
7. **Chrome, sidebar and composer.**
   - Shell icon buttons use `--chrome-control-size` (28 px), `--chrome-icon-size` (16 px), and `--chrome-control-gap` (4 px). With no left OS caption controls the toggle shares the rail center at x=22. Open `/design-system/` on the web dev server for working examples (DESIGN.md §4.1).
   - `40px` Topbar: `[● ● ●][◧][<][>]` beside the traffic lights, `[GOAT logo SVG]` flush to the sidebar edge, no
     `GOAT` text, no topbar bell, lineless separation from the `13px` breadcrumb, right 4-chip order frozen.
   - Threads Sidebar: `236px` default / `168px` min; Row 1 Search + Folder View; Row 2 `+ New chat` keycap +
     Activity View; `Pinned` before `Priority`; `12px` pinned 1-line truncated launch fold; clickable bottom
     `Threads N ^` shelf; no fake `Recent`; strict 2-line row truncation (`ROW-TRUNCATE-01`).
   - Composer and New Chat: single-layer `14px` composer for Threads and Bots, compact `NewThreadToolbar` (GOAT logo
     above `What should we build in [project v] ?`), `NEW-CHAT-MODEL-01` last-used model pre-selection.
8. **Settings and Memory IA.**
   - 4 groups · 13 pages, with `Fleet`, `Machines` and `Devices` as separate first-class pages under `System` (zero
     setting loss, permanent redirects for legacy routes).
   - Strict `max-width: 720px` single-column stack inside `<SettingsPageShell>` with `>` inner drill-down, never
     horizontal 2-column splits; the workspace pages `Providers`, `Memory & Storage`, `Fleet` and `Machines` keep
     their responsive layouts.
   - Universal `<- Back to [prev] (Esc)` and `?scopeMachine=` preserved across links.
   - Memory: folder-accordion file tree + open TipTap 3 Live WYSIWYG canvas (no `B/I/H2` developer toolbar, no
     `WYSIWYG | Markdown` toggle).
9. **Snappy motion and zero-flicker streaming.**
   - Pure CSS `:hover` (`0ms` enter / `90ms` leave), no `onMouseMove` React hover state; `55ms` intent-delay resize
     handles.
   - `RENDER-STABILITY-01/02`: stable markdown block keys across stream end, no `opacity: 0` replay on code or
     finished blocks, `min-h-[28px]` Thinking slot, 2-frame pin-to-end with a `300ms` load-older guard on bot send.
10. **Content and zero-stub hygiene.**
    - Unified `--surface-code-well`, WCAG AA Light/Dark syntax palettes on by default, `11–13%` AA diff washes,
      synced Web/Rust Inline Visualize bootstrap.
    - Zero unwired `Planned` stubs on shipped surfaces; keep `pnpm check:ratchets` and `pnpm check:i18n` green.

## Mobile

`apps/mobile/` follows the Phase 2 parity baseline in `DESIGN.md` §10.2 and needs `GOAT Dev iPhone` before/after
simulator verification; a production mobile change also needs the simulator screenshot described in
[pull requests](pull-requests.md).

## Done means

Rendered in light and dark and looked at against this checklist; `pnpm -r typecheck`, `pnpm check:ratchets` and
`pnpm check:i18n` green; before/after screenshots on the PR.
