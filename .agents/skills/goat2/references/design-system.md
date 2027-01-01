# Design system and UI invariants

Canonical specification: root [DESIGN.md](../../../../DESIGN.md), [MOTION.md](../../../../docs/MOTION.md), and
[DECISIONS.md](../../../../docs/DECISIONS.md). This module is the operational checklist for **GOAT 2 Recessed Precision**;
where it differs from `DESIGN.md` or `docs/MOTION.md`, those canonical documents win.

Read `DESIGN.md` and `docs/MOTION.md` before creating, changing, or reviewing anything under `apps/web/`,
`apps/desktop/`, `apps/mobile-ios/`, `apps/mobile-android/`, `packages/provider-icons/`, `packages/bot-face/`, `packages/goat2-client/`,
`packages/shared/`, or `crates/goat2-host-assets/` (Inline Visualize). New surfaces derive deterministically from the
specification; never invent local colors, radii, layouts, or interaction patterns.

## Ten Design Invariants (`INV-01..INV-10`)

| ID | Invariant | Binding Rule |
|---|---|---|
| **INV-01** | Neutral Chrome (`FE-COLOR-RESTRAINT-01`) | Clickable controls stay achromatic (`--fg-primary` / `--fg-on-primary`); color only in data, focus, links, bot/provider marks, and live signals (`--signal-needs`, `--signal-unread`, `--signal-danger`, telemetry `--signal-success`/`--signal-warning`, the Settings remote-machine frame `--settings-scope-remote-*`). |
| **INV-02** | Zero Side Accent Stripes (`FE-SIDE-ACCENT-01`) | Forbid `border-s-2` / `border-l-2` single-side colored bars everywhere (selected rows, callouts, diff comments, blockquotes, Inline Visualize). |
| **INV-03** | Zero Nested Pill Borders (`FE-PILL-NEST-01`) | Chips inside rounded containers (composer, cards, rows) use flat borderless rest state and tonal `:hover` fill only. |
| **INV-04** | Flush-Dock Shell & Double `14px` BL Curve | `0px` outer margin, 3-step Rail -> Sidebar -> Canvas tonal stepping, left-only `14px` arcs with matched bottom-left wedge fill (`[data-chat-column]`), zero bottom merge-fade overlay. |
| **INV-05** | Concentric Radii (`inner = outer - padding`) | Menus `12/8px` (`6px` compact), `⌘K` `16/10px`, composer `14/10px`, `Terminals` recessed tray `14 - 6 = 8px` (zero horizontal `border-top` cut line), mobile `24pt` (iOS) / `28dp` (Android). |
| **INV-06** | 100% Opaque Default Overlays | Menus, popovers, dialogs, toasts, and desktop windows stay 100% opaque by default (`--surface-popover`: `#FFFFFF` / `#363940`, `backdrop-filter: none`). Liquid Glass and Electron native macOS vibrancy / Windows Mica are strictly opt-in with zero stacked blur and `#0B0B0D`/`#F1F2F4` solid fallback. |
| **INV-07** | Bilingual Typography & `12px` Hard Floor | Korean sans stack (`"Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", "Malgun Gothic"`), Korean emphasis `>= 600`, weights `400/500/600` only, zero text below `12px` anywhere on desktop, mobile, or Inline Visualize. |
| **INV-08** | Clean 4-State Separation | `Needs you` (amber `--signal-needs` dot) != `Running` (neutral `80ms` / `12 × 30°` stepped ring) != `Unread` (blue `--signal-unread` dot; every title is `600`, `400` while running) != `Done` (clean idle row, no checkmark clutter); failed/done threads never use red/green status dots. |
| **INV-09** | Work-Log 6-Kind Micro-Glyphs | Dedicated `14px` / `1.5px` stroke 6-kind set (zero `⌘`, zero `11.5px` horned mark, zero anatomical brain), with `3px` mid-dot deduplication on consecutive same-kind rows. |
| **INV-10** | Zero-Regression Performance Gate | Default blur `0`, `box-shadow` transitions `0`, global `will-change` `0`, `<= 1` moving bot face per runtime screen, mobile bot faces use Native `Animated` (`0` Reanimated infinite loops), full `prefers-reduced-motion` + `html[data-reduced-motion="true"]` stillness. |

