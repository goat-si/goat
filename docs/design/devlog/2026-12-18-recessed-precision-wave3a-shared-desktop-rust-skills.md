# GOAT 2 Recessed Precision — Wave 3A (Shared Palettes & Preview, Desktop Electron Material Policy, Rust `html_bootstrap.html` Parity, Repo Skills Sync)

## Goal

Complete **Wave 3A** of the GOAT 2 Recessed Precision overhaul on top of Phase 02 (`origin/goat/3246e04a`, `6ddcb582801`, PR #6241):
1. Sync shared palettes (`packages/goat2-client/src/shared/themePalettes.ts`) and preview swatch tokens (`packages/shared/src/themePreview.ts`) to the 6 verified Recessed Precision Light/Dark HEX palettes from `apps/web/src/lib/themePaletteColors.ts`.
2. Wire an opaque-default, strictly opt-in Electron native window material policy in `apps/desktop/src/**` (macOS vibrancy / Windows Mica gated strictly by explicit opt-in + OS capability + accessibility/safe-mode/fullscreen guards, zero stacked blur, solid `#0B0B0D`/`#F1F2F4` fallback, and `did-change-theme-color` repaint guard).
3. Align `crates/goat2-host-assets/src/assets/html_bootstrap.html` with Wave 2E's Recessed Precision `live-html` kit (`origin/goat/378b3846`, `1d802568401`, PR #6255): `#FBFCFD`/`#16171A` canvas, `#F5F6F8`/`#101114` code well, `#EFF1F5`/`#24262C` card well, `12px` typography floor across root + all declarations, Korean system sans stack, `0.5px` retina hairlines, neutral controls, zero side-accent stripes, separate dynamic override stylesheet (`goat-viz-theme-overrides`), and deferred head-time `fullscreen: true` sync.
4. Sync repository skill and agent references (`.agents/skills/goat2/references/design-system.md`, `.agents/skills/goat2/SKILL.md`, `.agents/skills/goat2/references/v1-lift.md`, `AGENTS.md`) to the full Recessed Precision canon without modifying `DESIGN.md` or `docs/MOTION.md`.

## Phase P — 4-Layer Vertical Wiring Table (Work Class: C3)

| Layer | Workstream 1 (Shared Palettes) | Workstream 2 (Desktop Material) | Workstream 3 (Rust HTML Bootstrap) | Workstream 4 (Skills & Canon Sync) |
|---|---|---|---|---|
| **1. Core / Pure Logic** | `packages/goat2-client/src/shared/themePalettes.ts` (compact `buildRecessedColors` quad builder: 6 verified HEX palettes × 2 modes × 61 roles = 732 roles) + `packages/shared/src/themePreview.ts` (derived directly from Stock palettes) | `apps/desktop/src/window/DesktopWindowMaterialPolicy.ts` (pure capability probe, fail-closed resolver matching GOAT 1 reason precedence, constructor options, per-window lifecycle controller) | `crates/goat2-host-assets/src/assets/html_bootstrap.html` (static `#goat-viz-theme` base + `#goat-viz-theme-overrides` dynamic layer, `12px` floor, Korean sans, `0.5px` hairlines, deferred `pendingFullscreen`) | `.agents/skills/goat2/references/design-system.md` (`INV-01..10`, 6 palettes, 3D bot math, Velvet Orbs, mobile Phase 15 parity) |
| **2. Contract / Seam** | `packages/shared/src/themePalettes.ts` re-export parity (`@goat2/client/theme-palettes` -> `@goat2/shared/themePalettes`) | Exact literal parity with `packages/contracts/src/desktopWindowMaterial.ts` (`none`/`macos-glass`/`windows-mica`, reasons), zero runtime Effect/contracts import in desktop boot chunk | `crates/goat2-host-assets/src/html_render/mod.rs` (`BOOTSTRAP` const, `bootstrap_shell()`, `prepare()`) | `.agents/skills/goat2/SKILL.md`, `.agents/skills/goat2/references/v1-lift.md` |
| **3. App / Wiring** | Shared SSOT ready for Wave 3C to collapse `apps/web/src/lib/themePaletteColors.ts`, `ThemePreviewCircles.tsx`, and `apps/mobile/src/lib/mobileThemePaletteColors.ts` to re-exports (merge-order dependency: land after PR #6260) | Wired into `apps/desktop/src/main.ts` (`createWindow` constructor options + per-window lifecycle hooks on `ready-to-show`, `enter-full-screen`, `leave-full-screen`, `nativeTheme.updated`, `closed`) and `apps/desktop/src/window/appWindowLifecycle.ts` (`shouldSyncBackgroundColor` guard so `did-change-theme-color` never repaints opaque backing over active vibrancy); full renderer IPC bridge (`preload.cts` + `apps/web`) deferred to Wave 3C / Web+Desktop material lane | Served to Web/Desktop/Mobile Visualize iframes via `goat2-host-assets` (paired with Wave 2E PR #6255 `1d802568401`) | `AGENTS.md` design/motion pointers (`DESIGN.md` + `docs/MOTION.md`) |
| **4. Tests / Proof** | `packages/goat2-client/src/shared/themePalettes.test.ts`, `packages/shared/src/themePalettes.test.ts`, `packages/shared/src/themePreview.test.ts`, coordinator-approved 4-line update in `apps/web/src/lib/recessedPrecisionTokens.test.ts:135-138` | `apps/desktop/src/window/DesktopWindowMaterialPolicy.test.ts`, `apps/desktop/src/window/appWindowLifecycle.test.ts`, `DesktopWindowAppearance.test.ts`, `bootBundle.test.ts`, `startupImportGraph.test.ts`, `ipcChannels.test.ts` | `cargo test -p goat2-host-assets`, `cargo clippy -p goat2-host-assets --all-targets`, Node VM runtime regression verification | Relative markdown link check, `pnpm check:ratchets`, `node scripts/check-discipline.ts` |

## Phase A — Parallel Full-Access A-Gate Audit Resolution

- **Astra (`gpt-6.3-astra`, `high`, `full-access`, `thr_e9e788f8117dd1fbba17b81eca3e742c`)**: `REQUEST_CHANGES` (0 P0, 3 P1, 3 P2, 1 P3)
- **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`, `thr_9433bbef042118cba63e4cf1dc26b89a`)**: `REQUEST_CHANGES` (0 P0, 4 P1, 4 P2)

### Resolutions Applied Before / During Phase B
1. **Shared palette boundary (`Astra P1-1`, `Opus P1-1`, `Opus P1-2`, `Astra P2-4`)**:
   - Coordinator granted a targeted 4-line scope exception on `apps/web/src/lib/recessedPrecisionTokens.test.ts:135-138` so `ci:web` asserts the synced `#fbfcfd`/`#16171a` values and passes on the exact head.
   - Coordinator confirmed merge order: PR #6260 (Phase 15 Mobile, `origin/goat/1ab1efd5`) merges into `goat2` BEFORE Wave 3A; Wave 3A leaves `apps/mobile/**` untouched and applies `ci:web` + `ci:rust` only.
   - `packages/goat2-client/src/shared/themePalettes.ts` shrunk from 955 lines to 285 lines using the compact `buildRecessedColors` quad builder matching `apps/web/src/lib/themePaletteColors.ts` byte-for-byte; `packages/shared/src/themePreview.ts` derives `STANDARD_THEME_PREVIEW_COLORS` directly from `GOAT_LIGHT_THEME_COLORS`/`GOAT_DARK_THEME_COLORS` with zero `!` non-null assertions. Wave 3C will collapse web/mobile duplicate tables into re-exports.
2. **Desktop Electron material lifecycle (`Astra P1-2`, `Opus P1-3`, `Opus P1-4`, `Opus P2-1`, `Astra P2-5`)**:
   - Added `createDesktopWindowMaterialController` with full per-window lifecycle (`revealed`, `fullscreen`, `reducedTransparency`, `highContrast`, `safeMode`, `native-failed` recovery to `getInitialWindowBackgroundColor`, Windows `syncTitleBarOverlay` restoration) and exact GOAT 1 reason precedence (`materialPolicy.ts:31-39 @ 916b5ccc1b2`).
   - Gated `apps/desktop/src/window/appWindowLifecycle.ts:40-51` (`did-change-theme-color`) via `shouldSyncBackgroundColor` so active macOS vibrancy is never repainted opaque.
   - Pure ASCII, zero Effect/contracts runtime imports, keeping `bootBundle.test.ts` (<= 200 KB), `startupImportGraph.test.ts`, and `audit-unwired-seams.ts` green.
   - Documented GOAT 1 parity delta: GOAT 1 (`916b5ccc1b2:materialPlatform.ts:53-83`) used `NSGlassEffectView` via `ffi-rs` on macOS 26+ arm64 and refused darwin in `materialPolicy.ts:13`; GOAT 2 uses Electron's native `setVibrancy("under-window")` (macOS 14+) and `setBackgroundMaterial("mica")` (Windows 11 22621+) with zero FFI and `allowCssBackdropBlur: false`. Full renderer IPC (`preload.cts` + `apps/web/src/desktop/DesktopWindowMaterialSync.tsx`) remains deferred to Wave 3C because `apps/web/**` is outside Wave 3A scope.
3. **Rust `html_bootstrap.html` theme override separation, head-time fullscreen & `12px` floor (`Astra P1-3`, `Astra P2-6`, `Opus P2-2`, `Opus P2-3`, `Opus P2-4`)**:
   - Kept static `#goat-viz-theme` (Light/Dark/HC/`0.5px` retina hairlines) intact and routed `applyTheme()` dynamic overrides to a separate `#goat-viz-theme-overrides` style tag (`html.dark:root,html.light:root{...}`, losing to `html.dark[data-high-contrast="true"]:root`).
   - Added `pendingFullscreen` deferred sync applied in `startObservers()` (`DOMContentLoaded`) so head-time `#goat-theme={"fullscreen":true}` is never dropped.
   - Applied `max(12px, ...)` across `html` and every sub-`1rem`/`1em` font-size declaration, updated `applyTheme` contrast/fallback colors (`#bcc2cf`/`#363e49`, `#f1f2f5`/`#15171b`), preserved `@media (pointer: coarse)` / `max(16px, 1rem)` spacing, and added programmatic Rust font-size floor + Node VM runtime tests.
4. **Skills & Canon Sync (`Astra P3-7`)**:
   - Synced `.agents/skills/goat2/references/design-system.md`, `.agents/skills/goat2/SKILL.md`, `.agents/skills/goat2/references/v1-lift.md`, and `AGENTS.md` to all `INV-01..10`, 6 palettes, `0.5px` hairlines, flush-dock double `14px` BL curve + `8px` `Terminals` tray, opaque-default overlays, 6 work-log micro-glyphs + `3px` mid-dot dedupe, 3D GOAT Bot (`λ₀=26°`, `R≈7.07`, 2D app icon/brand mark preserved), Velvet Live Orbs (Web 13 / Mobile 11 + `450ms` silence-stop), Korean `>= 600` + `12px` floor, and Mobile Phase 15 (`24pt`/`28dp`, Native `Animated` zero Reanimated infinite loops).

## Active Branches/SHAs

- Base: `origin/goat/3246e04a` (`625b6c08aef`; updated from `6ddcb582801`)
- Wave 2E parity reference: `origin/goat/378b3846` (`1d802568401`, PR #6255)
- Mobile decoupling reference: `origin/goat/1ab1efd5` (`fef8bdcce6d`, PR #6260 — merge BEFORE Wave 3A)
- Working branch: `goat/e90ee759`

## Phase C — Parallel Full-Access C-Gate Audit Resolution

- **Astra (`gpt-6.3-astra`, `high`, `full-access`, `thr_e9e788f8117dd1fbba17b81eca3e742c`)**: `REQUEST_CHANGES` (0 P0, 2 actionable runtime P1s + 1 deferred-IPC P1 + 1 P2)
- **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`, `thr_9433bbef042118cba63e4cf1dc26b89a`)**: `REQUEST_CHANGES` (0 P0, 1 P1, 3 P2)

### C-Gate Fixes Applied
1. **`packages/shared/src/themePreview.ts` runtime ESM/Metro fix (`Astra P1`, `Opus P2-3`)**:
   - Fixed runtime value import from `"./themePalettes.js"` -> `"./themePalettes.ts"` (verified directly via Node ESM runtime import and Vitest).
   - Preserved existing `THEME_PREVIEW_RENDER_SPECS` `baseTarget` values (`#ffffff` / `#09090b`) so mobile `ThemeAppearanceSection` preview blending remains consistent with PR #6260.
2. **`DesktopWindowMaterialPolicy.ts` cross-platform `prefersReducedTransparency` & safe fallback (`Astra P1`, `Opus P2-1`)**:
   - Updated `readReducedTransparency()` to check `nativeTheme.prefersReducedTransparency === true` first (cross-platform, matching GOAT 1 `ElectronTheme.ts:71 @ 916b5ccc1b2`), with `systemPreferences.getUserDefault("reduceTransparency", "boolean")` wrapped in `try/catch` so throwing OS defaults never abort `createWindow()`.
   - Added focused unit test in `DesktopWindowMaterialPolicy.test.ts` proving `prefersReducedTransparency` blocks vibrancy/Mica with `reason: "accessibility"` and survives throwing `getUserDefault`.
3. **`html_bootstrap.html` `--surface-*` mirroring & mode-only clear (`Opus P1`, `Astra P2`)**:
   - In `applyTheme()`, mirrored legacy incoming tokens (`--background` -> `--surface-canvas`, `--card` -> `--surface-card` & `--surface-card-raised`, `--code-background`/`--muted` -> `--surface-code-well`, `--popover` -> `--surface-overlay`) whenever a caller omits `--surface-*`, so Grove/Ember/Iris/Ocean/GOAT Chat/custom themes and pre-Wave-2E clients never get masked by static Stock `--surface-*` defaults.
   - Cleared `#goat-viz-theme-overrides` on mode-only switches (no `tokens`/`variables`) so stale opposite-mode overrides never leak across Light<->Dark toggles.
   - Added Rust assertions in `html_csp_and_fragment.rs` and verified via Node VM runtime test with Grove Dark partial push + mode-only flip.

## Verification Proofs

Observed fresh on working tree atop `origin/goat/3246e04a` (`625b6c08aef`):
- `bash scripts/disk-preflight.sh` -> exit `0` (`disk-preflight: ok`, `dev-machine-check: ok`).
- `pnpm --filter @goat2/client exec vitest run src/shared/themePalettes.test.ts` -> exit `0` (`2/2` tests passed, verifying all 6 palettes × Light/Dark × 61 roles & WCAG 2.2 AA `>= 4.5:1`; full `pnpm --filter @goat2/client test` also passed `269/269` files, `2552/2552` tests prior to fast-forward).
- `pnpm --filter @goat2/client typecheck` -> exit `0`.
- `pnpm --filter @goat2/shared exec vp test run src/themePalettes.test.ts src/themePreview.test.ts src/htmlRender.test.ts src/htmlRenderBridge.test.ts` -> exit `0` (`4/4` files, `53/53` tests passed, including direct Node ESM runtime import of `packages/shared/src/themePreview.ts`).
- `pnpm --filter @goat2/shared typecheck` -> exit `0`.
- `pnpm --filter @goat2/desktop typecheck` -> exit `0`.
- `node --test apps/desktop/src/window/DesktopWindowMaterialPolicy.test.ts apps/desktop/src/window/DesktopWindowAppearance.test.ts apps/desktop/src/window/appWindowLifecycle.test.ts apps/desktop/src/bootBundle.test.ts apps/desktop/src/startupImportGraph.test.ts apps/desktop/src/ipcChannels.test.ts` -> exit `0` (`43/43` tests passed, `apps/desktop/src/main.ts` = `998` lines `<= 1000`, boot bundle within `200 KB` budget, pure ASCII).
- `pnpm --filter @goat2/web exec vitest run src/lib/recessedPrecisionTokens.test.ts src/timeline/htmlRenderBootstrap.test.ts` -> exit `0` (`2/2` files, `7/7` tests passed).
- `pnpm --filter @goat2/web typecheck` -> exit `0`.
- `cargo test -p goat2-host-assets` -> exit `0` (`313/313` passed: `294` unit + `13` `html_csp_and_fragment` + `6` `write_gate`, `1` ignored; `0` `.dSYM` bundles).
- `cargo clippy -p goat2-host-assets --all-targets -- -D warnings` -> exit `0` (`0` warnings).
- `cargo fmt -p goat2-host-assets -- --check` -> exit `0`.
- `pnpm check:ratchets` -> exit `0` (`12420` source files scanned, `0` regressions, `ts-orphan-exports-and-stubs: 218/219`, `file-lines-over-1000: 0/0`, `non-null-assertions: 0/0`).
- `node scripts/check-discipline.ts origin/goat/3246e04a` -> exit `0` (`0 finding(s)`).
- `pnpm lint:oxlint` -> exit `0` (`0 warnings`, `0 errors` across `13086` files).
- `git diff --check` -> exit `0`.

`NOT RUN:` `apps/mobile/src/lib/mobileTheme.test.ts` & `mobileTheme.botBubbles.test.ts` on unmerged pre-#6260 base `625b6c08aef` (intentionally deferred by merge order: PR #6260 `fef8bdcce6d` decouples mobile onto `mobileThemePaletteColors.ts` and lands BEFORE Wave 3A; coordinator explicitly approved `ci:web` + `ci:rust` only without `ci:mobile` and forbade editing `apps/mobile/**`), full workspace `cargo test --workspace` (only `goat2-host-assets` touched), live macOS/Windows Electron GUI translucency visual launch (unit/controller tested; renderer IPC bridge deferred to Wave 3C), and mobile Release Hermes iOS Simulator boot (zero `apps/mobile/**` edits).

## Merge Order & Follow-Up Handoffs (Wave 3C)

- **Required merge order**: Merge PR #6241 (Phase 02) and PR #6260 (Phase 15 Mobile) onto `goat2` BEFORE merging Wave 3A. Pair with Wave 2E PR #6255 (`1d802568401`) for Web–Rust `htmlRender` parity.
- **Wave 3C cleanup**: Collapse `apps/web/src/lib/themePaletteColors.ts`, `apps/web/src/components/settings/ThemePreviewCircles.tsx`, and `apps/mobile/src/lib/mobileThemePaletteColors.ts` to re-export directly from `@goat2/client/theme-palettes` / `@goat2/shared/themePreview`, and wire desktop renderer-to-main window material IPC (`preload.cts` + `apps/web/src/desktop/DesktopWindowMaterialSync.tsx`) once `apps/web/**` is in scope.
