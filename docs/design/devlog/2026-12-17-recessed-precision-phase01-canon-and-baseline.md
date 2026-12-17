# GOAT 2 Recessed Precision — Phase 01 Canon & Baseline

## Goal

Lock the single-source-of-truth design and motion canon for the **GOAT 2 "Recessed Precision"** 18-Phase overhaul on `origin/goat2`, resolve all six internal contradictions across [DESIGN.md](../../../DESIGN.md), [docs/MOTION.md](../../MOTION.md), and [AGENTS.md](../../../AGENTS.md), codify the 10 Design Invariants (`INV-01..INV-10`), Unified Seamless Obsidian 3D GOAT Bot + Grok spherical eye projection math, and **Live Orbs Sculpted Velvet Acoustic Sphere** specification, and establish reproducible Light/Dark web baseline captures and browser build proof before Phase 02+ implementation begins.

User-visible outcome of Phase 01: every subsequent Phase (02–18) derives deterministically from one contradiction-free specification with zero guesswork on shell geometry, palette tokens, typography floor, overlay opacity, bot rendering/motion, or Live Voice orbs.

## Baseline & Audit Evidence

- **Baseline commit:** `ec9365eff2d6b45ab1a2e9332b99297faf59c6d2` (`origin/goat2`, observed now via `git rev-parse HEAD` == `git rev-parse origin/goat2`).
- **Source design inputs (reported, 2026-12-17):** 18-Phase Master Patch Roadmap v6, Interactive Showroom v9, and Fable 5.2 GOAT 2 Visual & Component Patch Audit v1 (audited at `origin/goat2` `ef62e52a1ff`, confirming all implementation lanes must branch from `origin/goat2` rather than GOAT 1 `origin/dev`).
- **Pre-Build A-Gate Audits (reported, 2026-12-17):** Parallel read-only audits by Astra (`gpt-6.3-astra`) and Opus (`anthropic/claude-opus-5-5`) at `ec9365eff2d`, zero P0 blockers, all P1 items resolved in Phase 01 canon below.

### Observed Shipped Baseline (`origin/goat2` `ec9365eff2d`)

Measured directly in headless Playwright Chromium (`1440x900`, `deviceScaleFactor: 2`, `/?fake=2R-1`) and verified against source code:

| Surface / Metric | Observed Light Baseline | Observed Dark Baseline | Source / Evidence |
|---|---|---|---|
| `--surface-shell` | `#F5F5F5` | `#0E1117` | Observed live DOM + `apps/web/src/app.css` |
| `--surface-sidebar` | `#F8F8F9` | `#11151C` | Observed live DOM + `apps/web/src/app.css` |
| `--surface-well` | `#FFFFFF` | `#171B22` | Observed live DOM + `apps/web/src/app.css` |
| `--surface-code-well` | `#F7F7F8` | `#1F252F` | Observed live DOM + `apps/web/src/app.css` |
| `--surface-bevel-inner` (Composer) | `#FFFFFF` | `#1F252F` | Observed live DOM + `apps/web/src/app.css` |
| `--surface-popover` (L3 Overlay) | `#FFFFFF` | `#272D38` | Observed live DOM + `apps/web/src/app.css` |
| `--fg-primary` / `--fg-muted` / `--fg-faint` | `#111215` / `#595D66` / `#6B707A` | `#F1F2F4` / `#9EA3B0` / `#8E919C` | Observed live DOM |
| Root / Body Computed `fontSize` | `16px` / `16px` | `16px` / `16px` | Observed live DOM; contract `packages/contracts/src/settingsFontSizes.ts:9` (`DEFAULT_INTERFACE_FONT_SIZE = 16`) |
| Bottom merge-fade layer | Absent | Absent | Observed via `apps/web/src/ui-state/shellPolish.test.tsx:806,859,863` and `apps/web/src/threads/darkModeSurfaces.test.ts:161,169` |
| Visible sub-`12px` leaf text nodes (`INV-07` baseline) | Bot Home `11`, Threads `6`, Settings `3` | Bot Home `4`, Threads `6`, Settings `3` | Observed live DOM count on `/?fake=2R-1` |
| Active `backdrop-filter` count at rest (Default mode) | `0` | `0` | Observed live DOM on Bot Home / Threads / Settings |
| Web production bundle (`pnpm --filter @goat2/web build`) | Exit `0`, `8961` modules, `5.05s` | — | Observed now on `ec9365eff2d` |

