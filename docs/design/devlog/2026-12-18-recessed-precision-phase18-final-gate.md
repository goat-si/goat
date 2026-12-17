# GOAT 2 Recessed Precision — Phase 18: Final Integration Gate, Permanent CI Ratchets, Live Verification & Frame-Time Benchmark

## Goal

Lock in permanent automated CI regression guards for the **GOAT 2 Recessed Precision** design system (`INV-01..INV-10`, 6 verified Light/Dark palettes) after all 16 implementation PRs (`#6234`, `#6241`, `#6246`, `#6247`, `#6248`, `#6249`, `#6255`, `#6257`, `#6260`, `#6267`, `#6268`, `#6276`, `#6277`, `#6278`, `#6281`, `#6283`) landed on `origin/goat2` (`b9258632b17`), resolve the final integration regressions surfaced by the unified audit, run a live production-bundle multi-scene verification and frame-time benchmark in Playwright Chromium, and sign off `DESIGN.md` §11.

## Deliverables

1. **Permanent CI Ratchet (`recessed-precision-web-invariants`, `max: 0`):**
   - `scripts/lib/ratchet-recessed-precision.ts` + `scripts/lib/ratchet-recessed-precision.test.ts` wired into `scripts/lib/ratchets.ts`, `scripts/ratchets.json`, and `apps/web/src/lib/ratchets.test.ts`.
   - Independently enumerates all production `apps/web/src/**/*.{ts,tsx,css}` via `git ls-files` (covering CSS, lifted TSX, and `paper/parts/` files skipped by `isBudgetedFile`, excluding tests, `.d.ts`, and generated files). Uses TypeScript's real JSX AST comment scanner (`stripTsComments`) and a shrink-only per-file allowlist (`RECESSED_PRECISION_PAPER_ALLOWLIST`) for the 4 documented Paper board items (`1OXX-1.tsx` unmounted `QueueBanner`, `1NEM-1.tsx` unmounted `ThreadModelChip`, `2R-1.tsx` `RailBadge` 13px non-reading icon-corner count badge + unmounted `PinnedTile`).
   - Enforces zero regressions across `INV-02` (side accent stripes), `INV-06` (unguarded `backdrop-blur` / inline `backdropFilter: blur(...)` / CSS `backdrop-filter: blur(...)` outside positive opt-in Liquid Glass selector arms in `liquidGlass.css` and `popupPolish.css`, rejecting `:not(...)`, `="false"`, and comma-mixed arms), `INV-07` (`<12px` standalone/embedded CSS `font-size`, Tailwind `text-[<12px]`, and positive numeric/string inline `fontSize < 12`), `INV-09` (forbidden `solar.ghost`/`command`/`brain`/`rocket`/`stars` dot & bracket bindings in any `solar.generated` consumer), and `INV-10` (standing `will-change` in `ui/button.tsx` & `ui/dialog-styles.ts`, CSS `box-shadow`/`all` transitions, `ui/*.tsx` shadow transitions, and `timeline/rowVisibility.css` `content-visibility: auto`).