## GOAT Design Philosophy (`PHIL-01..PHIL-07`, `DESIGN.md` §1.3, owner-approved 2026-12-18)

`INV-01..INV-10` decide the material. These seven decide how controls are composed on it. Ask each review question for
every surface a change touches, on web, desktop and mobile alike.

| ID | Principle | Binding rule | Review question |
|---|---|---|---|
| **PHIL-01** | One Floating Hero, Zero Nested Pill Soup | Recess the outer tray and raise only the active working surface. No box-in-box, no pill-in-pill, no rule line under every row. Mark a chosen row once (selected fill, or a right `✓` on a flat menu row, never both). | Is exactly one thing raised, and is every choice marked once? |
| **PHIL-02** | Default Is Silent | Default states show nothing on rails, rows and headers (no `⚡` at `Standard`, icon-only permission control, `∞` only while Persistent, no `▁▃▅▇` bars, no boxed `[1M]` badges, no `Healthy`/`Enabled` on every row). One quiet monochrome indicator appears only on deviation. Security, approval, sign-in and failure states always show. | What does this surface show at all defaults? |
| **PHIL-03** | Tactile Monochrome | No yellow, blue or green to make a control louder. Emphasis from depth, concentric geometry and full-bodied ink fills that reach the rim at the maximum. No thin wireframe sliders, no low-opacity level bars. | Does it read in grayscale, and does the fill reach the rim at max? |
| **PHIL-04** | Invariant Silhouette | Popover, sheet, toolbar and button geometry never changes with option count, data or model (Haiku, no-reasoning models, empty lists, loading). Unavailable controls dim in place and say why. | Does anything move or resize when options change? |
| **PHIL-05** | One Control Grammar per Surface | Never mix switches, segmented pills and dropdowns in one bar, footer, popover or settings group. One primary control, one secondary grammar (`▾` dropdowns), overlapping toggles folded into stops (Claude `Ultracode` = top effort stop), optional controls in symmetric corner sub-cards. | How many control kinds share this group? |
| **PHIL-06** | Optical Rhythm Over Uniform Gaps | Fuse one phrase tightly (`⚡ · logo · model · effort`), leave room between action groups (phrase, mic, send). No single mechanical `gap`, no padding counted twice. | Are the groups visible from spacing alone? |
| **PHIL-07** | Same Soul, Native Geometry, Data Before Lists | Same tokens and ink everywhere. Desktop gets pointer geometry and a vertical fader, phone gets one 2-stage sheet, a horizontal dock and bottom thumb-zone controls. Never shrink desktop columns onto 390pt. Summaries and trend charts come before long lists (Usage `Daily tokens` above `By machine`). | Was this layout designed for its device, with the key number first? |

Shipped reference: the Wave 5E composer (`#6332`) in `apps/web/src/providers/` (`ModelChip.tsx`,
`ComposerEffortPopover.tsx`, `EffortSliders.tsx`, `ModelPickerPanel.tsx`, `composerControls.css`). Open findings
against these principles and their follow-up bundles: `docs/design/devlog/2026-12-18-goat-design-philosophy-full-audit.md`.

## Verified Six Palettes & Token Discipline (`DESIGN.md` §2.1–§2.2)

Consume semantic tokens only (`--surface-*`, `--fg-*`, `--border-*`, `--signal-*`, `--composer-float`, `--well-radius`,
`--well-rim-top`, `--hairline-width`). Zero raw hex, rgb, or arbitrary pixel literals in view code.

- **Shared Neutral Chrome & Surfaces (`FE-COLOR-RESTRAINT-01`):**
  - **Light:** Shell `#F1F2F4` -> Sidebar `#F6F6F8` -> Main Well `#FBFCFD`, Code Well `#F5F6F8`, Row Hover `#EAECF0`, Row Active `#FFFFFF`, Row Selected `#E0E4EB`, Opaque Overlay `#FFFFFF`; Ink Primary `#15171B`, Muted `#363E49`, Faint `#555E6B`; Danger `#B51D2B`, Success `#0F6D43`, Warning `#9A4708`.
  - **Dark:** Shell `#0B0B0D` -> Sidebar `#101013` -> Main Well `#16171A`, Code Well `#101114`, Row Hover `#1C1E23`, Row Active `#2C3038`, Row Selected `#23262D`, Opaque Overlay `#363940`; Ink Primary `#F1F2F5`, Muted `#BCC2CF`, Faint `#9BA3B3` (`4.56:1` on `#363940` — zero extra opacity); Danger `#FF7B86`, Success `#6EE7B7`, Warning `#FCD34D`.