### Stale Canon Lines Found & Resolved at `ec9365eff2d` (Observed)

| # | File & Line (`ec9365eff2d`) | Previous Conflicting Text | Phase 01 Resolution |
|---|---|---|---|
| 1 | `DESIGN.md:88,178,398` | Floating 4-corner `14px` well, `8px` right/bottom inset, 4-side rim, resize `54px/22px` & `14px/22px` | Flush-dock `0px` outer margin, left-only `14px` double bottom-left curve, `1px` top (`--well-rim-top`) & left (`--well-rim`), resize `54px/14px` & `14px/14px` |
| 2 | `AGENTS.md:330-331` | `--bottom-merge`, `#FAFAFA`, `96px` 3-pane bottom merge fade | Removed `--bottom-merge` & `96px` fade; locked flush-dock + concentric `Terminals` `14 - 6 = 8px` recessed tray |
| 3 | `DESIGN.md:71,87` | Dark L3 overlay `#202023` vs `#272D38` | Locked 100% opaque default `--surface-popover: #363940` (Liquid Glass opt-in only) |
| 4 | `DESIGN.md:65,83,247` | Dark composer `#0E0E10` vs `#1F252F` | Locked `--surface-bevel-inner` (`surfaceRaised`): `#2B2E35` Dark / `#FDFDFE` Light |
| 5 | `DESIGN.md:298,305,309,349` | Claimed `14px` as shipped while `settingsFontSizes.ts:9` is `16`; `h4-h6` `13.5px` | Documented `14px` desktop target (`13px` chrome, `15px` prose, `12px` floor, KO bold `>= 600`, `h1-h6` `20/17.5/15.5/14px`) while explicitly noting `ec9365eff2d` ships `16px` until Phase 02 |
| 6 | `docs/MOTION.md:3-46` | 2026-11-29 `FACE FINAL` flat fill + "head never moves" vs existing WAAPI body motion (`GoatBotFace.tsx:46-56`) and new 3D bot + Live Orbs direction | Amended canon: Unified Seamless Obsidian/Porcelain 3D GOAT Bot (`GOAT_BOT_UNIFIED_CONTOUR`, 0px stroke, zero medallion, 2D app icon/mark kept), Grok spherical eye projection (`λ₀=26°`, `R≈7.07`), subtle compositor body coupling, and Live Orbs Velvet Acoustic Sphere (Web 13 + Mobile 11 states) |

## Decisions

All decisions below were locked by the owner (2026-12-17) and verified numerically via Node sRGB relative-luminance calculation during Phase 01 A-Gate.

### 1. Six Resolved Canonical Conflicts