2. **Unified `origin/goat2` (`b9258632b17`) Integration Fixes:**
   - **INV-06 (Default Opaque Overlays):**
     - `apps/web/src/components/settings/KeybindingsSettings.tsx`: replaced translucent `bg-background/75 backdrop-blur-xs` overlay with opaque `bg-popover` status card (`data-when-parse-error-mask`), removed hidden underlying visual-editor buttons while `parseError` is active, and disabled header `Condition`/`Group` actions so pointer/keyboard interactions cannot overwrite an invalid draft (regression test in `apps/web/src/ShortcutsSettingsScreen.test.tsx`; documented as an adapted delta in `docs/PROVENANCE.md`).
     - `apps/web/src/preview/SpacesChip.tsx`: removed `backdrop-blur-sm`, replaced `bg-background/95` / `hover:bg-accent/80` with opaque `bg-popover` / `hover:bg-accent`, and raised status badge `text-[11px]` -> `text-xs`.
   - **INV-10 (Zero CSS / UI `box-shadow` & `transition-all` Transitions):**
     - Removed `box-shadow` transitions in `apps/web/src/bot-home/botHome.css`, `apps/web/src/bot-home/botSidebarHeader.css`, `apps/web/src/settings/routines/routines.css`, `apps/web/src/components/ui/{input-group.tsx,calendar.tsx,autocomplete.tsx,number-field.tsx,scroll-area.tsx}`, and narrowed `transition-all` in `apps/web/src/components/chat/ComposerPrimaryActions.tsx` to `transition-[background-color,color,opacity,scale]` (preserving Tailwind 4's `active:scale-[0.97]` animation; updated `docs/PROVENANCE.md`).
   - **INV-07 (Complete `<12px` Web Reading-Floor Cleanup):**
     - Raised all remaining `<12px` web reading literals (including embedded CSS `font-size: 11px !important` in `apps/web/src/components/diffs/StyledDiffCodeView.tsx:136,174`) to `12px` / `text-xs` across `apps/web/src/mux/mux.css`, `components/sidebar/SidebarThreadHeader.tsx`, `composer/{V1ThreadComposer.tsx,ComposerAttachmentStrip.tsx,ComposerSuggestionGhost.tsx,ComposerQueuedMessages.tsx,ComposerStashControls.tsx,composerStatusSheet.ts}`, `threads/ContextUsageRing.tsx` (`lineHeight: "16px"`), `components/ui/tooltip.tsx`, `popout/ThreadPopoutRoute.tsx`, `app/Workspace.tsx`, `agents/AgentsVirtualList.tsx`, `components/chat/ThreadAutomationsPanel.tsx`, `orchestration/ThreadGroupSections.tsx`, `device/{DeviceSettingsScreen.tsx,RemoteDeviceView.tsx}`, `updates/{DesktopAppRow.tsx,UpdateEverythingRows.tsx}`, `cua/{ComputerUseApprovalDock.tsx,ComputerUseEscStopNotice.tsx,ComputerUseStatusPill.tsx}`, and `components/RootErrorBoundary.tsx`. Documented the 13px circular rail icon-corner count pill `RailBadge` (`paper/parts/2R-1.tsx:213`, `8.5px`) alongside `--text-4xs`/`--text-5xs` as a non-reading indicator badge exception.
   - Updated stale comment in `apps/web/src/lib/themePaletteColors.ts`.

3. **Permanent Recessed Precision Regression Contract Suites:**
   - `apps/web/src/__tests__/recessedPrecisionGate.test.ts` (Node unit suite, runs on `ci:web`): guards `INV-02`, `INV-06`, `INV-07`, `INV-09`, `INV-10`, and 6-palette Light/Dark WCAG 2.2 AA (`768 / 768` pairs `>= 4.5:1`, 1:1 deep-equal sync between web `themePaletteColors.ts` and `@goat2/client/theme-palettes`).
   - `apps/web/src/__tests__/recessedPrecisionGate.browser.test.tsx` (Playwright Chromium browser suite, zero `performance.now()` or fixed-sleep timing assertions): verifies rendered `ThreadFrame` + overlays (`0` active `backdrop-filter`, `14px` left-only well corners, opaque `#FFFFFF` / `#363940`, Korean `--font-sans`, `>= 12px` computed font sizes), single-owner WAAPI bot face arbiter (`1` animating face across 3 simultaneous working faces, `0` via `setReducedMotion(true)`), and `LiveVoiceOrbCanvas` offscreen `IntersectionObserver` pause/resume gate.

4. **Final `DESIGN.md` §11 Sign-Off:**
   - Updated `DESIGN.md` status and §11 with all 16 merged PRs (`#6234`–`#6283`), Phase 18 permanent guards, live production measurements, and explicit `NOT RUN:` hardware boundaries.

## Integrated Production Bundle Verification & Frame-Time Measurements

Measured on the fresh production `@goat2/web` bundle (`pnpm --filter @goat2/web build`, served via `vite preview` in headless Playwright Chromium `1440×900 @2x` and `768×900` on macOS):

### Scene Invariant Audit (`0` console errors, `0` page errors across all scenes)

| Scene | Mode & Viewport | Active `backdrop-filter` | Bot Faces (Animating / Total) | Live Voice Orbs | Well Radii (TL/BL/TR/BR) | Horizontal Overflow |
|---|---|---:|---:|---:|---|---:|
| Bot Home (`/?fake=2R-1`) | Light `1440×900 @2x` | `0` | `1 / 10` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |
| Bot Home (`/?fake=2R-1`) | Dark `1440×900 @2x` | `0` | `1 / 10` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |
| Threads + Work-Log (`/?fake=v1-toolcalls`) | Light `1440×900 @2x` | `0` | `1 / 1` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |
| Threads Runtime Mode Menu / Details (`/?fake=v1-toolcalls`) | Light `1440×900 @2x` | `0` | `1 / 1` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |
| Threads + Model Picker & Effort (`/?fake=v1-toolcalls`) | Dark `1440×900 @2x` | `0` | `1 / 1` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |
| Threads Narrow Desktop (`/?fake=v1-toolcalls`) | Light & Dark `768×900 @2x` | `0` | `1 / 1` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |
| Active Live Voice Orb (`/?fake=v1-interrupted`, session triggered) | Dark `1440×900 @2x` | `0` | `1 / 1` | `1` (`paused: false`) | `14 / 14 / 0 / 0 px` | `0 px` |
| Settings `Providers > Hooks` (collapsed + expanded, `/?fake=codex-hooks`) | Light & Dark `1440×900 @2x` | `0` | `1 / 1` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |
| Settings `Appearance` (6 palettes, `/?fake=codex-hooks`) | Light & Dark `1440×900 @2x` | `0` | `1 / 1` | `0` | `14 / 14 / 0 / 0 px` | `0 px` |

### Idle Activity & Active Scroll Frame-Time Measurements (Informational Measurements, Not Wall-Clock Unit Gates)

- **Settled Idle rAF Activity (`2,000 ms` observation window after mount settle):**
  - Bot Home (`/?fake=2R-1`, Light): **`0`** rAF scheduled / **`0`** executed
  - Heavy Threads (`/?fake=many-threads`, Dark): **`0`** rAF scheduled / **`0`** executed
  - Long Thread (`/?fake=v1-minimap`, Dark): **`0`** rAF scheduled / **`0`** executed

- **Active Scroll Frame-Time (`120` rAF steps per run, headless Chromium locked 60Hz vsync):**

| Surface | Mode | Scroll Travel | Samples | `p50` | `p95` | `p99` | `max` | `> 16.67 ms` (60Hz quant.) | Missed 60Hz rAF (`>= 33.34 ms`) | `> 8.33 ms` (60Hz vsync) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Thread Timeline (`/?fake=v1-minimap`) | Dark | `743 px` (`0 -> 249 px`) | `120` | `16.70 ms` | `16.70 ms` | `16.80 ms` | `16.80 ms` | `74` | `0` | `120` |
| Thread Timeline (`/?fake=v1-minimap`) | Light | `498 px` (`0 -> 249 px`) | `120` | `16.70 ms` | `16.80 ms` | `16.80 ms` | `16.80 ms` | `73` | `0` | `120` |
| 140-Thread Sidebar (`/?fake=many-threads`) | Dark | `5,438 px` (`0 -> 2,742 px`) | `120` | `16.70 ms` | `16.70 ms` | `16.80 ms` | `16.80 ms` | `77` | `0` | `120` |
| Bot Chat Long Answer (`/?fake=bot-long-answer`) | Dark | `594 px` (`0 -> 199 px`) | `120` | `16.70 ms` | `16.80 ms` | `16.80 ms` | `16.80 ms` | `71` | `0` | `120` |

> **Measurement Note:** Headless Chromium locks `requestAnimationFrame` to 60Hz (`16.67 ms` period) with `0.1 ms` timestamp quantization (`16.6–16.8 ms` per nominal frame), so `71–77 / 120` frames register `16.7–16.8 ms` (`> 16.67 ms`) and `120 / 120` exceed `8.33 ms` while `0` frames exceed `17.0 ms` and `0` 60Hz main-thread rAF slots are missed. Note that `rAF` intervals measure main-thread callback scheduling cadence, not GPU compositor presentation drops. Physical 120Hz hardware pacing is explicitly listed under `NOT RUN`.

## A-Gate & C-Gate Reviews

- **Base SHA:** `origin/goat2` `b9258632b17`
- **Pre-Build Parallel Full-Access A-Gate (2026-12-18):**
  - **Astra (`gpt-6.3-astra`, `high`, `full-access`):** `CHANGES_REQUESTED` (0 P0, P1 items all resolved: independent `git ls-files` CSS + lifted-TSX ratchet discovery, opt-in Liquid Glass selector scoping inside `popupPolish.css`/`liquidGlass.css`, disabling header `Condition`/`Group` + replacing interactive visual editor during `KeybindingsSettings.tsx` parse error with pointer/keyboard test, `ui/input-group.tsx` & `ui/calendar.tsx` shadow transitions, composer `<12px` badges, opaque `SpacesChip.tsx` hover, `setReducedMotion` + distinct face-root counting, active Live Voice Orb verification + `768px` viewport, settled idle rAF + real scroll travel + exceedance vs dropped-frame reporting).
  - **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`):** `CHANGES_REQUESTED` (0 P0, 3 P1 + P2/P3 items all resolved: independent `git ls-files` discovery with CSS + lifted-TSX fixture tests, inline `backdropFilter` & `[backdrop-filter:blur(...)]` rules with `apps/web/src/paper/parts/` exclusion, complete `<12px` & `ui/*.tsx` shadow/`ComposerPrimaryActions.tsx` `transition-all` cleanup so `DESIGN.md` §11 is 100% true, multiline CSS declaration scanning, `solar["..."]` & `nodes.ts` INV-09 coverage, keeping `scripts/lib/ratchets.ts` `< 1000` lines, `docs/PROVENANCE.md` updates, `themePaletteColors.ts` comment sync, `ContextUsageRing.tsx` `16px` line height).
- **Post-Build Parallel Full-Access C-Gate (2026-12-18):**
  - **Round 1 on `38145b6816f`:**
    - **Astra (`gpt-6.3-astra`, `high`, `full-access`):** `CHANGES_REQUESTED` (0 P0, 2 P1) — caught CSS opt-in blur selector-arm bypasses (`:not(...)`, `="false"`, comma-mixed), embedded `11px !important` CSS in `apps/web/src/components/diffs/StyledDiffCodeView.tsx:136,174` + missing embedded CSS / string `fontSize` ratchet coverage, JSX apostrophe handling in `stripTsComments`, `SpacesChip.browser.test.tsx` upstream fix `#6284`, and devlog CI/rAF accuracy.
    - **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`):** `CHANGES_REQUESTED` (0 P0, 1 P1) — caught `paper/parts/` folder-wide exclusion hiding `RailBadge` (`paper/parts/2R-1.tsx:213`, `8.5px` icon-corner count badge), missing string `fontSize` ratchet coverage, `ComposerPrimaryActions.tsx:404` `transform` -> `scale` for Tailwind 4 `active:scale-[0.97]`, and `docs/PROVENANCE.md` entries for edited lifted files.
  - **Round 2 on `579dfb9fcc8` (after merging `origin/goat2` `8ae094d8499` / `#6284` and applying all Round 1 fixes):**
    - **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`):** **`APPROVE`** (0 P0, 0 P1; independently passed `node --test` 6/6, `check-discipline` 0, 23/23 unit, 4/4 Chromium browser gate, `pnpm check:ratchets` 0/0). Non-blocking P3s (stale allowlist lowering + JSX `{/* ... */}` blanking) applied in the final polish commit.
    - **Astra (`gpt-6.3-astra`, `high`, `full-access`):** Confirmed all Round 1 INV-07, `paper/parts/`, `SpacesChip.browser.test.tsx`, and discipline fixes (6/6 Node, 5/5 unit gate, 36/36 Chromium suites across 6 files), and caught 1 remaining P1 in `isPositiveOptInGlassArm` where mixed `:is([data-appearance-preset="liquid-glass"], .light)` / `:where([data-liquid-glass="true"], .dark)` wrappers fell back into raw text matching. Resolved in the final commit by extracting `:is()`/`:where()` wrappers via `extractPseudoWrappers` and recursively validating every branch without raw fallback (plus JSX `{/* ... */}` blanking and stale allowlist detection), proven by explicit negative fixtures in `scripts/lib/ratchet-recessed-precision.test.ts`.

## Verification Proofs (Fresh on Final Head)

- `bash scripts/disk-preflight.sh` -> exit `0` (`773 GB free`, `dev-machine-check: ok`).
- `node --test scripts/lib/ratchet-recessed-precision.test.ts` -> exit `0` (`6 / 6` tests passing, including negative bypass fixtures for `:not(...)`, `="false"`, comma-mixed, `:is()`/`:where()`-mixed blur, JSX apostrophes + `{/* ... */}`, embedded CSS & string `fontSize`, and missing `rowVisibility.css`).
- `pnpm --filter @goat2/web typecheck` -> exit `0`.
- `pnpm --filter @goat2/web build` -> exit `0`.
- `node apps/web/scripts/check-web-flat.mjs` -> exit `0` (`5930` files).
- `pnpm check:ratchets` -> exit `0` (`recessed-precision-web-invariants: 0 / 0`, `file-lines-over-1000: 0 / 0`, `web-components-dir-files: 711 / 711`).
- `pnpm check:i18n` -> exit `0` (`9` languages, `11648` keys, `0` missing, `0` problems, `0` hardcoded UI text).
- `pnpm lint:oxlint` -> exit `0` (`0` warnings, `0` errors).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit `0` (`0 finding(s)`).
- Unit suites (`vitest run --project unit`): `recessedPrecisionGate.test.ts` (5/5, `768/768` AA pairs), `ShortcutsSettingsScreen.test.tsx` (9/9), `ratchets.test.ts` (9/9), `recessedPrecisionTokens.test.ts` (4/4), `recessedPrecisionWave3c.test.tsx` (5/5), `wave3bRecessedPrecision.test.ts` (4/4), `recessedPrecisionPhase16_17.test.tsx` (5/5) -> `7 / 7` files, `41 / 41` tests passed.
- Chromium browser suites (`vitest run --project browser`): `recessedPrecisionGate.browser.test.tsx` (4/4), `SpacesChip.browser.test.tsx` (5/5), `darkBrightness.browser.test.ts` (1/1), `popupPolish.browser.test.tsx` (5/5), `recessedPrecisionArtifactsComposer.browser.test.tsx` (5/5), `LiveVoiceOrb.browser.test.tsx` (12/12) -> `6 / 6` files, `32 / 32` tests passed.
- Integrated production-bundle Playwright Chromium (`1440×900 @2x` & `768×900`) multi-scene live verification & `@2x` showcase screenshots uploaded via `scripts/pr-evidence-upload.sh` (`0` PNGs committed, scratch folder deleted).

`NOT RUN:` Physical 120Hz ProMotion display frame-pacing benchmark (headless Chromium locks rAF to 60Hz), compositor presentation-drop telemetry, physical Android device verification, `cargo check` / `cargo test` (zero Rust files touched), `apps/mobile` Release Hermes iOS Simulator build (zero `apps/mobile` files touched), full repo-wide Vitest browser & Playwright E2E sweeps (note: PR `ci:web` runs unit/typecheck/build, while targeted Chromium browser gate suites ran locally).