- **Optical `0.5px` Retina Hairlines:** Declare `--hairline-width: 1px` default and `@media (resolution >= 1.5x) { --hairline-width: 0.5px; }` (`--border-subtle` `rgb(21 23 27 / 0.11)` Light / `rgb(255 255 255 / 0.11)` Dark).

| Palette | Light `canvas` | Light `surface` | Light `surfaceRaised` | Light `accent` | Dark `canvas` | Dark `surface` | Dark `surfaceRaised` | Dark `accent` |
|---|---|---|---|---|---|---|---|---|
| **Stock (Default)** | `#FBFCFD` | `#EFF1F5` | `#FDFDFE` | `#115EA6` | `#16171A` | `#24262C` | `#2B2E35` | `#83C1FF` |
| **GOAT Chat** | `#FDFBFC` | `#F3EEF2` | `#FEFCFD` | `#9E315C` | `#19161A` | `#28242C` | `#302B34` | `#F3A1C5` |
| **Grove** | `#F9FCFA` | `#ECF2EE` | `#FCFEFD` | `#126847` | `#141916` | `#222924` | `#29322C` | `#80D6A1` |
| **Ocean** | `#F9FBFE` | `#ECF1F6` | `#FCFDFD` | `#105E9C` | `#14181D` | `#222831` | `#29303B` | `#84C5FF` |
| **Ember** | `#FDFBF9` | `#F4EFEB` | `#FEFDFC` | `#99421C` | `#1B1614` | `#2B2521` | `#342D28` | `#F8B08A` |
| **Iris** | `#FBFAFE` | `#F0EEF7` | `#FDFCFF` | `#6242A6` | `#18161E` | `#272431` | `#302C3A` | `#C1AFFF` |

## Pre-edit checklist

1. **Preserve existing UX and control order.** Never reorder topbar chips (right 4-chip cluster), the `44px` rail,
   sidebar controls, composer footer controls, or keyboard shortcuts unless explicitly asked. Keep `origin/goat2`
   behavior and host calls intact.
2. **Flush-dock pane geometry and depth budget (`INV-04`, `INV-05`, `KEYCAP-DEPTH-01`).**
   - Sidebar and Main Well dock flush (`0px` outer margin) with left-only `14px` arcs (`border-top-left-radius: var(--well-radius, 14px); border-bottom-left-radius: var(--well-radius, 14px); border-top: 1px solid var(--well-rim-top); border-left: 1px solid var(--well-rim);`), never `border-bottom` or `border-right`, matched bottom-left wedge fill, zero bottom merge-fade overlay, and a concentric `14 - 6 = 8px` `Terminals` tray (`margin: 0 6px 6px`, zero horizontal cut line).
   - Active keycaps (`8px`) and the single-layer `14px` composer use a uniform 4-side `1px` border plus one interior `inset 0 1px 0 var(--bevel-highlight)` (`KEYCAP-DEPTH-01`); never stack two inset shadows. Agent prose, tool logs, resting rows, inner composer chips, and topbar icons stay flat and borderless.
3. **SVG, provider marks, and work-log iconography (`ICON-SYSTEM-01`, `ICON-PROVIDER-01`, `INV-09`).**
   - Unified `1.75px` stroke `currentColor` monochrome geometric UI SVGs (`1.5px` stroke geometric `›_` prompt SVG paths for terminal & work-log micro-glyphs); `@goat2/provider-icons` on every model/agent surface; `@goat2/bot-face` on every bot. **Zero AI-slop / weird SVGs** (`✨` Sparkles, `👻` Ghost, `🚀` Rocket, `🧠` anatomical Brain, `⌘` for terminal), zero 2-letter uppercase monograms, and zero emoji/ASCII icons.
   - Work-log timeline rows use the dedicated `14px` / `1.5px` stroke 6-kind micro-glyph set with `3px` mid-dot deduplication on consecutive same-kind rows (zero `⌘`, zero `11.5px` horned mark, zero anatomical brain).