1. **Flush-Dock Shell + Double Bottom-Left `14px` Curve:** `0px` outer margin; 3-step tonal stepping Rail (`#F1F2F4`/`#0B0B0D`) -> Sidebar (`#F6F6F8`/`#101013`) -> Canvas (`#FBFCFD`/`#16171A`); preserved double bottom-left `14px` curve with matched wedge fill; zero bottom horizontal cut line on `Terminals` (`margin: 0 6px 6px; border-radius: 8px` = `14 - 6`).
2. **Zero Bottom Merge Fade:** `96px` fade overlay stays removed; bottom controls remain cleanly seated without translucent fade strips.
3. **100% Opaque Default Overlays:** Dark L3 `--surface-popover` locked to `#363940` (Light `#FFFFFF`, `backdrop-filter: none`); Liquid Glass translucency is strictly opt-in.
4. **Dark Composer Surface:** Locked to `#2B2E35` (`surfaceRaised`, Light `#FDFDFE`), replacing `#0E0E10` and `#1F252F`.
5. **Typography Scale & Korean Legibility:** Desktop UI base `14px` target (Phase 02 migration from `16px` in `packages/contracts/src/settingsFontSizes.ts:9`), chrome/menu `13px`, chat prose `15px`, `12px` hard floor everywhere (`INV-07`), Korean bold `>= 600`, mobile composer input `max(16px, 1em)`.
6. **FACE FINAL Amendment (`FE-GRADIENT-02` Avatar/Orb Exemption):** Static radial SVG/CSS velvet form-light (zero CSS `filter`, zero outer border stroke, zero medallion backing) permitted strictly on Unified 3D GOAT Bot (`>= 28px`) and Live Voice Sculpted Velvet Acoustic Sphere; subtle compositor body motion (`<= ±3.2°` tilt, `1 -> 1.015` breath) allowed alongside independent spherical eye projection; App Icon (`assets/goat2/app-icon-macos.svg`) and Brand Mark (`apps/mobile/assets/widget/GoatMark.svg`, `packages/shared/src/goatMark.ts`) stay strictly 2D.

### 2. Verified 6 Built-in Palettes (Reported Roadmap v6 Audit: 552/552 WCAG AA · 300/300 Mirror · 288/288 Mobile)

Core palette/surface/overlay pairs were independently recalculated now via Node sRGB WCAG 2.2 relative luminance across all 6 palettes × Light/Dark surfaces + `#363940` dark overlay (full 552/300/288 matrix counts are reported from the Roadmap v6 Astra contrast audit):

| Palette | Light `canvas` | Light `surface` | Light `surfaceRaised` | Light `accent` | Dark `canvas` | Dark `surface` | Dark `surfaceRaised` | Dark `accent` |
|---|---|---|---|---|---|---|---|---|
| **Stock (Default)** | `#FBFCFD` | `#EFF1F5` | `#FDFDFE` | `#115EA6` | `#16171A` | `#24262C` | `#2B2E35` | `#83C1FF` |
| **GOAT Chat** | `#FDFBFC` | `#F3EEF2` | `#FEFCFD` | `#9E315C` | `#19161A` | `#28242C` | `#302B34` | `#F3A1C5` |
| **Grove** | `#F9FCFA` | `#ECF2EE` | `#FCFEFD` | `#126847` | `#141916` | `#222924` | `#29322C` | `#80D6A1` |
| **Ocean** | `#F9FBFE` | `#ECF1F6` | `#FCFDFD` | `#105E9C` | `#14181D` | `#222831` | `#29303B` | `#84C5FF` |
| **Ember** | `#FDFBF9` | `#F4EFEB` | `#FEFDFC` | `#99421C` | `#1B1614` | `#2B2521` | `#342D28` | `#F8B08A` |
| **Iris** | `#FBFAFE` | `#F0EEF7` | `#FDFCFF` | `#6242A6` | `#18161E` | `#272431` | `#302C3A` | `#C1AFFF` |

