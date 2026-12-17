# GOAT 2 Recessed Precision — Phase 16 & 17 (Settings Unification, ⌘K, Common Primitives, Right Panel & Secondary Destinations)

## Goal

Execute **Wave 2 · Lane G (Phases 16 + 17)** stacked on `origin/goat/3246e04a` (`6ddcb5828018`, PR #6241) with zero file overlap against Wave 1A/1B/1C/1D, Wave 2E, or Wave 2F Mobile:

1. **Phase 16 — Settings Unification, `⌘K` Command Palette & Common Primitives (`INV-01`, `INV-05`, `INV-07`, `INV-10`):**
   - Unify `apps/web/src/components/ui/grouped-card.tsx` (`SettingsGroup`) and `apps/web/src/providers/ui.tsx` on one Recessed Precision visual contract (`--surface-code-well`, `12px`/`14px` radius, borderless Light / `1px` `--border-subtle` Dark, `44px` rows, hairline dividers, smooth GPU-composited `Toggle` thumb slide with reduced-motion gating, `--font-sans` Korean font stack, High Contrast Mode preservation).
   - Enforce `>= 12px` typography floor (`text-[max(12px,0.75rem)]` / `text-[max(12px,0.875rem)]` so `14px`/`12px` root sizes never regress below `12px`), eliminate `box-shadow` transitions and standing `will-change` on `ui/{button,input,badge}.tsx`, remove 3-layer rotated ghost tiles from `ui/empty.tsx`, replace per-bar infinite skeleton loops in `ui/skeleton.tsx` / `settingsChrome.css` / `memoryStyles.css` with calm static recessed fills, and polish `ui/command.tsx` with `12px` borderless keycap shortcuts and concentric geometry.
2. **Phase 17 — Right Panel, Secondary Destinations, `12px` Floor & Resting Infinite-Loop Cleanup (`INV-07`, `INV-10`, `UX-STATE-01`):**
   - Eliminate all 16 sub-`12px` font sizes in `apps/web/src/board/board.css`, all `8px`/`10px` (`text-4xs`/`text-3xs`) SVG labels and 4 raw `#0169CC` classes in `apps/web/src/components/fleet/FleetGraph.tsx`, `text-2xs`/`text-3xs` and unclamped `text-xs`/`text-sm` in modified `inbox/*`, `ThreadTerminalDrawer.tsx`, `DiffPanelShell.tsx`, and `components/settings/*`, and `text(11, ...)` in `apps/web/src/settings/*` (with runtime `11 -> 12` clamping in `providers/ui.tsx` covering out-of-scope `providers/*` callers without breaking types).
   - Gate `FleetGraph` resting `fleet-orbit` and `fleet-spin` animations off when `live === 0` (zero idle spin) and pause both SMIL `<animateMotion>` and CSS animations when offscreen (`IntersectionObserver`), hidden (`visibilitychange`), `prefers-reduced-motion: reduce`, `html[data-reduced-motion="true"]`, or `html[data-motion-rest="true"]` via a stable `setSvgEl` ref lifecycle.
   - Gate `FleetMachineSessionsPanel.tsx` running spinner through `observeVisibleAnimation` + `motion-safe:visible-animate-spin`.
   - Harmonize `DiffPanelShell.tsx`, `ThreadTerminalDrawer.tsx`, and `inbox/*` (`inbox.css` High Contrast input border preservation, `InboxDecisionDetail.tsx` `#6023` offline isolation + `UX-STATE-01` offline/error states).

## Baseline & Audit Evidence

- **Stacked Base:** `origin/goat/3246e04a` (`6ddcb5828018edd5ada39517993cea7ea316de27`, PR #6241).
- **Pre-Build Parallel A-Gate Audits (Astra `gpt-6.3-astra` high + Opus `anthropic/claude-opus-5-5` high, `full-access`):**
  - Resolved all 5 architectural catches before/during Phase B: `max(12px, ...)` floor for `14px`/`12px` root, High Contrast Mode `--goat2-*` token preservation, `FleetGraph` mounted-SVG observer ref + dynamic pill badges + `12px` label geometry, `GroupedCard` `*:not-first:border-t` (no `::before` collision) + `!` overrides against unlayered `lift-entry.css:600-604`, and `ui/command.tsx` surface cohesion with Wave 1 Phase 06/07 boundary.
- **Post-Build Parallel C-Gate Audits (Astra + Opus, `full-access`, 2 rounds):**
  - Round 1 resolved: restored `#6023` offline isolation guard in `InboxDecisionDetail.tsx:216` (returns `data-inbox-offline` panel instead of cached request body), preserved `providers/ui.tsx` token fallbacks for `providerTokens.test.tsx` & `ProviderGlyph.test.tsx`, restored High Contrast input borders (`--goat2-input-border` in `inbox.css`, `border-input` in `ui/input.tsx`), moved Toggle transitions into `settingsChrome.css` with reduced-motion disable, dropped unused `SettingsGroup` export from `providers/ui.tsx`, stabilized `FleetGraph` SVG ref (`ref={setSvgEl}`), and restored `layout.labelChars`.
  - Round 2: Opus `APPROVE` (89 test files, 595 tests passed, 0 failed); Astra caught remaining bare `text-xs`/`text-sm` clamps inside modified files -> clamped all remaining sites (`0 remaining bare text-xs/text-sm` verified via `rg`).

## Decisions & Scope Boundaries

- **Zero overlap with Wave 1 / Wave 2E / Wave 2F:** Did not edit `app.css`, `index.css`, `lift-entry.css`, `palette/*`, `components/CommandPalette*`, `ui/{menu,popover,select,combobox,toast,alert}.tsx`, `apps/mobile/*`, or `scripts/ratchets.json`.
- **Verified absent/clean secondary paths on `goat2`:** `RoomPanel*` does not exist on `goat2`; `apps/web/src/usage/*` had `0` sub-`12px` font sizes and `0` resting infinite animations.
- **Deferred intentionally to owning waves:** Outer `CommandDialogPopup` surface/radius overrides in `lift-entry.css:751-763` and `palette/CommandDialog.tsx` belong to Wave 1 Phase 06/07; `redesign:` token cleanup in `app.css`/`index.css`/`lift-entry.css` belongs to Phase 18.

## Verification Proofs

Observed fresh on the final working tree (branch `goat/06505ed2` stacked on `origin/goat/3246e04a` `6ddcb5828018`):
- `bash scripts/disk-preflight.sh` -> exit `0` (`disk-preflight: ok`, `dev-machine-check: ok`).
- `pnpm --filter @goat2/web typecheck` -> exit `0`.
- `pnpm --filter @goat2/web build` -> exit `0` (`vite v8.4.0`, `8961` modules, built in `6.95s`).
- `node apps/web/scripts/check-web-flat.mjs` -> exit `0` (`5897` files, Tailwind generates every class).
- Targeted Vitest unit suite (20 files: `buttonAdaptation`, `recessedPrecisionPhase16_17`, `settingsChrome.css`, `setupChecklistCss`, `GeneralSettingsPage`, `RoutinesSettingsPage`, `ChromeExtensionBridgeCard`, `providerTokens`, `ProviderGlyph`, `ThreadTerminalDrawer`, `fleetTokens`, `FleetScreen`, `FleetMachineSessionsPanel`, `InboxScreen` unit + compiled, `InboxStates`, `decisionInbox`, `v1CommandPalette`, `BoardOverview`, `BoardComponents`) -> exit `0` (`20/20` files, `131/131` tests passed).
- Targeted Chromium browser suite (`BoardOverview`, `FleetMachinesTable`, `FleetSessionsUX`, `InboxScreen`, `SettingsFleetIA`, `v1CommandPalette.overlay`) -> exit `0` (`6/6` files, `12/12` tests passed).
- `pnpm check:ratchets` -> exit `0` (`12328` files scanned, all ratchets pass).
- `pnpm check:i18n` -> exit `0` (`9` languages, `11589` keys, `0` problems).
- `node scripts/check-discipline.ts origin/goat/3246e04a HEAD` -> exit `0` (`0 finding(s)`).
- Playwright Chromium Before vs After Light & Dark captures (`1440x900` @ 2x, `/?fake=2R-1` across Settings General, `⌘K` Command Palette, FleetGraph, and Workspace; Vite server stopped cleanly, `pgrep -l vite` verified `0` running; `0` PNGs committed, uploaded to PR via `scripts/pr-evidence-upload.sh`).

`NOT RUN:` `cargo test` / `cargo check` (zero Rust files touched), `apps/mobile` iOS/Android builds (zero `apps/mobile` files touched), `popupPolish.browser.test.tsx:293` (pre-existing base-branch Phase 02 `RailMorePopover` dark switch expectation `rgb(241, 242, 245)` vs `rgb(241, 242, 244)`, owned by Wave 1 Phase 06; all Command Palette / dialog / item / shortcut assertions in `popupPolish.browser.test.tsx` passed), and `ci:web` remote workflow (runs automatically on the opened PR with label `ci:web`).
