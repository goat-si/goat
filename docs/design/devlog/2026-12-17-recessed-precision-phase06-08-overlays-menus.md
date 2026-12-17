# GOAT 2 Recessed Precision — Phases 06, 07 & 08: Opaque-Default Overlays, Liquid Glass Isolation, Unified Menus & Thread Menu Compression

## Goal

Ship **Wave 1 · Lane B** (Phases 06, 07, and 08) stacked cleanly on Phase 02 (`origin/goat/3246e04a` `b1c1d8a38f83`, PR #6241):

1. **Phase 06 (`INV-06`, `INV-10`):** Enforce **100% opaque default overlays** (`var(--surface-popover)`: `#FFFFFF` Light / `#363940` Dark) with **zero `backdrop-filter`** at rest across menus, popovers, selects, comboboxes, dialogs, scrim backdrops, toasts, and alerts; isolate Liquid Glass translucency and blur strictly behind explicit opt-in (`data-appearance-preset="liquid-glass"` / `data-liquid-glass`); give `<Alert>` default variant a real opaque tonal surface (`--surface-code-well`).
2. **Phase 07 (`INV-05`, `INV-07`, `MOTION-HOVER-01`):** Strip inline ad-hoc CSS and JS hover mutations from `contextMenuFallback.ts`, emitting unified `data-slot` attributes sharing one CSS rule set with `components/ui/menu.tsx` (`12px` outer radius, `4px` padding / `8px` concentric item radius, `13px` desktop text, `28–30px` row height, `--shadow-popover`, `12px` borderless keycap shortcuts, `0ms`/`90ms` pure CSS hover).
3. **Phase 08:** Compress the sidebar Thread context menu from 15–21 items to **at most 11 top-level items across 4 clean groups** (`State`, `Work`, `Organise`: `Move▸`, `Copy▸`, `More▸` always last, `Lifecycle`), merging all four section/parent move actions into `Move▸`, preserving 100% of reverse actions (`Pin/Unpin`, `Mark done/Reopen`, `Snooze/Wake`) and wiring the pre-existing `clear-session` callback in `openSidebarThreadMenu`.

## Baseline & Audit Summary

- **Base branch / SHA:** `origin/goat/3246e04a` (`b1c1d8a38f83`, PR #6241).
- **Pre-Build Parallel A-Gate Audits (2026-12-17):**
  - **Astra (`gpt-6.3-astra`, `full-access`):** `GO-WITH-FIXES` (0 P0, 4 P1, 5 P2) — surfaced `hooks/useTheme.ts:26-27` (`LIQUID_GLASS_SUPPORTED = false`) + PostCSS `[data-v1-body]` rewriting of `liquidGlass.css`, four existing test/e2e files assuming direct top-level `Find in thread` / `Add to section` / `Move under thread…` / `Move to top level`, `gt("Move")` failure against `web-i18n.test.ts`, and the pre-existing `clear-session` no-op in `openSidebarThreadMenu`.
  - **Opus (`anthropic/claude-opus-5-5`, `full-access`):** `NOT READY` (1 P0, 6 P1, 8 P2) — independently flagged the untranslated `"Move"` label (catalogs out of Lane B write scope), `--surface-popover` palette propagation inside `[data-v1]`, raw hex ban in `lift-entry.css` (`remainingHexTokens.test.ts` / `darkModeSurfaces.test.ts`), CSS Cascade Level 5 `@layer base !important` override for `@utility alert-glass`, outside-`[data-v1]` structural positioning for `contextMenuFallback.ts`, `shadow-(--shadow-popover)` Tailwind 4 syntax, and `withSectionItem` anchoring/separator transfer.
- **Observed Before vs After Live DOM (`1440x900 @2x`, `/?fake=2R-1`, Threads sidebar right-click + `More` submenu):**

| Metric | Before (`b1c1d8a38f83`, Light / Dark) | After (Lane B, Light / Dark) |
|---|---|---|
| Menu `backgroundColor` | `rgba(255, 255, 255, 0.96)` / `rgb(32, 32, 35)` | `rgb(255, 255, 255)` / `rgb(54, 57, 64)` (`#363940`) |
| Menu `backdropFilter` | `none` / `none` | `none` / `none` |
| Outer `borderRadius` | `8px` | `12px` |
| Inner padding / Item `borderRadius` | `4px` / `4px` | `4px` / `8px` (`12 - 4 = 8px` concentric) |
| Desktop item `fontSize` / height | `14px` / `28px` | `13px` / `28px` |
| Top-level rows (demo / max w/ Pop out) | `13` (up to `16+`) | `10` (`11` max across 4 groups, `More▸` last in Organise) |

## Decisions

1. **100% Opaque Default Overlays & Palette Propagation (`popupPolish.css`, `lift-entry.css`, `toast.tsx`, `alert.tsx`):**
   - Pointed `[data-v1]` `--v1-overlay-surface*` tokens directly to bare `var(--surface-popover)` (avoiding raw hex literals in `lift-entry.css` while preserving built-in palette overrides from `appearancePaletteScope.ts` and `--dark-lift` brightness adjustments in `app.css`).
   - Updated `:root` / `html.dark` overlay tokens in `popupPolish.css` to 100% opaque `var(--surface-popover, #FFFFFF)` / `var(--surface-popover, #363940)` and introduced `--shadow-popover` aliased to `--goat2-overlay-shadow` / `--goat2-shadow-popover`.
   - Removed default `backdrop-filter: blur(2px)` from dialog/alert-dialog/command-dialog/sheet backdrops in `lift-entry.css` (covering bare `[data-v1] .dialog-backdrop` too) and removed `bg-popover/92` + `backdrop-blur-sm` from `toastCornerOrbClass` in `toast.tsx`.
   - Added `@layer base` opaque override for `[data-v1] .alert-glass` in `lift-entry.css` (outranking `@layer utilities !important` in `index.css` while keeping 4% semantic `error`/`info`/`success`/`warning` tints and `backdrop-filter: none`), and updated `alert.tsx` `variant.default` from `bg-transparent dark:bg-input/32` to `border-[var(--border-subtle)] bg-[var(--surface-code-well)]`.
   - Removed `box-shadow` transitions in `toast.tsx`, `menu.tsx`, and `select.tsx` (`INV-10`).
2. **Liquid Glass Opt-In Isolation (`popupPolish.css`, `appearance/liquidGlass.css`):**
   - Gated overlay translucency and `backdrop-filter` strictly behind `html:is([data-appearance-preset="liquid-glass"], [data-liquid-glass]:not([data-liquid-glass="false"])):not([data-glass-solid], [data-desktop-glass-opaque], [data-high-contrast="true"], [data-platform="win32"], [data-platform="linux"])` inside `@media not ((prefers-reduced-transparency: reduce) or (prefers-contrast: more) or (forced-colors: active))`.
   - Placed the active unscoped rules in `popupPolish.css` (because `liquidGlass.css` is PostCSS-scoped to `[data-v1-body]` via `v1-css-scope.js`) while keeping `liquidGlass.css` guards aligned. Note: live UI opt-in remains gated behind `LIQUID_GLASS_SUPPORTED = false` in `apps/web/src/hooks/useTheme.ts:26-27` (outside Lane B scope), so browser tests verify both opaque defaults and simulated attribute opt-in + platform/solid/high-contrast blocks.
3. **Unified Menu Density & `contextMenuFallback.ts` Sync (`contextMenuFallback.ts`, `ui/{menu,popover,select,combobox}.tsx`, `lift-entry.css`, `popupPolish.css`):**
   - Stripped all inline ad-hoc CSS and JS hover background/color mutations from `contextMenuFallback.ts` (retaining only dynamic `left`/`top` and rAF submenu `width`/`maxWidth`, plus `data-context-menu="true"` for `contextMenuPortal.ts`).
   - Emitted unified `data-slot` attributes (`menu-popup` / `menu-sub-content`, `menu-content`, `menu-separator`, `menu-label`, `menu-item` / `menu-sub-trigger` / `menu-radio-item`, `menu-item-label`, `menu-shortcut` / `menu-item-detail`) and presence-only `data-disabled`, `data-checked`, `data-popup-open`.
   - Added unscoped structural + visual rules for `[data-context-menu="true"]` in `popupPolish.css` so fallback menus remain fixed-positioned and identically styled both inside and outside `[data-v1]`.
   - Upgraded `[data-slot="kbd"]`, `[data-slot="menu-shortcut"]`, and `[data-slot="command-shortcut"]` from `11px` to `12px` (`INV-07`).
4. **Thread Context Menu Compression `21 -> 11` (`sidebar/threadMenu.ts` + focused tests):**
   - Reorganized `arrangeThreadMenu` + `withSectionItem` into 4 groups (max 11 top-level items):
     - `State` (4): `pin`/`unpin`, `settle`/`unsettle`, `snooze`/`unsnooze`, `rename`
     - `Work` (2): `fork`/`fork:current`, `pop-out`
     - `Organise` (3): `move` (`Move▸` merging `top-menu`, `thread-section:menu`, `move-under-thread`, `move-to-top-level` with separator transfer), `copy` (`Copy▸`), `more` (`More▸` always last: `find`, `new-thread-on-branch`, `clear-session`, `regenerate-title`, `mark-unread`, `filter-by-project`, `auto-settle`, `project-settings`, plus any unplaced v1 action)
     - `Lifecycle` (2): `archive`, `delete`
   - Wired `clearSession` in `openSidebarThreadMenu` via `hostClient.command({ type: "clear_session", ... })` and added `"clear-session"` to `REMOTE_ACTIONS`/`FORWARDED_ACTIONS` for consistent remote-forwarding enforcement.
   - Updated the four affected test/e2e files (`pinnedThreadContextDrag.test.tsx`, `threadDisplayParent.browser.test.tsx`, `e2e/find-bar.spec.ts`, `e2e/sidebar-top-sections.spec.ts`) to enter `Move` / `More` before picking relocated items.

## Active Branches / SHAs

| Branch | Scope | Base SHA |
|---|---|---|
| `goat/931c56bc` | Wave 1 · Lane B (Phases 06 + 07 + 08) | `origin/goat/3246e04a` (`b1c1d8a38f83`) |

## Verification Proofs

Observed now on `goat/931c56bc` (stacked on `origin/goat/3246e04a` `b1c1d8a38f83`):
- `bash scripts/disk-preflight.sh` -> exit `0` (`disk-preflight: ok`, `dev-machine-check: ok`).
- `pnpm --filter @goat2/web exec vitest run --project unit src/sidebar/threadMenu.test.ts src/sidebar/threadMenu.open.test.ts src/sidebar/pinnedThreadContextDrag.test.tsx src/contextMenuFallback.iconColumn.test.ts src/desktop/threadPopouts.test.ts src/sidebar/sidebarParityBatch1.test.ts src/sidebar/sidebarBusyChildren.test.tsx src/components/ui/menu.ime.test.tsx src/threads/darkModeSurfaces.test.ts src/components/chat/ExpandedImageDialog.test.tsx` -> exit `0` (`10/10` test files, `78/78` tests passed).
- `pnpm --filter @goat2/web exec vitest run --project unit src/remainingHexTokens.test.ts src/singleHexTokens.test.ts src/lib/recessedPrecisionTokens.test.ts` -> exit `0` (`3/3` test files, `8/8` tests passed).
- `pnpm --filter @goat2/web exec vitest run --project browser src/popupPolish.browser.test.tsx src/appearance/osNativeDesign.browser.test.tsx src/components/ui/menu.ime.browser.test.tsx src/sidebar/threadDisplayParent.browser.test.tsx src/appearance/darkBrightness.browser.test.ts` -> exit `0` (`5/5` test files, `25/25` tests passed).
- `pnpm --filter @goat2/web typecheck` -> exit `0`.
- `node apps/web/scripts/check-web-flat.mjs` -> exit `0`.
- `pnpm --filter @goat2/web build` -> exit `0` (`vite v8.4.0`, `8961` modules transformed).
- `pnpm check:i18n` -> exit `0` (`9` languages, `11589` keys, `0` missing, `0` untranslatable `gt`, `0` new hardcoded UI strings).
- `node scripts/check-discipline.ts origin/goat/3246e04a HEAD` -> exit `0` (`0 finding(s)`).
- `pnpm check:ratchets` -> `0` regressions in any Lane B file; exited `1` solely due to a pre-existing base-branch regression in untouched `apps/web/src/appearancePaletteScope.ts` (`non-null-assertions: 11 / 0` from `b1c1d8a38f83`).
- Playwright Chromium Before vs After captures (`1440x900 @2x`, `/?fake=2R-1`, Light & Dark open Thread context menu + `More` submenu; static HTTP server & browser closed cleanly in `finally`, `0` page errors, `0` PNGs committed to git).
- Fresh parallel C-Gate diff reviews:
  - **Astra (`gpt-6.3-astra`, `full-access`):** `APPROVE` (`0` P0, `0` P1, `3` P2).
  - **Opus (`anthropic/claude-opus-5-5`, `full-access`):** `APPROVE` (`0` P0, `0` P1, `4` P2).

`NOT RUN:` Full Playwright E2E runner (`apps/web/e2e/find-bar.spec.ts`, `apps/web/e2e/sidebar-top-sections.spec.ts` — updated and typechecked; full E2E runs in `ci:web`), full `pnpm --filter @goat2/web test` repo sweep (18 targeted unit + browser suites ran above; full `ci:web` runs on PR), `cargo test` / `cargo check` (zero Rust files touched), `apps/mobile` Release Hermes iOS Simulator build (zero `apps/mobile` files touched), live Electron Liquid Glass runtime toggle (`LIQUID_GLASS_SUPPORTED = false` in `apps/web/src/hooks/useTheme.ts:26-27`).

## Open Gaps

Non-blocking P2 follow-ups outside Lane B's exclusive write scope:

1. **P2 — Translate `Move` submenu label (`apps/web/src/sidebar/threadMenu.ts:646,659`):** Add `"sidebar.menu.move"` across all 9 locales in `apps/web/src/i18n/translations/*/sidebar.json` (out of Lane B write scope) and switch `label: "Move"` to `webT("sidebar.menu.move")`.
2. **P2 — Live Liquid Glass shell opt-in wiring (`apps/web/src/hooks/useTheme.ts:26-27`):** `LIQUID_GLASS_SUPPORTED` is `false` and no production hook currently writes `data-appearance-preset="liquid-glass"` / `data-liquid-glass` onto `<html>`; once enabled in a shell-owning lane, the guarded CSS rules in `popupPolish.css` activate automatically.
3. **P2 — Pre-existing base ratchet (`apps/web/src/appearancePaletteScope.ts:16,21,22,36`):** Base commit `b1c1d8a38f83` carries `11` non-null assertions in `appearancePaletteScope.ts` (outside Lane B scope); resolve on the base PR #6241 before landing the stack.
4. **P2 — Consolidate compact item radius token & generic button shadow transition (`apps/web/src/lift-entry.css:78`, `apps/web/src/popup/popupPolish.css:28`):** Narrow generic `[data-v1]` button `box-shadow` transition outside the popup section in a follow-up sweep (Phase 16/18) and wire `--goat2-overlay-radius-item-compact` (`6px`) onto compact menu density variants when introduced.