Shared neutral chrome & verified ink floor:
- Chrome `#F1F2F4`/`#0B0B0D`, Sidebar `#F6F6F8`/`#101013`, Overlay `#FFFFFF`/`#363940`, Code well `#F5F6F8`/`#101114`, Row hover `#EAECF0`/`#1C1E23`, Row active `#FFFFFF`/`#2C3038`, Row selected `#E0E4EB`/`#23262D`.
- Ink: Primary `#15171B`/`#F1F2F5`, Secondary/Muted `#363E49`/`#BCC2CF`, Faint `#555E6B`/`#9BA3B3` (Light `#555E6B` supersedes Roadmap v6 draft `#5B6472` to raise `rowSelected` contrast from `4.69:1` to `5.15:1`; Dark `#9BA3B3` verified at **`4.561:1`** on `#363940` overlay — zero extra opacity allowed).
- Semantic signals: Danger `#B51D2B`/`#FF7B86` (`5.19:1` / `4.64:1` min), Success `#0F6D43`/`#6EE7B7` (`5.01:1` / `7.59:1` min), Warning `#9A4708`/`#FCD34D` (`5.02:1` / `8.02:1` min).
- Optical retina hairline: `@media (resolution >= 1.5x)` `0.5px` (`rgb(21 23 27 / 0.11)` Light / `rgb(255 255 255 / 0.11)` Dark).

### 3. Unified Seamless Obsidian 3D GOAT Bot & Grok Spherical Eye Math

Full specification locked in [docs/MOTION.md](../../MOTION.md) §1–§2:
- **Zero medallion circle backing** anywhere inside the app; **App Icon & Brand Mark stay 2D**.
- **Single union contour (`GOAT_BOT_UNIFIED_CONTOUR`)** on `viewBox="2 2 20 20"` merging dome + ears + horns with **0px outer border stroke** (`GOAT_BOT_HEAD_PATH` preserved for compatibility).
- **Material:** Light matte obsidian (`#0B0C0E` solid at `<= 20px`; radial velvet dome `#2B2D32` -> `#121316` -> `#08090B`/`#0A0B0D` + `6%` lower ambient sheen at `>= 28px`, white `#FFFFFF` eyes); Dark clean porcelain (`#F2F3F6` solid; radial `#FFFFFF` -> `#F1F2F5` -> `#D3D7E0` + `45%` sheen, `#0E1014` eyes). Zero CSS `filter`.
- **Unit-Sphere Eye Projection:** Resting eye centers `LEFT=(8.9, 12.4)`, `RIGHT=(15.1, 12.4)`, head center `(12, 12.4)`, locked base longitude **`λ₀ = 26°`**, effective sphere radius **`R = 3.1 / sin(26°) ≈ 7.07` SVG units**. Under horizontal gaze turn `Δψ`:
  - `Δx_i = R · (sin(λ_i0 + Δψ) - sin(λ_i0))` (smooth spherical convergence)
  - `scaleX_i = cos(λ_i0 + Δψ) / cos(λ₀)` (at `Δψ = ±24°`: near eye `~1.112×`, far eye `~0.715×`; at `±26°`: `1.113×` / `0.685×`)
- **Layer & Arbiter Contract:** Left and right eyes must render on independent compositor layers (`eye-l`, `eye-r`), `transform`/`opacity` only, single-owner WAAPI arbiter (`<= 1` moving face/runtime screen, ordered by `faceMotionStatePriority` before `FACE_MOTION_RANK`; picker/creation previews are the sole `alwaysAnimate` exception); mobile bot faces keep Native `Animated` + `useAppActive` (zero Reanimated infinite loops on bot faces).

### 4. Live Orbs Redesign Spec (Phase 01 Canon -> Phase 14 Build)

Full state matrix locked in [docs/MOTION.md](../../MOTION.md) §3 covering all 13 Web states (`apps/web/src/voice/liveVoiceStateMachine.ts:11-24`) and all 11 Mobile states including `consent` (`apps/mobile/src/features/voice-input/LivePresenceOrb.tsx:80-91`):
- Replaces 3-circle bullseye (`◎`) and dashed spinning SVG rings (`stroke-dasharray: 0.01 2`) with a **Sculpted Velvet Acoustic Sphere** sharing GOAT Bot's obsidian/porcelain material.
- States: calm breathing core (`listening`), soft outward concentric velvet ripple (`user_speaking`/`user`), harmonic inner acoustic bars/organic lobe modulation (`assistant_speaking`/`speaking`), single clean inner-rim orbital light sweep (`connecting`/`thinking`/`working`/`reconnecting`/`switching`), tactile contraction (`interrupted`), crisp glyph (`muted`/`error`/`setup_needed`), dimmed still (`ended`), static awaiting confirmation (`consent`).
- Preserves `450ms` silence-stop loop (`SILENCE_LEVEL = 0.02`, `SILENCE_STOP_MS = 450`, `WAKE_CHECK_MS = 120`, `METER_FRESH_MS = 200`), damped springs (`orbMotion.ts`), and full stillness under OS `prefers-reduced-motion: reduce`, `html[data-reduced-motion="true"]`, and mobile `animate === false`.

