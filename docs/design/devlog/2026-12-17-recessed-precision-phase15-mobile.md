# Recessed Precision — Phase 15: Mobile Full-Surface Sync (Wave 2 · Lane F)

- **Date:** 2026-12-17
- **Branch:** `goat/1ab1efd5` (stacked on `origin/goat/3246e04a`, PR #6241 head `6ddcb5828018edd5ada39517993cea7ea316de27`)
- **Scope:** Exclusive `apps/mobile/**` + this devlog (zero edits to `packages/**`, `apps/web/**`, or `apps/desktop/**`)
- **Canon references:** `DESIGN.md` (§2.1, §2.2, §8.2, §10.2), `docs/MOTION.md` (§1–§3), `docs/internals/performance-regressions.md:151`, `docs/design/devlog/2026-12-17-recessed-precision-phase01-canon-and-baseline.md`

## Plan (P) — 4-Layer Vertical Wiring

1. **Mobile 5-Step Surface Scale & 6 Palettes (`INV-01`, `INV-04`, `INV-05`, `INV-06`)**
   - Mirror the verified Phase 01–02 Stock + 5 palettes (GOAT, GOAT Chat, Grove, Ocean, Ember, Iris) in a mobile-local module `apps/mobile/src/lib/mobileThemePaletteColors.ts` without touching shared packages.
   - Sync Light/Dark surfaces: chrome `#F1F2F4` / `#0B0B0D`, canvas `#FBFCFD` / `#16171A`, surface `#EFF1F5` / `#24262C`, raised `#FDFDFE` / `#2B2E35`, popover `#FFFFFF` / `#363940`; inks: primary `#15171B` / `#F1F2F5`, muted `#363E49` / `#BCC2CF`, faint `#555E6B` / `#9BA3B3`; semantic accents: online `#0F6D43` / `#6EE7B7`, attention `#9A4708` / `#FCD34D`.
   - Keep `ListSection` on `24pt` iOS / `28dp` Android continuous grouped cards (`MOBILE_SHAPE.group`) with `surfaceRaised` (Light) / `surface` (Dark) fills; keep `GoatBotMessageParts.tsx` free of one-sided accent stripes (`INV-02`).
   - Add solid `--color-popover` across `mobileTheme.ts`, `materialYouTheme.android.ts`, `htmlRenderTheme.ts`, `Dialog.android.tsx`, `MenuPopup.android.tsx`, `AndroidAnchoredMenu.tsx`, and Android config plugins (`withAndroidModernAlertDialog.cjs`, `withAndroidModernPopupMenu.cjs`), and regenerate Uniwind outputs.
2. **Zero Default iOS Blur 80 & Opaque Default Overlays (`INV-06`)**
   - Default `GlassSurface` and `GlassBackdrop` to `liquidGlass = false` (100% opaque popover/surface fill; Liquid Glass and `BlurView intensity={80}` strictly opt-in).
   - Flatten translucent fill overrides (`rgba(...)`, 4-digit `#RGBA`, 8-digit `#RRGGBBAA`) over `--color-screen` on both iOS and Android when opaque; remove `overflow: "hidden"` from the iOS shadow host while rounding the backdrop and opt-in `BlurView`.
3. **Unified Seamless 3D GOAT Bot on Native `Animated` (`docs/MOTION.md` §1–§2, `INV-10`)**
   - Create `apps/mobile/src/features/goat-bot/goatBotFace3d.ts` with `GOAT_BOT_UNIFIED_CONTOUR`, `GOAT_BOT_3D_MATERIAL`, split left/right eye art (`goatBotSplitHeadArt`, keeping mouth accent centered and sleep mark single), and spherical projection `projectSphericalEyeFrame` (`λ₀ = 26°`, `R = 3.1 / sin(26°)`, `scaleX = cos(λ) / cos(λ₀)`).
   - In `GoatBotFace.tsx`, keep flat `GOAT_BOT_HEAD_PATH` for `<= 20px` and render the borderless matte-obsidian (Light) / porcelain (Dark) static SVG `<RadialGradient>` dome for `> 20px` (0px stroke, zero CSS/SVG blur filter, zero medallion backing `bg-transparent` on drawn faces, L0 ground ellipse for `outerSize >= 56`).
   - Drive independent `goat-bot-eye-l` (`"34.5% 52%"`) and `goat-bot-eye-r` (`"65.5% 52%"`) `NativeAnimated.View` layers off the single existing `NativeAnimated.loop(..., { useNativeDriver: true })` gated by `useAppActive + focus + visible + !reduceMotion` — zero Reanimated infinite loops.
4. **Mobile `LivePresenceOrb` Velvet Acoustic Sphere & Work-Log `›_` Sync (`docs/MOTION.md` §3, `INV-09`)**
   - Replace flat bullseye + dashed spinner across all 11 states (`error`, `consent`, `connecting`, `reconnecting`, `muted`, `user`, `interrupted`, `speaking`, `working`, `thinking`, `listening`) in `LivePresenceOrb.tsx` using `VELVET_SPHERE_MATERIAL`, inner-rim orbital sweep (`r = 36.5`), user ripple, 4-bar harmonic equalizer + assistant `speakPhase` wave, tactile contraction on `interrupted`, and gentle `3.4s` breathing on `listening` — all halted cleanly on state exit, `animate = false`, reduced motion, or unmount.
   - Replace `brain`, `sparkles`, and squished `GoatWordmark` horn in `thread-work-log-icons.ts` & `thread-work-log.tsx` with 6 clean `14×14` `1.5px` stroke monochrome SVGs (`WorkLogMicroGlyph.tsx`: `command` `›_`, `thought` ring+dot, `fanout`, `file`, `diff` `±`, `search`), preserving `stop.fill`, `photo`, and surface icons; remove both work-log files from `SPARKLES_ALLOWLIST`.

## Audit (A-Gate) — Parallel Pre-Build Review

- **Astra (`gpt-6.3-astra`, high):** `CONCERNS` (0 P0, 4 P1) — flagged shared palette override gaps in `mobileTheme.ts` / `mobileThemeVariables.ts`, Android Material You & plugin translucent/card fallbacks, split-eye path duplication/mouth tearing if rendered naively, and test mock coverage for new `react-native-svg` primitives (`Defs`, `RadialGradient`, `LinearGradient`, `Stop`, `Ellipse`, `Rect`, `G`). Verified RN 0.88 `transformOrigin` percentage array support on both iOS Fabric and Android.
- **Opus (`anthropic/claude-opus-5-5`, high):** `CONCERNS` (1 P0, 5 P1) — flagged `@goat2/shared/themePalettes` closure holding old hex values (resolved via local `mobileThemePaletteColors.ts` seam mirroring `apps/web/src/lib/themePaletteColors.ts`), card contrast on chrome vs canvas floor, iOS translucent flattening in `GlassBackdrop`, Compose `--color-popover` need on Android, drawn-face transparent backing while preserving status ring/emoji circles, and 54-file `react-native-svg` mock inventory.
- All A-Gate P0/P1 findings were folded into the implementation before build.

## Build (B) & Post-Build Review (C-Gate)

### C-Gate Diff Reviews (Parallel)

- **Opus (`anthropic/claude-opus-5-5`, high):** `APPROVE` (0 P0, 0 P1). Noted fix-forward P2s: removing `as unknown as string` cast on `transformOrigin`, ring clearance on drawn faces with `signal.ring`, `overflow: "hidden"` on opt-in `BlurView`, `WorkLogMicroGlyph` color/highlight handling, and cross-app palette drift test (deferred since `apps/web` is outside lane scope).
- **Astra (`gpt-6.3-astra`, high):** `REQUEST_CHANGES` (0 P0, 3 P1, 3 P2):
  1. Translucent `#RGBA` / host-override bleed through `mobileTheme.ts` & `GlassBackdrop.tsx` -> **Fixed**: extended `flattenThemeColor` to parse 4-digit `#RGBA` and flattened opaque roles (`sheet`, `composerSurface`, `composerPanel`, `glassFallback`, `popover`, `header`) even when host custom colors supply alpha.
  2. `LivePresenceOrb` speaking wave tied only to local mic RMS -> **Fixed**: added continuous Reanimated `speakPhase` harmonic wave driving the 4 equalizer bars and subtle acoustic scale during `speaking` state (cancelled on state exit / `animate = false` / unmount), plus tightened orbital sweep arc radius to `r = 36.5` inside the `r = 37.8` recessed core.
  3. Android header/drawer mapping in `mobileThemeVariables.ts` -> **Intentional Material 3 pane separation** (pinned by `mobileThemeVariables.test.ts`; kept aligned with updated Recessed Precision tokens).
  - Addressed C-Gate P2s: removed `as unknown as string` cast on `transformOrigin`, kept `0.86` scale when `signal.ring !== null` for ear-tip clearance, added `overflow: "hidden"` on opt-in `BlurView`, and passed failure opacity into `WorkLogMicroGlyph`.

### Changed Files (100% `apps/mobile/**` + Devlog)

- **New:**
  - `apps/mobile/src/lib/mobileThemePaletteColors.ts`
  - `apps/mobile/src/features/goat-bot/goatBotFace3d.ts`
  - `apps/mobile/src/features/threads/WorkLogMicroGlyph.tsx`
  - `apps/mobile/src/features/voice-input/LivePresenceOrb.test.tsx`
  - `docs/design/devlog/2026-12-17-recessed-precision-phase15-mobile.md`
- **Modified (41 files under `apps/mobile/`):** theme runtime/variables/Material You/HTML render/host appearance, generated Uniwind CSS & JSON, Android dialog/popup plugins, `GlassBackdrop`, `GlassSurface`, `Dialog.android`, `MenuPopup.android`, `AndroidAnchoredMenu`, `GoatBotFace`, `LivePresenceOrb`, `thread-work-log-icons`, `thread-work-log`, `colorClassCoverage.test.ts`, and affected mobile unit/mock test suites.

## Verification Proofs (Fresh)

- `node apps/mobile/scripts/generate-uniwind-themes.mts --check` -> **PASS** (generated CSS & default JSON in sync)
- `pnpm --filter @goat/mobile typecheck` -> **PASS** (0 errors)
- Targeted `@goat/mobile` Vitest suite (23 test files covering theme palettes/variables/bubbles/host appearance, `GlassSurface.android`, `GoatBotFace` avatar & motion, `LiveOrb`, `LivePresenceOrb`, `threadActivityIcons`, `thread-work-log*`, `LiveVisualWebView`, `colorClassCoverage`, `generate-uniwind-themes`, `withAndroidModernPopupMenu`, `BotsTabScreen`, `MobileBotWork`, `composerChipPresentation`, `nativeReviewDiffAdapter`, `iphone-120fps-perf`, `modules/goat-thread-feed/contract.test.ts`) -> **PASS** (`23 passed (23)`, `258 passed (258)`)
- `pnpm check:ratchets` -> **PASS**
- `node scripts/check-discipline.ts origin/goat/3246e04a HEAD` -> **PASS** (0 findings)

### Release Hermes iOS Simulator Real-Boot Verification (`GOAT Dev iPhone`)

- Built Release Hermes `GOAT2Dev.app` for `iphonesimulator` (`xcodebuild -configuration Release -sdk iphonesimulator`, after compiling dev-channel `GoatPen.xcframework` and `goat-pen-rs` iOS artifacts) -> **BUILD SUCCEEDED**.
- Paired `GOAT Dev iPhone` to an isolated, seeded scratch GOAT Dev host via `scripts/mobile-paired-e2e.ts` (never touching real user data). App booted past splash into live UI with zero JS/Hermes errors.
- Inspected 9 real simulator screenshots across Light and Dark modes (uploaded to the PR body via `scripts/pr-evidence-upload.sh`, 0 PNGs committed to git):
  1. Priority Home (Light): recessed `#FBFCFD` canvas, opaque bottom dock pill, zero blur bleed.
  2. Thread Chat + Expanded Work-Log (Light): clean `#EFF1F5` user bubble, opaque composer pill, crisp monochrome `›_` / thought / file micro-glyphs.
  3. GOAT Bot Home (Light): 96px Unified Seamless 3D GOAT Bot matte-obsidian dome, zero medallion backing, zero seam, subtle L0 ground contact ellipse.
  4. Live Voice Consent Sheet (Light): Sculpted Velvet Acoustic Sphere (`LivePresenceOrb`), matte-obsidian dome with off-center sheen, zero bullseye/dashed spinner.
  5. Settings (Light): `24pt` continuous `#FDFDFE` grouped cards on recessed floor.
  6. Appearance Theme Picker (Dark): deep `#0B0B0D` chrome floor, `#24262C` cards, all 6 synced palettes (GOAT, GOAT Chat, Grove, Ocean, Ember, Iris).
  7. Settings (Dark): `24pt` continuous `#24262C` cards on `#16171A` canvas, opaque `#363940` tab bar pill.
  8. GOAT Bot Home (Dark): 96px Porcelain Unified Seamless 3D GOAT Bot dome with L0 ground ellipse, zero stroke/medallion.
  9. Thread Chat (Dark): `#16171A` canvas, `#24262C` user bubble, `#2B2E35` opaque composer and header pills.
- Simulator shut down (`xcrun simctl shutdown all`) and scratch paired-E2E host stopped cleanly after captures.

## NOT RUN

- Full `@goat/mobile` Vitest suite (all 1,184 test files) — deferred to `ci:mobile` CI job.
- Physical iOS device & Android emulator visual boot (Material You dynamic palette, Compose `MenuPopup.android` / `Dialog.android`).
- `ci:mobile` remote GitHub Actions workflow run (triggered after PR creation/label).