4. **3D Bot Face (`docs/MOTION.md` §1–§2, `INV-10`).**
   - Still faces are plain SVG with a single union contour (`GOAT_BOT_UNIFIED_CONTOUR`, `0px` outer stroke, zero medallion circle backing, zero CSS `filter`): matte obsidian velvet in Light (`#0B0C0E` solid `<= 20px`; `#2B2D32 -> #121316 -> #08090B` radial + `6%` sheen `>= 28px`, `#FFFFFF` eyes) and clean porcelain in Dark (`#F2F3F6` solid; `#FFFFFF -> #F1F2F5 -> #D3D7E0` radial + `45%` sheen, `#0E1014` eyes).
   - **2D Brand Boundary:** App Icon (`assets/goat2/app-icon-macos.svg`) and Brand Mark (`packages/goat2-client/src/shared/goatMark.ts`) stay strictly **2D** — never 3D-fy them.
   - **Moving face:** the engine in `packages/bot-face/src/engine/` draws GOAT and all 16 member shapes on a canvas in a worker (`apps/web/src/face/face.worker.ts`). The head may turn all the way and the eyes lie on a ball. Never move a face with CSS or WAAPI, and never import `@goat2/bot-face/engine` on the page: still faces use `@goat2/bot-face/engine/still`.
   - **One moving face per screen:** state before place, then recency (`faceStage.ts`). A touched face goes first until 3 s after the last input. A run that has just failed shakes its head once. Picker and new-bot previews (`alwaysAnimate`) are the only exception.
   - **Never:** a z mark, a circle behind a face, a spinner beside one, a CSS `filter`, a React render per frame, or a frame while the engine rests, off screen, in a hidden tab or with reduced motion.
5. **Sculpted Velvet Acoustic Live Orbs (`docs/MOTION.md` §3).**
   - Replaces legacy 3-circle bullseye (`◎`) and dashed spinning rings across all **13 Web** and **11 Mobile** states (including `consent`) using GOAT Bot's obsidian/porcelain velvet sphere, soft concentric outward ripple (`user_speaking`), harmonic inner acoustic bars/lobe modulation (`assistant_speaking`), single clean `2px` inner-rim orbital sweep (`connecting`/`thinking`/`working`/`reconnecting`/`switching`), and crisp glyphs (`muted`/`error`/`setup_needed`).
   - Preserves Web's `450ms` silence-stop loop (`SILENCE_LEVEL = 0.02`, `SILENCE_STOP_MS = 450` + `springSettled`), offscreen `IntersectionObserver` pause gate (`data-orb-paused`, never pausing hands-free calls on 20s `data-motion-rest`), and full stillness under OS `prefers-reduced-motion: reduce`, `html[data-reduced-motion="true"]`, and mobile `animate === false`.
6. **Chrome, sidebar, composer, menus, Settings, and Memory IA.**
   - `40px` Topbar: `[● ● ●][◧][<][>]` beside traffic lights, `[GOAT logo SVG]` flush to the sidebar edge (no `GOAT` text, no topbar bell), lineless separation from `13px` breadcrumb, right 4-chip order frozen.
   - Threads Sidebar: `236px` default / `168px` min; Row 1 Search + Folder View; Row 2 `+ New chat` keycap + Activity View; `Pinned` before `Priority`; `12px` pinned 1-line truncated launch fold; bottom `Threads N ^` shelf; no fake `Recent`; strict 2-line row truncation (`ROW-TRUNCATE-01`); `80ms` discrete running spinner (`12` × `30°` steps = `960ms` full rotation, single shared timer, zero compositor layers).
   - Unified single-layer `14px` composer (`NEW-CHAT-MODEL-01` last-used model pre-selection) with the Wave 5E rail (`#6332`): `[+]` and an icon-only permission control on the left, then one fused `⚡ logo model effort` phrase (bolt only at Fast/Ultrafast, `∞` only while Persistent), the context ring, mic and send. 2-line description menus & pickers use a fixed `16px` left icon gutter, vertically aligned `13px` semibold Title + `12px` muted Description, a right checkmark (`✓`) only on flat menu rows (never on a row that already has a selected fill, `PHIL-01`), `12px`/`4px`/`8px` concentric geometry, one full-bodied concentric effort slider (`EffortSliders.tsx`; `EffortSegmentedControl` is retired), and `:focus-visible`-only focus rings (`#6276`).
   - Settings: 4 groups · 13 pages (including first-class `Fleet`, `Machines`, `Devices` under `System`), strict `max-width: 720px` single-column stack inside `<SettingsPageShell>` with `>` drill-down (`Providers`, `Memory & Storage`, `Fleet`, `Machines` keep their responsive layouts), universal `<- Back to [prev] (Esc)`, `?scopeMachine=` preserved, open TipTap 3 Live WYSIWYG Memory (no `B/I/H2` toolbar, no mode toggle).
   - Progressive Disclosure (`UX-STATE-01`, `#6278`): collapse raw technical lists / CLI paths / plugin hooks (`Providers > Hooks`, `Skills & MCP`, `Worktrees`, `Computer Use`, `Memory Prompt`) into 1-line summary rows by default, keeping raw paths inside `Details` (zero `break-all` orphan wraps) while always surfacing security/approval exceptions.