### 5. Ten Design Invariants (`INV-01..INV-10`)

| ID | Invariant | Target Phases |
|---|---|---|
| **INV-01** | Neutral Chrome (`FE-COLOR-RESTRAINT-01`): clickable controls stay achromatic; color only for data, focus, and live signals | P02, P05, P13, P16 |
| **INV-02** | Zero Side Accent Stripes (`FE-SIDE-ACCENT-01`): forbid `border-s-2` / `border-l-2` bars everywhere | P11, P15, P18 |
| **INV-03** | Zero Nested Pill Borders (`FE-PILL-NEST-01`): chips inside rounded containers use tonal fill only, no nested rim | P12, P14 |
| **INV-04** | Flush-Dock Shell + Matched Double Bottom-Left `14px` Curve: `0px` outer margin, 3-step Rail -> Sidebar -> Canvas + matched wedge | P03, P04 |
| **INV-05** | Concentric Radii (`inner = outer - padding`): menus `12/8` (`6` compact), `⌘K` `16/10`, composer `14/10`, `Terminals` `14 - 6 = 8`, mobile `24pt/28dp` | P04, P07, P12, P15 |
| **INV-06** | 100% Opaque Default Overlays: `backdrop-filter: none` by default on menus/popovers/dialogs/toasts (Liquid Glass opt-in only) | P06, P07 |
| **INV-07** | Bilingual Typography & `12px` Hard Floor: Korean stack in `--font-sans`, Korean bold `>= 600`, zero sub-`12px` text anywhere | P02, P16, P18 |
| **INV-08** | Clean 4-State Separation: `Needs you` (filled dot/accent) != `Running` (neutral 1Hz ring) != `Unread` (weight 600) != `Done` (calm check) | P05, P14, P15 |
| **INV-09** | Work-Log 6-Kind Micro-Glyphs: dedicated `14px/1.5px` set (zero `⌘`, zero `11.5px` horned mark, zero brain), `3px` mid-dot run dedupe | P09, P10 |
| **INV-10** | Zero-Regression Performance Gate: default blur `0`, `box-shadow` transitions `0`, global `will-change` `0`, zero Reanimated infinite loops on mobile bot faces (mobile orb transient sweeps strictly state-gated & cancelled on exit/`animate=false`), moving bot faces `<= 1`/runtime screen | P06, P13, P14, P16, P18 |

### 6. 18-Phase Master Patch Roadmap (`origin/goat2`)

