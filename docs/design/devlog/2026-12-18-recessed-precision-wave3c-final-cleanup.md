# GOAT 2 Recessed Precision — Wave 3C: Central Solar Glyph Cleanup, Shared CSS & `redesign:` Cleanup, Wave 1 Micro-Gaps, Offscreen Orb Gate & Final Canon Sync

## Goal

Close all remaining web Recessed Precision cleanup items across central icon barrels, shared CSS, UI primitives, Wave 1 micro-gaps, offscreen Live Voice Orb motion gating, and repository-wide design canon & skills documentation without touching `apps/mobile/**` (owned by in-flight Wave 3F) or `crates/**`:

1. **Central Solar & Icon Weird-SVG Cleanup (`ICON-SYSTEM-01`, `INV-09`):**
   - Added hand-authored geometric nodes in `apps/web/src/components/solar/nodes.ts` keeping `solar.generated.ts` untouched and preserving the `web-components-dir-files` ratchet (`711 / 711`):
     - `TerminalIcon`: replaced `solar.command` (`⌘`) with crisp `1.5px` stroke `›_` prompt SVG paths (`TERMINAL_PROMPT_NODE`).
     - `BotIcon`: replaced `solar.ghost` (`👻`) with `1.75px` geometric rounded agent head (`BOT_GEOMETRIC_NODE`).
     - `BrainIcon`: replaced `solar.brain` (`🧠`) with `1.75px` concentric thought/memory ring + core dot (`BRAIN_GEOMETRIC_NODE`).
     - `RocketIcon`: replaced `solar.rocket` (`🚀`) with `solar.squareArrowRightUp`, and migrated `TurnThreadCards.tsx:129` (`via === "launch"`) to `ArrowUpRightIcon`.
     - `SparklesIcon`: replaced `solar.stars` (`✨`) with `1.75px` geometric facet node (`SPARKLES_GEOMETRIC_NODE`).
   - Replaced local weird SVGs in `apps/web/src/settings/memory/memoryIcons.tsx:104` (`SparklesIcon`) and `apps/web/src/help/helpIcons.tsx:54` (`BrainIcon`) with clean geometric concentric glyphs.

2. **Shared CSS, Primitives & Legacy `redesign:` / `redesignEnabled` Cleanup (`INV-02`, `INV-06`, `INV-07`, `INV-10`):**
   - `apps/web/src/app.css`: wired `var(--hairline-width, 1px)` (`0.5px` at `@media (resolution >= 1.5x)`) into structural dividers and control rims (`.fleet-analysis-threads`, `[data-host-shell]::after`, `.goat2-btn`, `.goat2-switch-pill`, `.goat2-input-field`, `.goat2-menu`, `.goat2-code-well`, `select`/`.goat2-select`); removed `box-shadow` transitions (`:679`, `:1218`, `:1305`); raised `11.5px -> 12px` (`:1167`, `:1183`, `:1274`).
   - `apps/web/src/index.css`: clamped reading tokens in `@theme inline` (`--text-sm`, `--text-xs`, `--text-2xs`, `--text-3xs`, `--text-work-log`, `--text-composer-control`, `--text-composer-control-sm`) and raw `<12px` `rem` rules (`:1719`, `:2447`, `:2466`, `:2571`) via `max(12px, ...)` so `>= 12px` holds cleanly at `12px`/`14px`/`16px` root sizes (`--text-4xs`/`--text-5xs` kept strictly for non-reading 12px icon-corner indicator badges); defaulted `@utility surface-glass`, `alert-glass`, `dialog-glass`, `dialog-backdrop` (neutral translucent scrim without blur), and `dropdown-glass` to `backdrop-filter: none` while keeping unscoped `apps/web/src/popup/popupPolish.css` as the sole opt-in Liquid Glass owner (adding `[data-v1] .surface-glass` to the opt-in block); removed dead `@keyframes live-tool-shine` / `@utility live-tool-shine` (and `apps/web/src/motion/motion.css:109`); removed `box-shadow` transitions on `.settings-slider` thumbs; replaced Markdown/Composer blockquote `border-inline-start: 2px` side stripe with recessed tonal container (`--surface-code-well`, `var(--hairline-width, 1px)` border, `10px` radius); gated `.fleet-graph` infinite animations on `@media (prefers-reduced-motion: no-preference)` and `.fleet-graph:not([data-paused]) svg:not([data-paused])` (never using top-level `html` in `v1-css-scope.js`-processed `index.css`), with unscoped `html[data-motion-rest="true"]` / `html[data-reduced-motion="true"]` Fleet stops in `apps/web/src/motion/motion.css`; removed dead `@custom-variant redesign` and `[data-redesign]` blocks.
   - `apps/web/src/lift-entry.css` & `apps/web/src/artifacts/artifacts.css`: removed `box-shadow` from `lift-entry.css:78` transition-property and clamped narrow table/artifact header sizes (`max(12px, ...)`). Preserved `apps/web/src/timeline/rowVisibility.css:10-12` (`content-visibility: auto`).
   - `apps/web/src/components/ui/{dialog-styles.ts,checkbox.tsx,switch.tsx,textarea.tsx,toggle.tsx,radio-group.tsx}`: removed `transition-all`, standing `will-change-transform`, and `box-shadow` transitions (`transition-shadow` -> `transition-colors`).
   - Removed all remaining dead `redesign:` Tailwind utility classes (retaining active base classes) and live `redesignEnabled` JS branches (retaining the active `true` branch) across `apps/web/src/**`, keeping `packages/contracts/src/settings.ts` storage compatibility intact and updating `apps/web/src/perf/buttonAdaptation.test.ts`.