7. **Snappy motion, streaming stability, and content rendering.**
   - Pure CSS `:hover` (`0ms` enter / `90ms` leave), no `onMouseMove` React hover state; `55ms` intent delay on the sidebar seam only (`top: 54px; bottom: 14px` in Threads, `top: 14px; bottom: 14px` in frame sidebars); split dividers (`split/SplitDivider.tsx`) and pane rails answer at `0ms`.
   - `RENDER-STABILITY-01/02`: stable markdown block keys across stream end, no `opacity: 0` replay on code or finished blocks, `min-h-[28px]` Thinking slot, 2-frame pin-to-end with `300ms` load-older guard on bot send.
   - Unified `--surface-code-well` (`#F5F6F8` / `#101114`), WCAG AA Light/Dark syntax palettes on by default, `11–13%` AA diff washes, synced Web/Rust Inline Visualize bootstrap (`packages/goat2-client/runtime/shared/htmlRender.ts` <-> `crates/goat2-host-assets/src/assets/html_bootstrap.html`, `12px` floor, Korean sans stack, zero side-accent stripes).
   - Zero unwired `Planned` stubs on shipped surfaces; keep `pnpm check:ratchets` and `pnpm check:i18n` green.

## Mobile (`DESIGN.md` §10.2, Phase 15 Parity & Wave 3F Navigation)

The tokens, geometry and navigation rules bind `apps/mobile-ios` and `apps/mobile-android`. React Native names below refer to the
archived app (tag `archive-rn-mobile-legacy-20261223`).

- Shares all 6 Recessed Precision Light/Dark palettes, `INV-01..INV-10`, `12px` hard floor (`max(16px, 1em)` on composer input to prevent iOS auto-zoom), `#F1F2F4` / `#0B0B0D` floor with concentric **`24pt` (iOS) / `28dp` (Android)** cards (100% opaque default overlays, zero default blur), Unified 3D GOAT Bot on **Native `Animated`** (`useAppActive + focus + visible + !reducedMotion`, **0 Reanimated infinite loops on bot faces**), and Sculpted Velvet `LivePresenceOrb.tsx`.
- **Mobile Navigation Unification:** Single fixed native header (`Stack.Screen` / `AppBar`, iOS native + Android pinned) across every route, zero scrolling-away back buttons inside scroll views, `>= 44×44pt` (iOS) / `48×48dp` (Android) hit targets, and preserved native swipe-back plus unsaved/fullscreen exit guards.
- **iPad & Pre-iOS 26 (`<= 25`) Compatibility (Wave 4A):** Never rely on iOS 26 Liquid Glass, `UISplitViewController` columns, or floating `UITabBar` without an opaque Recessed Precision pre-26 fallback. On JS-split iPad (`!NativeWorkspaceModeContext`), center the opaque floating capsule tab bar across the right pane (never half-width `left: 0, width: listPaneWidth`) and hide it over pushed detail screens; keep `contentInsetAdjustmentBehavior="automatic"` in `ThreadNavigationSidebar` below stacked Search; bind opaque `--color-sheet-solid` headers on pre-26 sheets (`titleFontWeight="600"`); share `workspace.bottomClearance` across `Bots`/`Inbox`/`Library`/`Settings`; and enforce zero Swift `"sparkles"` and zero `.systemBlue` defaults across all iOS versions.
- **iOS V5 Sibling-Header Top-Inset Contract (Wave 4C):** Because iOS V5 (`createV5StackNavigator.ios.tsx`) renders `<V5StackHeader>` and `<NativeColumnContent>` as siblings even on `SOLID_HEADER_OPTIONS` (`headerTransparent: false`), every native-header screen body must have **one top-inset owner on iOS** (and `0` extra padding on Android or embedded hosts like `Library`/`HostMemory`/`Inbox`): single-scroll screens use `ScreenScrollView`/`NativeScrollView` + `contentInsetAdjustmentBehavior="automatic"` (never combining `automatic` with manual `headerHeight` `paddingTop`); fixed-top/composite/banner/error/denied/fallback screens wrap once in `NativeHeaderTopInset` (zeroing downstream top contexts) with inner scroll/web/source views set to `never`/`topInsetHandled`/`headerInsetTop={0}`; `Thread`/`GoatBot`/`Home` gate top clearance on actual iOS header overlap, never on `NATIVE_LIQUID_GLASS_SUPPORTED`. Locked across all 103 routes by `apps/mobile/src/navigation/nativeHeaderTopInset.test.ts`.
### Mobile interaction craft (`MOB-CRAFT-01..10`, `DESIGN.md` §10.2.1)