| Phase | Scope | Depends On | Primary Write Scope | Release / Verification Gate |
|---|---|---|---|---|
| **01** | Canon Lock, Baseline Captures & Live Orbs Spec | — | `DESIGN.md`, `docs/MOTION.md`, `AGENTS.md`, this devlog | Zero doc contradictions, web build green, Light/Dark baseline captures attached to PR |
| **02** | Shared 61 Tokens & 6 Palettes | 01 | `packages/shared/src/themePalettes.ts`, `apps/web/src/{app.css,index.css,lift-entry.css}`, `apps/web/index.html`, `packages/contracts/src/settingsFontSizes.ts` | `themePalette.test.ts`, `darkModeContrast.browser.test.ts`, `themeBoot.test.ts` |
| **03** | Flush-Dock Shell & Double Bottom-Left Curve | 02 | `threads/ThreadFrame.tsx`, `paper/parts/2R-1.tsx`, `popout/SurfacePopoutChrome.tsx`, `app.css` | Matched wedge in `ThreadFrame` & `P.Frame` (Light/Dark), `0px` outer margin |
| **04** | Sidebar Bottom Finish (`Terminals` Tray) | 03 | `mux/mux.css`, `mux/SidebarTerminals.tsx`, `sidebar/sidebar.css` | Zero bottom horizontal cut lines, `14 - 6 = 8px` concentric tray |
| **05** | Sidebar Rows, Rail & 4-State Hooks | 03 | `SidebarThreadRow.tsx`, `sidebar.css`, `ThreadSidebarHeader.tsx`, `app/rail.tsx`, `RailThreadsButton.tsx`, `2R-1.tsx` | Single-rim 8px keycap, `data-row-status` 4-state separation |
| **06** | Opaque Default Overlays & Native/Glass Coexistence | 02 | `popup/popupPolish.css`, `lift-entry.css`, `appearance/liquidGlass.css`, `desktop/windowMaterial.css`, `dialog-styles.ts`, `toast.tsx` | `liquidGlass.browser.test.tsx`, `windowMaterial.browser.test.tsx`, `0%` default bleed-through |
| **07** | Unified Menu Density & Context Fallback | 06 | `contextMenuFallback.ts`, `ui/{menu,popover,select,combobox}.tsx`, `lift-entry.css` | Single token CSS for fallback & menus, `12/8(6)px` concentric, `13px` / `28-30px` rows |
| **08** | Thread Context Menu `21 -> 11` Restructure | 07 | `sidebar/threadMenu.ts`, v1 `threadActionMenu.logic.ts` + unit tests | 11 top-level rows in 4 groups (`State`, `Work`, `Organise`, `Lifecycle`), `More` last |
| **09** | Work-Log 6-Kind Micro-Glyphs | 02 | `TimelineToolActivityIcon.tsx`, `TimelineWorkEntryRow*.ts*`, `TimelineWorkGroupRows.tsx`, `index.css` | Zero `⌘`/horn/brain in timeline, `14px/1.5px` glyphs + `3px` mid-dot dedupe |
| **10** | Command Label Sanitization & Trailing Slot Alignment | 09 | `packages/goat2-client/src/work-log/commandLabel.ts`, `workEntryLabels.ts`, `TimelineWorkGroupRows.tsx`, `MessagesTimeline.commandLabels.test.ts` | Stripped `/bin/zsh -lc`, `in X` suffix, aligned trailing meta slot |
| **11** | Artifacts / `live-html` Kit + Cards & Markdown | 02, 09 | `packages/shared/src/htmlRender.ts`, `useHtmlRenderTheme.ts`, `HtmlRender*.tsx`, `mobile/src/lib/htmlRenderTheme.ts`, `ToolCallCard`, `ProposedPlanCard`, `HandoffCard`, `SecretRequestCard`, `ChatMarkdown`, `markdownAlertPresentations`, `DiffCommentAnnotation` | Synced `live-html`/`chart-json` tokens, zero `border-s-2` side stripes across all 8 sites |
| **12** | Composer Shoulder Alignment & Solid Card | 03, 06 | `ComposerSurface.tsx`, `ComposerBanner.tsx`, `ChatComposer.tsx`, `useComposerRestingTransition.ts` | Banner & card share `var(--well-radius)`, zero default stacked blur, `10px` recessed strip |
| **13** | Unified Seamless 3D GOAT Bot (Obsidian / Porcelain) | 02 | `packages/goat2-client/src/shared/botFaceHead.ts`, `packages/bot-face/src/shapes.ts`, `GoatBotFace.tsx` (web + mobile), `face/faceArt.ts` | `GOAT_BOT_UNIFIED_CONTOUR`, `0px` stroke, zero medallion, 2D app icon/brand mark preserved |
| **14** | Spherical Eye Convergence Motion & Live Orbs Redesign | 13 | `botFaceMotion.ts`, `botChatPolish.css`, `GoatBotFace.tsx`, `apps/web/src/voice/{LiveVoiceOrbCanvas.tsx,liveVoiceOrb.css,orbMotion.ts}`, `apps/mobile/src/features/voice-input/LivePresenceOrb.tsx` | Independent `eye-l`/`eye-r` (`cos(λ)/cos(λ₀)`), `<= 1` moving face/screen, Velvet Acoustic Sphere + `450ms` silence-stop |
| **15** | Mobile Full Surface (`24pt` iOS / `28dp` Android) | 02, 11, 13 | `apps/mobile/src/lib/{mobileTheme*,materialYouTheme,nativeComposerTheme}.ts`, `generated-uniwind-default-theme-variables.json`, `components/ui/*`, `features/threads/*`, `features/goat-bot/GoatBotFace.tsx` | `mobileTheme*.test.ts`, Native Animated preserved, Release Hermes iOS Simulator screenshot proof |
| **16** | Settings, `⌘K` & Shared Primitives Unification | 06, 07 | `providers/ui.tsx`, `ui/{grouped-card,button,input,select,command,alert,badge,empty}.tsx`, `settings/*.tsx` | Single `SettingsGroup`, zero global `will-change`, `12px` floor, neutral alerts |
| **17** | Right Panel, Secondary Destinations & `redesign:` Cleanup | 05, 16 | `DiffPanelShell`, `ThreadTerminalDrawer`, `board.css`, `inbox.css`, `DecisionInbox`, `FleetGraph`, `terminals.css`, `skeleton.tsx`, `RoomPanel.tsx`, `redesign:` cleanup | Zero sub-`12px` text, bounded/stepped loops only, `<Alert>` unified |
| **18** | CI Ratchets & Real-Device 60/120Hz Regression Proof | 01–17 | Lint/test ratchets, `darkModeContrast.browser.test.ts`, Web/Desktop/iOS/Android frame profiles | `60Hz <= 16.67ms`, `120Hz <= 8.33ms`, default blur `0`, `box-shadow` transitions `0` |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or Landed SHA (date) |
|---|---|---|---|
| `goat/5daf7799` | Phase 01 Canon Lane | `DESIGN.md`, `docs/MOTION.md`, `AGENTS.md`, Phase 01 devlog | Based on `origin/goat2` `ec9365eff2d` (2026-12-17) |