3. **Wave 1 Micro-Gaps, Offscreen Orb Gate & `DEFAULT_INTERFACE_FONT_SIZE` Evaluation:**
   - `apps/web/src/components/sidebar/sidebarSpinner.ts`: aligned cadence to `1Hz` (`SIDEBAR_SPINNER_STEP_MS = 1000`, `SIDEBAR_SPINNER_STEPS = 8`, discrete `45°` shared-phase steps) and updated `apps/web/src/perf/threadsScreenSurfaces.browser.test.tsx` wait bounds (`1000ms -> 2500ms`) while preserving shared-phase and offscreen-stop proofs.
   - `apps/web/src/popout/SurfacePopoutChrome.tsx:201`: raised status pill `fontSize` `11.5 -> 12`.
   - `apps/web/src/surfaces.screens.types.ts:108`: added `"connecting"` to `V1BotFaceAt` `state` union (matching `BotFaceDrawing`'s `GoatBotFaceState`).
   - `apps/web/src/sidebar/threadMenu.ts:647,660` & `apps/web/src/components/chat/TimelineWorkEntryRow.tsx:549,656`: replaced hardcoded `"Move"` and `"in {commandDirectory}"` (both visible span and `aria-label`) with `sidebar.menu.move` and `timeline.workCommandDirectory` across all 9 locales (`en`, `de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `ru`, `zh`), updating `apps/web/src/timeline/timelineWorkEntryRowAdaptation.test.ts`.
   - `apps/web/src/voice/LiveVoiceOrbCanvas.tsx` & `apps/web/src/voice/liveVoiceOrb.css`: added `IntersectionObserver` offscreen pause gate toggling `data-orb-paused` (stopping rAF/wake timers and setting `animation-play-state: paused` on `.goat2-live-orb-core`/`.goat2-live-orb-ring` while offscreen; refreshing the audio meter latch on re-entry; never pausing hands-free calls on 20s `data-motion-rest`), with a Chromium regression test in `apps/web/src/voice/LiveVoiceOrb.browser.test.tsx`.
   - **`packages/contracts/src/settingsFontSizes.ts` (`DEFAULT_INTERFACE_FONT_SIZE`):** Evaluated per A-Gate (both Astra and Opus P1) and intentionally kept at `16` in Wave 3C — changing the contracts decoding default alters missing-field decode semantics for existing users (`settings.ts:351-352`) and shifts `rem`-scaled layout spacing outside web typography; with Wave 3C's `max(12px, ...)` reading-token clamps, `12px`/`14px`/`16px` root sizes all obey `INV-07` cleanly.

4. **Final Repo Design Canon & Skills Sync:**
   - Updated `DESIGN.md` (including §11 verified PR ledger `#6234`, `#6241`, `#6246`, `#6247`, `#6248`, `#6249`, `#6255`, `#6257`, `#6260`, `#6267`, `#6268`, `#6276`, `#6277`, `#6278`), `docs/MOTION.md`, `.agents/skills/goat2/references/design-system.md`, `.agents/skills/goat2/SKILL.md`, and `AGENTS.md` to codify zero AI-slop SVGs, 2-line description menus & `EffortSegmentedControl` & `:focus-visible`, Settings `UX-STATE-01` progressive disclosure, offscreen Live Voice Orb pause gate, and Mobile Navigation Unification.

## A-Gate & C-Gate Reviews

- **Base SHA:** `origin/goat2` `707b5cbb102`
- **Pre-Build Parallel Full-Access A-Gate (2026-12-18):**
  - **Astra (`gpt-6.3-astra`, `high`, `full-access`):** `CHANGES_REQUESTED` (0 P0, 3 P1) — caught `v1-css-scope.js:31-36` top-level `html` selector rewriting on `index.css` (resolved by keeping `.fleet-graph:not([data-paused])` in `index.css` and root/opt-in rules in unscoped `popupPolish.css`/`motion.css`), keeping `DEFAULT_INTERFACE_FONT_SIZE = 16` + clamping `--text-sm`/`artifacts.css:824`/`lift-entry.css:533`, `threadsScreenSurfaces.browser.test.tsx` `1000ms` timeout bounds for `1Hz` spinner, voice meter latch refresh on resume, and localizing `TimelineWorkEntryRow.tsx:549` `aria-label`.
  - **Opus (`anthropic/claude-opus-5-5`, `high`, `full-access`):** `CHANGES_REQUESTED` (0 P0, 6 P1) — independently confirmed `v1-css-scope.js` scoping, keeping `DEFAULT_INTERFACE_FONT_SIZE = 16`, preserving JS `redesignEnabled = true` branches while dropping dormant CSS `redesign:*` classes (`buttonAdaptation.test.ts` updated), keeping `--text-4xs`/`--text-5xs` unclamped for 12px icon-corner indicator badges, keeping hands-free Live Voice Orbs exempt from 20s `data-motion-rest`, matching `1.75px` Solar stroke weight in separate `geometricNodes.ts`, and updating `timelineWorkEntryRowAdaptation.test.ts`.
- **Post-Build Parallel Full-Access C-Gate:** pending (recorded below after C-Gate completes).

## Verification Proofs

- `bash scripts/disk-preflight.sh` -> exit `0` (`778 GB free`, `dev-machine-check: ok`).
- `pnpm --filter @goat2/web typecheck` -> exit `0`.
- `pnpm --filter @goat2/web build` -> exit `0` (`8949` modules transformed, built in `7.91s`).
- `node apps/web/scripts/check-web-flat.mjs` -> exit `0`.
- `pnpm check:i18n` -> exit `0` (`9` languages, `11640` keys, `0` missing, `0` problems, `0` hardcoded UI text).
- Unit suites (`13/13` files, `102/102` tests passed): `recessedPrecisionWave3c.test.tsx`, `recessedPrecisionTokens.test.ts`, `recessedPrecisionPhase16_17.test.tsx`, `narrowEntries.test.ts`, `buttonAdaptation.test.ts`, `timelineWorkEntryRowAdaptation.test.ts`, `catalogGroups.test.ts`, `catalogs.test.ts`, `remainingHexTokens.test.ts`, `threadMenu.test.ts`, `workLogPhase09_10.test.tsx`, `ModelChip.wave3d.test.tsx`, `typographySettings.test.tsx`, plus `pinnedThreadContextDrag.test.tsx`.
- Chromium browser suites (`8/8` files, `54/54` tests passed): `darkBrightness.browser.test.ts`, `LiveVoiceOrb.browser.test.tsx` (12/12 incl. offscreen pause/resume), `recessedPrecisionArtifactsComposer.browser.test.tsx`, `popupPolish.browser.test.tsx`, `threadsScreenSurfaces.browser.test.tsx`, `osNativeDesign.browser.test.tsx`, `threadDisplayParent.browser.test.tsx`, `face.browser.test.tsx`.
- Before vs After `@2x` Playwright screenshots (`1440×900`, Light & Dark, `0` page errors) captured for Threads (`/?fake=1NEM-1`), Bot Home (`/?fake=2R-1`), Settings (`/?fake=settings-appearance`), and Threads Terminal view.

`NOT RUN:` Full `pnpm --filter @goat2/web test` repo sweep and full Playwright E2E suite (runs in `ci:web` on PR), `cargo check` / `cargo test` (zero Rust files touched), `apps/mobile` Release Hermes iOS Simulator build (zero `apps/mobile` files touched).