Check every iOS and Android screen a change touches, and keep both platforms the same.

| ID | Rule | Binding rule |
|---|---|---|
| **MOB-CRAFT-01** | Inputs Are Real | A control that looks like a text field is one. It takes focus where it stands and never opens a page to type in. Only the tab bar yields, and it leaves together with the keyboard, never on press, because a field that moves before the finger lifts loses the tap. Check it with a real tap. |
| **MOB-CRAFT-02** | One Input Mode | Search or Find and the composer never show together. Entering one hides the other and keeps its draft. |
| **MOB-CRAFT-03** | The Keyboard Gets Out of the Way | A tap outside the focused field and a drag into the keyboard close it, on every screen and sheet. Buttons, links and rows keep their tap, and a Korean syllable in progress is kept. iOS: `GoatOutsideTapDismissal` at the app root. Android: `clearFocusOnOutsideTouch()` at the app root and on every sheet with a field. A screen that manages its own keyboard says so with `ownsKeyboard()`. Scrolling never opens the keyboard, so Android does not use `imeNestedScroll`. |
| **MOB-CRAFT-04** | Search Never Moves the List | Search replaces the header in place or sits above the keyboard. The first row stays where it was. |
| **MOB-CRAFT-05** | Every Search Field Has an X | Clearing and leaving look different. With text, a filled X empties the field and keeps the keyboard. Focused and empty, a plain X that reads as closing the search leaves it. Use `GoatSearchClearButton` on both platforms. |
| **MOB-CRAFT-06** | One Sheet Header | One shared component per platform sets the title, the close button and the action, so no two sheets differ. GOAT's choice is a centered title, close on the leading side and at most one action on the trailing side. Neither Apple nor Material requires a centered title. On iOS a sheet is attached to the page, never to a section or row of a list: the keyboard moves those, and the sheet closes. |
| **MOB-CRAFT-07** | Two Trailing Actions at Most | A header shows at most two trailing controls, the `...` menu included. Everything else goes into that menu. This is GOAT's own rule and stricter than either platform's guidance. |
| **MOB-CRAFT-08** | Ask Once | A consent question names the real recipient and appears once for each computer and provider. Late names and loading states never ask again. A recipient that is really new always asks, and an agreement about an unknown provider never covers a named one. |
| **MOB-CRAFT-09** | New Chat Is the Chat | A new chat and an open one share the header, the composer and the canvas. The first send moves nothing. |
| **MOB-CRAFT-10** | Act Once | A double tap does what one tap does. An action that sends, creates or costs something ignores a repeat while the first one runs, and a page that is already on top is not opened again. Doing it again on purpose stays possible. |

- Every production change in the native apps shows the changed screen in Light and Dark from its head (see [pull requests](pull-requests.md) and [test-goat-mobile](../../test-goat-mobile/SKILL.md)).

## Done means

Rendered in Light and Dark and checked against `INV-01..INV-10`, the `PHIL-01..PHIL-07` review questions and, on mobile, `MOB-CRAFT-01..10`; `pnpm -r typecheck`, `pnpm check:ratchets`, and
`pnpm check:i18n` green; before/after screenshots on the PR.