## Verification Proofs

Observed now on baseline `ec9365eff2d` + Phase 01 canon edits:
- `bash scripts/disk-preflight.sh` -> exit `0` (`disk-preflight: ok`, `dev-machine-check: ok`).
- `pnpm install --frozen-lockfile` -> exit `0` (`8.2s`).
- `pnpm --filter @goat2/web build` -> exit `0` (`vite v8.4.0`, `8961` modules transformed, built in `5.05s`).
- `pnpm check:ratchets` -> exit `0` (`12326` source files scanned, all ratchets pass).
- `node scripts/check-discipline.ts origin/goat2` -> exit `0` (`0 finding(s)`).
- Relative markdown link check across `DESIGN.md`, `docs/MOTION.md`, `AGENTS.md`, and this devlog -> exit `0` (`21` relative links resolved, `0` broken).
- Headless Playwright baseline capture (`1440x900` @ 2x, `/?fake=2R-1`, Light & Dark across Bot Home, Threads, Settings; Vite server terminated in `finally`, `pgrep -l vite` confirmed `0` lingering processes) -> exit `0`, 6 PNGs written to scratch only (never committed to git; upload to PR via `scripts/pr-evidence-upload.sh` happens in Step D once the PR exists) and DOM token/font/sub-12px metrics recorded above.
- Node sRGB WCAG 2.2 contrast recalculation across Stock + 5 palette core surfaces & `#363940` overlay -> Light `--fg-faint` `#555E6B` min `5.15:1` (`rowSelected`), Dark `--fg-faint` `#9BA3B3` min `4.56:1` (`#363940` overlay), Stock `--fg-on-primary` `17.94:1`/`16.03:1`, `--signal-needs` `6.44:1`/`5.19:1` Light and `9.42:1`/`6.08:1` Dark, `--signal-danger` `6.44:1`/`5.19:1` Light and `7.19:1`/`4.64:1` Dark (full 552/300/288 audit matrix is reported from Roadmap v6).
- Parallel C-Gate diff audits by Astra (`gpt-6.3-astra`) and Opus (`anthropic/claude-opus-5-5`) -> Opus `APPROVE` (0 P0/P1), Astra `REQUEST_CHANGES` (3 precision P1s + 3 P2s), all resolved prior to commit.

