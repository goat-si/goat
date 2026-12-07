# Design system and UI invariants

Canonical specification: root [`DESIGN.md`](../../DESIGN.md) (plus [`docs/MOTION.md`](../../docs/MOTION.md) and [`docs/DECISIONS.md`](../../docs/DECISIONS.md)).

Read root `DESIGN.md` before editing anything under `apps/web/`, `apps/desktop/`, `apps/mobile/`, `packages/provider-icons/`, `packages/bot-face/`, or `crates/goat2-host-assets/`.

## Non-negotiable rules

1. **Preserve existing UX & control order.** Never reorder topbar chips, rail icons, sidebar controls, composer footer controls, or keyboard shortcuts unless explicitly asked. Keep `origin/goat2` behavior and host calls intact.
2. **Tokens, not literals.** Consume semantic CSS tokens (`--surface-*`, `--fg-*`, `--border-*`, `--signal-*`, `--composer-float`, `--bottom-merge`) only. Zero raw hex, rgb, or arbitrary pixel literals in view code.
3. **Pure carbon Light & OLED deep black Dark.**
   - Light: Shell `#F5F5F5` -> Sidebar `#FAFAFA` -> Main Well `#FFFFFF`, Code Well `#F7F7F8`, Bottom Merge `#FAFAFA`.
   - Dark OLED: Shell `#0B0B0C` -> Sidebar `#070708` -> Main Well `#020203`, Code Well `#0A0A0B`, Composer `#0E0E10` + `--composer-float`, Bottom Merge `#020203`.
4. **Dual `14px` left-arc seams + bottom merge + keycap depth.**
   - Both Sidebar and Main Well use `border-top-left-radius: 14px; border-bottom-left-radius: 14px; border-top: 1px solid var(--well-rim); border-left: 1px solid var(--well-rim);` — never `border-bottom` or `border-right`.
   - Keep the `96px` 3-pane bottom merge fade (`z-index: 12`) with fixed bottom controls (`<>`, avatar, `Threads N ^`, `Composer`) crisp at `z-index: 30`.
   - Active keycaps and the single-layer `14px` composer use uniform 4-side `1px` `border` + interior `inset 0 1px 0 var(--bevel-highlight)` (`KEYCAP-DEPTH-01`). Never stack two inset shadows.
5. **Pure monochrome ink primaries (`FE-COLOR-RESTRAINT-01`).** Primary CTAs, send buttons, active tabs/rows, and Inline Visualize controls are monochrome ink. Color is allowed only for Needs-you/Unread (`#0169CC`/`#3B9EFF`), Needs sign-in/repair/destructive (`#D83A3A`/`#F05252`), focus rings, links, `@goat2/bot-face`, `@goat2/provider-icons`, syntax/diff/chart series, and Fleet machine health telemetry. No side-accent bars (`border-s-2`) or panel gradient washes.
6. **Pervasive SVG discipline.** Use unified `1.75px` stroke `currentColor` monochrome UI SVGs, `@goat2/provider-icons` on every model/agent surface, and `@goat2/bot-face` on every bot. Never render 2-letter uppercase project monograms or emoji/ASCII pseudo-icons.
7. **Chrome & sidebar invariants.**
   - `40px` Topbar: `[● ● ●][◧][<][>]` beside traffic lights, `[GOAT logo SVG]` right-aligned flush to the sidebar edge, no `GOAT` text, no topbar bell, lineless separation from the `13px` breadcrumb, right 4-chip order frozen.
   - Threads Sidebar: `236px` default / `168px` min; Row 1 Search + Folder View; Row 2 `+ New chat` keycap + Activity View; `Pinned` before `Priority`; `12px` pinned 1-line truncated launch fold; clickable bottom `Threads N ^` shelf; no fake `Recent`; strict 2-line row truncation (`ROW-TRUNCATE-01`).
   - Composer & New Chat: single-layer `14px` unified composer for Threads and Bots, compact `NewThreadToolbar` (`What should we build in [project v] ?` + GOAT logo above), and `NEW-CHAT-MODEL-01` last-used model pre-selection.
8. **Settings & Memory IA.**
   - 4 groups · 13 pages with `Fleet`, `Machines`, and `Devices` as separate first-class pages under `System` (zero setting loss, permanent redirects for legacy routes).
   - Strict `max-width: 720px` single-column vertical stack inside `<SettingsPageShell>` with `>` inner drill-down sub-settings — **never** horizontal 2-column splits inside Settings.
   - Universal `<- Back to [prev] (Esc)` and `?scopeMachine=` preservation across all links.
   - Memory: folder-accordion file tree + open editorial TipTap 3 Live WYSIWYG canvas (zero `B/I/H2` developer toolbar, zero `WYSIWYG | Markdown` toggle).
9. **Snappy motion & zero-flicker streaming.**
   - Pure CSS `:hover` (`0ms` enter / `90ms` leave) — zero `onMouseMove` React hover state. Unified `55ms` intent-delay resize handles.
   - `RENDER-STABILITY-01/02`: stable markdown block keys across stream end, no `opacity: 0` replay on code/finished blocks, `min-h-[28px]` Thinking slot, and 2-frame pin-to-end with `300ms` load-older guard on bot send.
10. **Content & zero-stub hygiene.**
    - Unified `--surface-code-well`, WCAG AA Light/Dark syntax palettes active by default, `11–13%` AA diff washes, synced Web/Rust Inline Visualize bootstrap.
    - Zero unwired `Planned` stubs on shipped surfaces; keep `pnpm check:ratchets` and `pnpm check:i18n` green. `apps/mobile/` changes wait for Phase 2 (`GOAT Dev iPhone` before/after captures).