`NOT RUN:` `vp run check:changed` (repo uses `pnpm`, not `vite-plus`; `vp` reported `Task "check:changed" not found`), full 552/300/288 programmatic contrast suite (reported from Roadmap v6; core pairs recomputed above), `cargo test` / `cargo check` (docs-only Phase 01 diff touches zero Rust files), `apps/mobile` Release Hermes iOS Simulator build (no `apps/mobile` files modified in Phase 01; required in Phase 15), `darkModeContrast.browser.test.ts` (Phase 02 token migration), Electron native material probe (Phase 06), 60/120Hz device frame benchmarks (Phase 18), and Playwright darwin golden snapshot recapture (reference Mac only).

## Open Gaps

Ordered by severity (deferred intentionally out of Phase 01 write scope into their owning Phases):

1. **P1 — Out-of-scope stale reference docs (Phase 02):** `.agents/skills/goat2/references/design-system.md:17-26` (still mentions `--bottom-merge`, `#FAFAFA`, and `96px` fade; `design-system.md:4-5` defers authority to `DESIGN.md`) and `docs/DECISIONS.md:229` (still lists historical OLED dark `#0B0B0C` / `#0E0E10` composer / `96px` fade). Sync both in Phase 02 when tokens land.
2. **P1 — Contract font size default & palette migration (Phase 02):** `packages/contracts/src/settingsFontSizes.ts:9` ships `DEFAULT_INTERFACE_FONT_SIZE = 16` (`MIN_CODE_FONT_SIZE = 10`, `MIN_TERMINAL_FONT_SIZE = 8`), and `apps/web/src/app.css` still ships `#F5F5F5/#0E1117` tokens until Phase 02 migrates them.
3. **P1 — Independent eye layers for spherical projection (Phase 13–14):** `apps/web/src/components/goatBot/GoatBotFace.tsx:98-130` currently renders both eyes inside one `<span data-face-eyes>` wrapper; Phase 13–14 must split into `eye-l` / `eye-r` compositor layers alongside `GOAT_BOT_UNIFIED_CONTOUR`.
4. **P2 — Live Orbs web/mobile visual replacement & Reanimated audit (Phase 14):** `apps/web/src/voice/LiveVoiceOrbCanvas.tsx` and `apps/mobile/src/features/voice-input/LivePresenceOrb.tsx` currently draw the legacy 3-circle bullseye + dashed spinner, and `LivePresenceOrb.tsx:169` uses a state-gated `withRepeat(..., -1)` cancelled on exit/`animate=false`; Phase 14 replaces them with the Sculpted Velvet Acoustic Sphere while keeping the `450ms` silence-stop loop, state-gated cancellation, and all 13 Web + 11 Mobile states.
5. **P2 — Visible sub-`12px` leaf text nodes (Phase 16–17):** Observed `3–11` visible `<12px` leaf text nodes per screen in baseline captures (`/?fake=2R-1`); resolved across Phases 16–17 and locked by CI ratchet in Phase 18.
