# GOAT 2 Design Philosophy, System & IA Specification

> **Status:** Canonical UI Single Source of Truth — **Recessed Precision Canon (2026-12-18, Phase 18 Final Integration Gate Signed Off)** with the owner-approved GOAT Design Philosophy `PHIL-01..07` (§1.3, 2026-12-18); all 16 implementation PRs (`#6234`, `#6241`, `#6246`, `#6247`, `#6248`, `#6249`, `#6255`, `#6257`, `#6260`, `#6267`, `#6268`, `#6276`, `#6277`, `#6278`, `#6281`, `#6283`) are merged on `goat2` and locked by permanent CI ratchets and Phase 18 integration gates.
> **Applies to:** `apps/web/`, `apps/desktop/`, `packages/provider-icons/`, `packages/bot-face/`, `packages/goat2-client/`, `packages/shared/`, Inline Visualize Runtime (`crates/goat2-host-assets/`), `apps/mobile-ios/`, and `apps/mobile-android/`
> **Related:** [Motion & Live Orbs specification](docs/MOTION.md) · [Phase 01 Canon & 18-Phase Roadmap](docs/design/devlog/2026-12-17-recessed-precision-phase01-canon-and-baseline.md) · [Architecture & product decisions](docs/DECISIONS.md) · [Design skill reference](.agents/skills/goat2/references/design-system.md)

Every coding agent, designer, and reviewer touching GOAT 2 UI reads this document before modifying screens, chrome, styles, or navigation. New surfaces and components must derive deterministically from this specification rather than inventing local colors, radii, layouts, or interaction patterns.

---

## Start here

**GOAT is a quiet tool. It lights up only when it calls you.** Every rule below follows from that sentence.

| Surface | Variance | Motion | Density | Hero | Read |
|---|---|---|---|---|---|
| Desktop and web app | 3 | 2 | D8 | The composer | §1.3, §2 to §9 |
| Mobile apps | 3 | 2 | D4 | The question to answer | §1.3, §2, §10.2 |
| Website, trygoat.ai | 6 | 5 | D2 | GOAT and the night | [Website module](.agents/skills/goat2/references/site.md) and the site repository's own `DESIGN.md` |

Seven questions to ask of any screen, from §1.3.

1. Is exactly one thing raised? (`PHIL-01`)
2. What shows when everything is at its default? It should be nothing extra. (`PHIL-02`)
3. Does it read the same in grayscale? (`PHIL-03`)
4. Does anything move when the options change? (`PHIL-04`)
5. How many kinds of control share this group? (`PHIL-05`)
6. Are the groups visible from spacing alone? (`PHIL-06`)
7. Was it designed for this device, with the key number above the list? (`PHIL-07`)

Always true on every surface: amber marks what needs the person, blue marks unread work, keyboard focus and links. Security, approval, sign-in and
failure states are always shown. The site may use scenes driven by scrolling. The apps may not.

---

## 1. Philosophy: Recessed Precision / Layered Neutral

GOAT 2 is a high-density Agentic Development Environment (ADE) built for eight-hour sessions orchestrating multiple agents, threads, diffs, and machines — paired with a lightweight mobile companion. Its visual language is **Recessed Precision / Layered Neutral** (Tactile Instrument):

- **Identity:** Neutral Recessed Precision surfaces (Stock + 5 WCAG AA built-in palettes in Light and Dark; `§2.1–§2.2`) with whisper-close 3-step tonal stepping (Rail -> Sidebar -> Canvas), optical `0.5px` retina seams (`@media (resolution >= 1.5x)`), 100% opaque default overlays (Liquid Glass opt-in only), and selective tactile depth reserved strictly for active objects.
- **Dial Settings:**
  - `DESIGN_VARIANCE`: `3` (predictable, instrument-grade spatial stability across repeated daily workflows)
  - `MOTION_INTENSITY`: `2` (tool-class responsiveness; `scroll-driven = 0`; tactile pointer and state feedback only)
  - **Density:** Desktop `D8` (Developer Console) · Mobile `D4` (Productivity Companion)

### 1.1 Absolute Freeze Invariant (Control Order & Behavior Freeze)

Never alter the control arrangement, keyboard shortcuts, or host behavior of existing workspace chrome (composer footer, 40px topbar, 44px far-left rail, sidebars, right panel) unless explicitly requested. Preserve user muscle memory 100%; UI work concentrates on material depth, the docked left-rounded `14px` nested sheets with whisper-quiet idle rims and hover-reveal resize borders, pervasive SVG craft, typography density, snappy hover/streaming stability, content legibility, and unified IA.

### 1.2 Seven Core Principles

1. **Pure Monochrome Ink Primaries (`FE-COLOR-RESTRAINT-01`, `INV-01`):** Every primary interactive control (send button, primary CTA, active row, active tab/segment, toolbar icon, inline visualize control) uses pure theme-neutral ink (`--fg-primary` / `--fg-on-primary` or neutral tonal steps). Chromatic hue is permitted **only** for:
   - Live signals: Needs-you and Needs sign-in (`--signal-needs`, amber on desktop, web, iOS and Android), Unread (`--signal-unread`, `§2.2`) and Needs repair / Destructive (`--signal-danger`, `§2.2`). Failed and done thread states remain neutral ink/grey, never red/green.
   - Keyboard focus rings (`--goat2-focus-ring`) and prose hyperlinks (`--fg-link`).
   - Bot face avatars (`@goat2/bot-face`), real provider marks (`@goat2/provider-icons`), syntax/diff/chart data series (`--chart-1..6`), and explicit semantic telemetry/status badges (`--signal-success` / `--signal-warning` in Fleet machine health and explicit warning/success badges, plus `--signal-warning` on the context usage ring and its meter close to compaction, owner 2026-12-24; never thread completion/failure dots).
   - The Settings frame and bar for another machine (`--settings-scope-remote-rim`, `--settings-scope-remote-surface`, mixed from `--signal-warning`, §6.2; owner 2026-12-22). Controls inside the frame stay neutral.
2. **Pervasive Crisp SVG Iconography (`ICON-SYSTEM-01`, `ICON-PROVIDER-01`, `INV-09`):**
   - `ICON-SYSTEM-01`: All navigation items, Settings groups/pages, Memory tree nodes, Thread Details, `Priority` sort (`•••`) and clear-read (`≡✓`) controls, and toolbar actions use unified **`1.75px` stroke `currentColor` monochrome geometric SVGs** (`1.5px` stroke geometric `›_` prompt SVG paths for terminal and work-log micro-glyphs). **Zero AI-slop or weird SVGs anywhere** — forbid `✨` Sparkles, `👻` Ghost, `🚀` Rocket, `🧠` anatomical Brain, and `⌘` for terminal, as well as emoji, raw ASCII pseudo-glyphs (`›`, `▾`), or 2-letter uppercase project monograms (`[AS]`). Work-log timeline rows use a dedicated `14px` / `1.5px` stroke 6-kind micro-glyph set (`INV-09`; zero `⌘`, zero `11.5px` horned GOAT mark, zero anatomical brain, with `3px` mid-dot deduplication on consecutive same-kind rows).
   - `ICON-PROVIDER-01`: Every surface identifying a model or agent — desktop composer, mobile 1-line composer, sidebar thread rows, Usage quota rows, and model picker — must render the real **`@goat2/provider-icons`** SVG mark.
   - Every bot avatar renders with **`@goat2/bot-face`** / `GoatBotFace` — never initials, emoji, generic silhouettes, or medallion circle backings (`docs/MOTION.md`). **App Icon (`assets/goat2/app-icon-macos.svg`) and Brand Mark (`packages/goat2-client/src/shared/goatMark.ts`) stay strictly 2D** — do not 3D-fy them.
3. **Flush-Dock Left-Rounded `14px` Nested Sheets & Whisper-Quiet Hover-Reveal Rims (`WELL-DOCK-01`, `KEYCAP-DEPTH-01`, `INV-04`, `INV-05`, `INV-06`):**
   - 3-step shell-to-sidebar-to-well tonal hierarchy (`§2.1`): Light `#F1F2F4` outer rail/shell -> `#F6F6F8` secondary sidebar -> `#FBFCFD` docked workspace canvas; Dark `#0B0B0D` outer rail/shell -> `#101013` secondary sidebar -> `#16171A` docked workspace canvas. Zero outer floating moat (`margin: 0`).
   - Both `[data-card]` / `[data-workspace-bg]` (Sidebar sheet) and `[data-main-well]` (Primary workspace sheet) round ONLY their left corners (`border-top-left-radius: var(--well-radius); border-bottom-left-radius: var(--well-radius);`, `14px`), dock flush to the right and bottom window edges (`0px`), preserve the **double bottom-left `14px` curve** (matched bottom-left wedge fill via `[data-chat-column]` when sidebar is inline-open), and use whisper-quiet `1px` idle rims (`--well-rim` left, directional `--well-rim-top` top) with `overflow: clip` (zero `box-shadow`, zero `backdrop-filter`, zero bottom merge-fade overlay layer).
   - `Terminals` drawer at the sidebar bottom removes any full-width horizontal `border-top` cut line and renders as a **concentric recessed tray** (`margin: 0 6px 6px; border-radius: 8px`, obeying `14 - 6 = 8px`, `INV-05`).
   - All ephemeral overlays (menus, popovers, dialogs, toasts) are **100% opaque by default** (`--surface-popover`: `#FFFFFF` Light / `#363940` Dark, `backdrop-filter: none`); Liquid Glass translucency is strictly opt-in (`INV-06`).
   - Hovering, focusing, or dragging the sidebar resize handle (`top: 54px; bottom: 14px` in Threads, `top: 14px; bottom: 14px` in frame sidebars) sets `data-edge-hover="true"` directly on `[data-main-well]` (zero `:has()`, zero React re-renders) to smoothly illuminate the curved divider rim (`--well-rim-hover`) alongside the bounded `1.5px` resize rail.
   - Intact tactile keycap depth on active objects without clipped top edges.
4. **Zero Decorative Chrome (`FE-GRADIENT-02`, `FE-SIDE-ACCENT-01`, `FE-BORDER-SHADOW-01`, `FE-PILL-NEST-01`, `INV-02`, `INV-03`):**
   - No gradient washes or muddy drop shadows on opaque panels. **Avatar & Live Orb exemption:** static SVG/CSS spherical velvet form-light gradients (strictly zero CSS `filter`, zero outer border stroke) are permitted only on the Unified 3D GOAT Bot body (`>= 28px`) and the Live Voice Sculpted Velvet Acoustic Sphere (`docs/MOTION.md`).
   - No single-side colored accent stripes (`border-s-2` / `border-l-2` left bars) on selected rows, callouts, diff annotations, or blockquotes (`INV-02`).
   - No resting borders/backgrounds on inner composer chips or resting list rows (`INV-03`).
5. **Lineless Topbar Alignment & Frozen Chrome:** Topbar controls align cleanly with the sidebar boundary without vertical divider bars; right 4-chip order is frozen; no notification bell in the topbar.
6. **Tokens, Not Literals (`FE-COLOR-TOKEN-01`, `FE-COLOR-FALLBACK-01`):** Screens consume semantic/component CSS tokens only — zero hardcoded hex, rgb, or arbitrary pixel literals in view code. Define Hex fallbacks before `@supports (color: oklch(...))` declarations where OKLCH is used.
7. **Operate vs Configure Clarity (`IA-RULE-01`):** Daily operational workspaces (including the unified `Fleet` control center) live on the 44px Left Rail. Persistent policies, credentials, integrations, and host permissions live in Settings. Contextual creation/switching uses lightweight sheets or popovers.

### 1.3 GOAT Design Philosophy (`PHIL-01`..`PHIL-07`, Owner-Approved 2026-12-18)

The owner distilled these seven principles on 2026-12-18 from the desktop composer rounds (v1 to v23, Wave 5E `#6332`), the mobile model and effort picker (Wave 5F), the review of the vertical effort fader on real hardware, and the Usage screen (Wave 5H `#6339`). Sections §1.2 and §2–§3 decide the material (tokens, surfaces, radii, depth). These seven decide how controls are composed on that material. Both bind every UI change on desktop, web and mobile, and every review asks the question in the last column for each surface it touches.

| ID | Principle | Rule | Review question |
|---|---|---|---|
| `PHIL-01` | **One Floating Hero, Zero Nested Pill Soup** (선과 종이를 버리고 단 하나의 주인공만 띄운다) | Recess the outer tray quietly and raise only the single surface the person is working on. | Is exactly one thing raised here, and is every chosen row marked only once? |
| `PHIL-02` | **Default Is Silent** (기본값은 침묵한다) | Default and normal states show nothing on primary rails. A monochrome indicator appears only when the state deviates from the default. | What does this surface show when every setting is at its default? It should show nothing extra. |
| `PHIL-03` | **Tactile Monochrome** (색으로 소리치지 않고, 명암과 꽉 차는 촉감으로 말한다) | Emphasis comes from depth, concentric geometry and full-bodied monochrome ink fills. Color is kept for data series and genuine danger or status. | Would this control still read correctly in grayscale, and does its fill reach the rim at the maximum? |
| `PHIL-04` | **Invariant Silhouette** (옵션이 달라져도 그릇의 모양은 흔들리지 않는다) | The surface fixes popover, sheet and button geometry. Option count never does. Unavailable controls dim in place. | Does anything move or resize when the model, data or option count changes? |
| `PHIL-05` | **One Control Grammar per Surface** (한 표면에서는 하나의 조작 문법으로 통일한다) | One primary control per surface, secondary controls in one grammar, optional controls in symmetric floating corner sub-cards. | How many kinds of control (switch, segmented pill, dropdown, slider) share this bar or group? It should be one secondary kind. |
| `PHIL-06` | **Optical Rhythm Over Uniform Gaps** (간격도 정보량이다) | Fuse the parts of one phrase tightly and leave clear room between distinct action groups. | Can you see the groups from the spacing alone, with no padding counted twice? |
| `PHIL-07` | **Same Soul, Native Geometry — Data Before Lists** (같은 정신, 다른 기하학 — 목록보다 핵심 지표 먼저) | Keep the visual language identical and adapt geometry to pointer or thumb. Summaries and trend charts come before long lists. | Was this layout designed for its device, and does the key number or chart come before the list? |

#### `PHIL-01` One Floating Hero, Zero Nested Pill Soup

- Each screen raises one working surface: the composer card, the open picker's list card, the active keycap row. Its surroundings stay recessed and flat (§3.4 depth budget).
- A chosen row is marked once. Use the selected fill on lists and pickers, or a right `✓` on an otherwise flat menu row (§5.1), and never both on the same row.
- Never stack box-in-box or pill-in-pill (`INV-03`, §3.4 `NO 6`). A card inside a card, a bordered chip inside a bordered row, or a bordered segmented track inside a bordered panel all count.
- Never draw a rule line under every row and around every group so the screen reads like lined paper. Separate groups with space and one tonal step, and keep hairlines for real boundaries such as a table or a list that scrolls on its own.
- Reference: `apps/web/src/providers/ModelPickerPanel.tsx` (one raised list card on a recessed tray, no check marks, Wave 5E `#6332`).

#### `PHIL-02` Default Is Silent

- A primary rail, composer footer, row or header shows no indicator for a default value. Examples from the composer are no `⚡` at `Standard` speed, the permission control as its icon alone (no `Full access` text, no micro-dot), `∞` only while `Persistent` is on, no signal bar glyphs (`▁▃▅▇`) and no boxed badges such as `[1M]`.
- When a state deviates from its default, show one quiet monochrome indicator, for example the small neutral dot on the options corner (`data-effort-corner-dot` in `apps/web/src/providers/ComposerEffortPopover.tsx`).
- Lists follow the same rule. Labels such as `Healthy`, `Connected`, `Enabled` or `Default` repeated on every row are noise, so rows surface only the exceptions. This never hides security, approval, sign-in or failure states (`UX-STATE-01`), which always show.
- Reference: `apps/web/src/providers/ModelChip.tsx` (the rail shows the bolt only at `Fast` and `Ultrafast`, and `∞` replaces the effort label only while Persistent).

#### `PHIL-03` Tactile Monochrome & Full-Bodied Tactility

- Never use primary yellow, blue or green to make a control louder. Chromatic hue stays where §1.2 item 1 and §2.2 allow it: data series (`--chart-1..6`), live signals, danger, focus rings, links, and Fleet health telemetry.
- Build emphasis from depth (recessed track against raised card), from concentric pill geometry (`INV-05`), and from full-bodied monochrome ink. That means a light porcelain fill in Dark and a deep graphite fill in Light that reach 100% flush to the rim at the maximum stop, like a hardware fader or a Control Center slider.
- Never ship thin wireframe sliders (a hairline track with a floating knob) or murky low-opacity bars (an `opacity-40` fill or a `/20` tint standing in for a level).
- Reference: `apps/web/src/providers/EffortSliders.tsx` and `apps/web/src/providers/composerControls.css` (full-pill concentric effort fader).

#### `PHIL-04` Invariant Silhouette

- Width, height and every button coordinate of a popover, sheet, panel or toolbar stay the same when the person switches to a model with fewer options or none (for example Haiku or a model without reasoning), when a list becomes empty, or while data loads.
- Unavailable controls stay where they are, dimmed (`aria-disabled`, `--fg-faint`), with the reason in their tooltip or long-press. Empty lists keep their frame and show the empty-state line inside it.
- Reference: `apps/web/src/providers/ComposerControls.browser.test.tsx` (fixed silhouette across Opus, Haiku and thinking-switch models).

#### `PHIL-05` Unified Surface Grammar & Symmetrical Sub-cards

- Never mix switches, segmented pills and dropdowns inside one bar, footer, toolbar, popover or settings row group.
- Give the surface one primary control (for example the effort slider) and express every secondary choice in one grammar (for example monochrome `▾` dropdowns).
- Absorb a toggle that overlaps the primary control into a natural stop of it. Claude `Ultracode` is the top effort stop and has no switch of its own.
- Put optional controls into symmetric floating corner sub-cards (speed in the top-left corner, options in the top-right corner) that open above the card.
- A Settings page may use a switch on a yes/no row and a `▾` select on a choice row, because each row is its own surface. One row never carries two grammars, and a settings group never adds segmented pills beside them.
- Reference: `apps/web/src/providers/ComposerEffortPopover.tsx` and the dropdown footer of `apps/web/src/providers/ModelPickerPanel.tsx`.

#### `PHIL-06` Optical Rhythm Over Uniform Gaps

- Spacing tells the person which parts belong together. Fuse the parts of one phrase tightly (`⚡ · provider logo · model · effort` reads as one phrase), and leave clear breathing room between distinct action groups (the context and model phrase, then the microphone, then send).
- Never space every control with one mechanical `gap`, and never count padding twice (a container `gap` around buttons that already carry their own horizontal padding).
- Reference: the Wave 5E composer rail (`apps/web/src/providers/composerControls.css`, `#6332`).

#### `PHIL-07` Same Soul, Native Geometry — Data Before Lists

- Keep 100% of the visual language (tokens, monochrome ink, depth budget, glyphs) on every platform, and adapt geometry to the input. Desktop uses pointer geometry with a vertical scroll rail and a vertical fader. A phone uses one sheet that expands in two stages, a horizontal dock, and controls anchored in the bottom thumb zone.
- Never shrink a desktop multi-column layout onto a 390pt phone. Side-by-side columns become a pushed screen or a second sheet stage, and a hover action becomes a visible control or a long-press menu.
- On analytics and dashboard views, primary summaries and trend charts come before long, variable-length lists (Usage `Daily tokens` above `By machine`, Wave 5H `#6339`).

---

## 2. Four-Tier Surface Hierarchy & Exact Token Table

Every UI element maps to exactly one tier in the Surface Decision Tree:

```text
Surface role?
├─ 1. Outer Window Chrome & Secondary Navigation (44px Rail, 40px Topbar, 236px default / 168px min Sidebar)
│    └─ L0-Shell (--surface-shell, §2.1) + L0.5-Sidebar (--surface-sidebar, §2.1, 14px left-rounded, concentric 8px Terminals tray)
├─ 2. Right Inspector (292px Right Inspector)
│    └─ L0.5-Inspector: Calm secondary surface inside or beside the docked well
├─ 3. Primary Workspace (Threads, Bots, Fleet, Inbox, Pulls, Usage, Memory, Settings body)
│    ├─ Pane boundary ──► L1-Well: Flush-docked left-rounded 14px sheet (--surface-well, §2.1)
│    │                    1px top (--well-rim-top) & left (--well-rim) rim (illuminates on resize hover), 0px right/bottom inset, overflow: clip
│    └─ Internal prose / tool logs / settings body ──► L1-Flat: Open transparent canvas (no card boxing)
├─ 4. Direct Manipulation & Active Objects
│    ├─ Composer ──► L2-Card: Single-layer 20px tactile card (--surface-bevel-inner / surfaceRaised, §2.1)
│    │               Uniform 1px border + interior 1px top catchlight + subtle --composer-float
│    ├─ User Message Bubble ──► L2-Bubble: Neutral matte fill (--surface-user-bubble, 18px radius)
│    ├─ Primary Sidebar CTA (`+ New chat`, `<- Back`) & Active Selected Row ──► L2-Keycap (8px radius)
│    └─ Resting rows / auxiliary buttons / inner composer chips / topbar icons ──► Flat Borderless
└─ 5. Ephemeral Floating Layer (Menu, Popover, Tooltip, Dialog, Bottom Sheet)
     └─ L3-Overlay: 100% opaque default (--surface-popover, §2.1; Liquid Glass opt-in only), 1px crisp rim + grounded shadow, portal z-index
```

### 2.1 Surface, Border & Elevation Tokens

> **Canon vs. Shipped Baseline (`origin/goat2` `ec9365eff2d`):** This table locks the **Recessed Precision** Phase 01 canonical palette (reported 552/552 WCAG AA in the Roadmap v6 contrast audit, with core palette/surface/overlay pairs independently verified in Phase 01; Phase 02 migrates web/desktop palettes via `@goat2/client/theme-palettes` and `apps/web/src/{app.css,index.css,lift-entry.css}` + `apps/web/index.html` + `apps/desktop/src/window/DesktopWindowAppearance.ts`). All other sections of this document reference semantic token names from this table rather than duplicating hex literals.

| Semantic Token | Layer / Role | Stock Light (Recessed Precision) | Stock Dark (Recessed Precision) |
|---|---|---|---|
| `--surface-shell` (`chrome`) | L0 Outer shell (Topbar, 44px Rail, mobile floor) | `#F1F2F4` | `#0B0B0D` |
| `--surface-sidebar` (`sidebar`) | L0.5 Secondary docked left-rounded `14px` sidebar | `#F6F6F8` | `#101013` |
| `--surface-well` (`canvas`) | L1 Flush-docked left-rounded `14px` primary workspace canvas | `#FBFCFD` | `#16171A` |
| `--surface-code-well` (`codeBackground`) | L1 Code, Diff & Inline Visualize well | `#F5F6F8` | `#101114` |
| `--surface-page` (`chrome`) | L1 Floor of a page made of cards: Settings, Usage, Inbox detail, Fleet, Bot inspector. Threads and chats keep `--surface-well` | `#F1F2F4` | `#0B0B0D` |
| `--surface-card` | L2 Card on `--surface-page`. Lighter than its floor in both themes, no border, no shadow, `--radius-card` | `#FDFDFE` | `#24262C` |
| `--surface-bevel-outer` (`surface`) | L2 Recessed card / segmented control track | `#EFF1F5` | `#24262C` |
| `--surface-bevel-inner` (`surfaceRaised`) | L2 Single-layer Composer & elevated tactile surfaces | `#FDFDFE` | `#2B2E35` |
| `--surface-user-bubble` (`surface`) | L2 User utterance bubble | `#EFF1F5` | `#24262C` |
| `--surface-row-hover` (`sidebarRowHover`) | Resting row / control `:hover` tint & recessed tray | `#EAECF0` | `#1C1E23` |
| `--surface-row-active` (`sidebarRowActive`) | L2 Active keycap fill | `#FFFFFF` | `#2C3038` |
| `--surface-row-selected` (`sidebarRowSelected`) | L2 Selected row / secondary active state | `#E0E4EB` | `#23262D` |
| `--surface-popover` (`surfaceOverlay`) | L3 100% opaque Menu / Popover / Dialog (Liquid Glass opt-in only) | `#FFFFFF` | `#363940` |
| `--well-rim` | L1 Docked left-rounded `14px` well `1px` left hairline rim | `rgb(21 23 27 / 0.06)` | `rgb(255 255 255 / 0.065)` |
| `--well-rim-top` | L1 Directional top highlight rim on docked well/sidebar | `rgb(21 23 27 / 0.07)` | `rgb(255 255 255 / 0.09)` |
| `--border-subtle` | `1px` hairline divider (`--hairline-width: 0.5px` declared in Phase 02, wired in Phase 03+ at `@media (resolution >= 1.5x)`) | `rgb(21 23 27 / 0.10)` (`0.11` @ 1.5x+) | `rgb(255 255 255 / 0.11)` |
| `--border-bevel-outer` | L2 Segmented track rim | `rgb(21 23 27 / 0.10)` | `rgb(255 255 255 / 0.11)` |
| `--border-bevel-inner` | L2 Composer / bubble / keycap uniform 4-side rim | `rgb(21 23 27 / 0.09)` | `rgb(255 255 255 / 0.10)` |
| `--border-strong` | Resize rail active indicator & strong rim | `rgb(21 23 27 / 0.18)` | `rgb(255 255 255 / 0.18)` |
| `--bevel-highlight` | L2 Interior `1px` top catchlight (`inset 0 1px 0`) | `rgb(255 255 255 / 0.92)` | `rgb(255 255 255 / 0.08)` |
| `--bevel-contact-shadow` | L2 Tight grounding contact shadow | `rgb(0 0 0 / 0.05)` | `rgb(0 0 0 / 0.36)` |
| `--composer-float` | Subtle floating elevation for desktop composer card | `0 2px 6px rgb(0 0 0 / 0.04), 0 10px 26px -8px rgb(0 0 0 / 0.06)` | `0 8px 24px -10px rgb(0 0 0 / 0.52)` |

#### 2.1.1 Six Verified Built-in Palettes (Roadmap v6 Audit: 552/552 WCAG AA · 300/300 Mirror · 288/288 Mobile)

All six built-in palettes share the neutral chrome/sidebar/overlay/ink tokens in `§2.1`–`§2.2` (`FE-COLOR-RESTRAINT-01`) and vary only `canvas`, `surface`, `surfaceRaised`, and `accent`:

| Palette | Light `canvas` | Light `surface` | Light `surfaceRaised` | Light `accent` | Dark `canvas` | Dark `surface` | Dark `surfaceRaised` | Dark `accent` |
|---|---|---|---|---|---|---|---|---|
| **Stock (Default)** | `#FBFCFD` | `#EFF1F5` | `#FDFDFE` | `#115EA6` | `#16171A` | `#24262C` | `#2B2E35` | `#83C1FF` |
| **GOAT Chat** | `#FDFBFC` | `#F3EEF2` | `#FEFCFD` | `#9E315C` | `#19161A` | `#28242C` | `#302B34` | `#F3A1C5` |
| **Grove** | `#F9FCFA` | `#ECF2EE` | `#FCFEFD` | `#126847` | `#141916` | `#222924` | `#29322C` | `#80D6A1` |
| **Ocean** | `#F9FBFE` | `#ECF1F6` | `#FCFDFD` | `#105E9C` | `#14181D` | `#222831` | `#29303B` | `#84C5FF` |
| **Ember** | `#FDFBF9` | `#F4EFEB` | `#FEFDFC` | `#99421C` | `#1B1614` | `#2B2521` | `#342D28` | `#F8B08A` |
| **Iris** | `#FBFAFE` | `#F0EEF7` | `#FDFCFF` | `#6242A6` | `#18161E` | `#272431` | `#302C3A` | `#C1AFFF` |

### 2.2 Ink & Signal Tokens (WCAG 2.2 AA Verified)

| Semantic Token | Light | Dark | Light Contrast (Canvas / Worst Surface) | Dark Contrast (Canvas / `#363940` Overlay) | Rating |
|---|---|---|---|---|---|
| `--fg-primary` | `#15171B` | `#F1F2F5` | `17.47:1` / `14.07:1` (`rowSelected`) | `16.01:1` / `10.33:1` | AAA |
| `--fg-on-primary` | `#FFFFFF` | `#15171B` | `17.94:1` (on `#15171B`) | `16.03:1` (on `#F1F2F5`) | AAA |
| `--fg-secondary` / `--fg-muted` | `#363E49` | `#BCC2CF` | `10.53:1` / `8.48:1` (`rowSelected`) | `10.03:1` / `6.47:1` | AAA / AA+ |
| `--fg-faint` (`--ink-faint`) | `#555E6B` | `#9BA3B3` | `6.39:1` / `5.15:1` (`rowSelected`) | `7.07:1` / **`4.56:1`** | AA (min `4.56:1`) |
| `--signal-needs` (`warningForeground`) | `#9A4708` | `#FCD34D` | `6.24:1` / `5.02:1` | `12.43:1` / `8.02:1` | AA |
| `--signal-unread`, `--fg-link`, `--goat2-focus-ring` (Stock `accent`) | `#115EA6` | `#83C1FF` | `6.44:1` / `5.19:1` | `9.42:1` / `6.08:1` | AA |
| `--signal-danger` | `#B51D2B` | `#FF7B86` | `6.44:1` / `5.19:1` | `7.19:1` / `4.64:1` | AA |
| `--fg-on-danger` on `--danger-fill` (filled Delete, Stop all) | `#FFFFFF` | `#15171B` | `6.61:1` on the fill | `7.19:1` on the fill | AA (a palette picks white, ink or black, whichever reads) |
| `--signal-success` *(telemetry/badge only)* | `#0F6D43` | `#6EE7B7` | `6.22:1` / `5.01:1` | `11.76:1` / `7.59:1` | AA / AAA |
| `--signal-warning` *(telemetry/badge only)* | `#9A4708` | `#FCD34D` | `6.24:1` / `5.02:1` | `12.43:1` / `8.02:1` | AA / AAA |

- **Zero Extra Opacity on Dark Faint / Danger:** Dark `--fg-faint` (`#9BA3B3`, `4.56:1` on `#363940` overlay) and `--signal-danger` (`#FF7B86`, `4.64:1` on `#363940`) sit right above the `4.5:1` AA floor; never apply additional `opacity` reduction to them on overlays. Light `--fg-faint` locks `#555E6B` (superseding the earlier `#5B6472` draft for a `5.15:1` margin on `rowSelected`).
- **Selected-Row Promotion Rule:** Inside `--surface-row-selected`, promote timestamps and secondary metadata one step from `--fg-faint` to `--fg-muted` so contrast stays comfortably above `5:1` in both themes.
- **Retired State Hues:** Never use green or red for thread completion/failure status dots (`--color-done` / `--color-decide` are retired). `--signal-success` and `--signal-warning` are permitted only for Fleet machine health telemetry and explicit semantic status badges (`INV-01`, `INV-08`), and `--signal-warning` for the context usage ring and meter close to compaction. `--signal-warning` also mixes the frame and bar of the Settings remote-machine state (§6.2).

---

### 2.3 Corner Radius Scale (owner 2026-12-24)

One scale for every surface. New code uses the token, never a literal between two steps. The person's corner setting in Appearance keeps scaling these tokens.

| Token | Value | Use |
|---|---|---|
| `--radius-mark` | `6px` | Badges, key hints, inline code, the thumb of a segmented control (`7px` optical) |
| `--radius-control` | `10px` | Buttons, inputs, selects, segmented tracks, one-line rows, menu rows |
| `--radius-row` | `12px` | Two-line list rows |
| `--radius-menu` | `14px` | Menus and popovers (`4px` padding, so rows are `10px`), the docked well |
| `--radius-card` | `16px` | Cards, dialogs, the floating details card |
| `--radius-bubble` | `18px` | The person's message, bot bubbles (`6px` where two bubbles touch) |
| `--radius-composer` | `20px` | Composer and whatever is attached to it |

- **No new capsules.** Full rounding is for the send button, switches, avatars, status dots and bot faces. Labelled buttons, chips, tabs and filters use `--radius-control`. A state or a plain fact (Connected, Daily at 08:30, This computer) is quiet text without a fill or border, with a dot when the state has a colour, and a failure also colours its words.
- **One segmented control.** Every choice of one among a few uses the shared segmented component: track `--segment-track` (`#E0E4EB` / `#1C1E23`) without a border, thumb `--segment-thumb` (`#FDFDFE` / `#363940`) without a shadow.
- **One selected row.** Threads, bots, settings, inbox and every other list mark the chosen row with `--surface-row-selected` alone: no border, no shadow, no white keycap. A row on a card, the composer or another raised surface uses `--raised-row-selected`. In light that is the same grey. In dark it is a tint of the ink, because there the floor token is the card's own colour. The chosen row is always the most visible one.

---

## 3. Docked Well Geometry, Bounded Resize & Selective Depth Budget

### 3.1 Docked Left-Rounded `14px` Nested Sheets & Hover-Reveal Rim (`WELL-DOCK-01`)

> **Canon vs. Shipped Baseline (`origin/goat2` `ec9365eff2d`):** The docked left-rounded `14px` sheet without a bottom merge fade is shipped today; `--well-radius` / `--well-rim-top` CSS variables and the `[data-chat-column]` bottom-left wedge fill land in Phases 02–03, and the `Terminals` concentric `8px` recessed tray replaces `apps/web/src/mux/mux.css:319`'s `border-top` in Phase 04.

Topbar and far-left Rail sit on `--surface-shell`. Inside, the Sidebar sheet (`[data-card]` / `[data-workspace-bg]`, `--surface-sidebar`) and every primary workspace (`Threads`, `Bots`, `Inbox`, `Usage`, `Pulls`, `Routines`, `Fleet`, `Settings` — `[data-main-well]`, `--surface-well`) dock flush to the right and bottom window edges (`0px` gap) with **left-only `14px` rounding** (`border-top-left-radius: 14px; border-bottom-left-radius: 14px;`) and whisper-quiet `1px` idle rims (`--shell-rim`, `--well-rim`):

```css
[data-main-well] {
  background-color: var(--surface-well);
  border-top: 1px solid var(--well-rim-top);
  border-left: 1px solid var(--well-rim);
  border-top-left-radius: var(--well-radius, 14px);
  border-bottom-left-radius: var(--well-radius, 14px);
  overflow: clip;
  transition: border-color 140ms ease;
  /* ThreadFrame: top 40px, right 0, bottom 0, left 0 */
  /* P.Frame: margin 0 inside docked left-rounded [data-card] */
  /* When sidebar is inline-open, [data-chat-column] paints the bottom-left wedge with --surface-sidebar */
  /* Hover/drag on sidebar resize edge sets data-edge-hover="true" -> --well-rim: var(--well-rim-hover) */
  /* FORBIDDEN on well: box-shadow, backdrop-filter, filter, extra overlay layers */
}
```

Keeping `[data-main-well]` strictly to a pure `1px` top/left border, left-only `14px` radii (`--well-radius`), and `overflow: clip` (with zero floating moat, zero drop shadows, zero blur filters, zero bottom merge-fade overlay, and zero `:has()` hover selectors) avoids GPU blur/shadow/re-layout overhead in the workspace well while maximizing usable viewport area. At the bottom of the sidebar sheet, `Terminals` omits any full-width horizontal `border-top` cut line and sits as a concentric recessed tray (`margin: 0 6px 6px; border-radius: 8px` = `14 - 6`, `INV-05`, implemented in Phase 04).

### 3.2 Strictly Bounded Sidebar Resize Edge

The sidebar resize hitzone (`10px`, `cursor: col-resize`) and its `1.5px` hover/drag hairline are bounded strictly to the straight vertical segment of the docked well — never entering the `40px` topbar and never cutting past the `14px` top-left or bottom-left corners:

- `ThreadFrame` (`[data-sidebar-col]` starts at `top: 0`): `top: 54px; bottom: 14px` (`40px` topbar + `14px` top-left corner; `14px` bottom-left corner).
- `P.Frame` (`[data-resizable-sidebar]` starts below the `40px` topbar): `top: 14px; bottom: 14px`.

Bottom controls (`[data-rail-bottom]`, `[data-goat2-composer]`) remain pinned at `z-index: 30` above scrolling content.

### 3.3 Intact Tactile Keycap Depth (`KEYCAP-DEPTH-01`)

Never stack two `inset` box shadows (which clips the top rim). Place a uniform 4-side `1px` outer border around the object, with the `1px` top catchlight strictly **inside** the border (`y = 1`):

```css
.goat2-keycap {
  border-radius: 8px;
  background-color: var(--surface-bevel-inner);
  border: 1px solid var(--border-bevel-inner);
  box-shadow:
    inset 0 1px 0 var(--bevel-highlight),
    0 1px 2px var(--bevel-contact-shadow);
}

.goat2-composer-card {
  border-radius: var(--radius-composer); /* 20px */
  background-color: var(--surface-bevel-inner);
  border: 1px solid var(--border-bevel-inner);
  box-shadow:
    inset 0 1px 0 var(--bevel-highlight),
    var(--composer-float);
}
```

Resting rows reserve `border: 1px solid transparent` so transitioning to the selected keycap causes zero layout shift.

### 3.4 Selective Depth Budget (5 YES vs 6 NO)

| Verdict | Surface | Rule |
|---|---|---|
| **YES 1** | Flush-Docked Left-Rounded `14px` Nested Sheets (Rail -> Sidebar -> Well) | `0px` outer margin (`§3.1`), 3-step tonal stepping (`§2.1`), double bottom-left `14px` curve with matched wedge, `1px` top (`--well-rim-top`) & left (`--well-rim`) rim, concentric `8px` `Terminals` tray (`14 - 6`), zero bottom merge-fade, zero shadows/filters |
| **YES 2** | Single-Layer Tactile Composer Card (`20px`) | Uniform `1px` rim + interior top catchlight + `--composer-float`, `20px` bottom offset (no double border) |
| **YES 3** | Message Bubbles (`18px`): the person's everywhere, the bot's in a bot chat | The person's `--surface-user-bubble`, no rim (`--goat2-bot-bubble-user` in a bot chat). The bot's `--surface-bevel-outer` with a `1px` rim. Consecutive bot bubbles stand `6px` apart whatever they hold and at every pane width. Copy, Reply and the time lie once, under the last one. The others have a `⋯` menu beside them, never a row between |
| **YES 4** | Unified Pane Resize Handles (4 types) | `8–10px` hit zone. Split dividers and pane rails answer at `0ms`; the sidebar seam keeps its `55ms` intent delay + `90ms` ease (§8.2) |
| **YES 5** | Primary Sidebar CTAs (`+ New chat`, `<- Back`) & Active Selected Row | `8px` tactile keycap (`KEYCAP-DEPTH-01`) |
| **NO 1** | Agent Prose Responses in threads (a bot chat has bubbles, YES 3) | Open flat canvas; zero card boxes, backgrounds, or shadows |
| **NO 2** | Tool Calls & Work Logs | Open flat canvas; `12px` typographic hierarchy and spacing only |
| **NO 3** | Resting Sidebar / Pulls / Inbox / Fleet Rows | Flat and borderless; pure CSS `:hover` neutral tint only |
| **NO 4** | Inner Composer Controls & Chips | Borderless and backgroundless at rest (`FE-PILL-NEST-01`); flat `:hover` tint only |
| **NO 5** | Topbar / Titlebar Icons & Breadcrumb | Borderless `currentColor` glyphs |
| **NO 6** | Nested Settings / Inspector Subcards | Never nest cards inside cards; single `1px` hairline container or horizontal dividers only |

---

## 4. Window Chrome, Topbar, Rail & Sidebar Contracts

### 4.1 Topbar (`40px`, Lineless Alignment & Frozen Order)

- **Height:** `40px` fixed across every desktop screen, rendered on `--surface-shell`.
- **Left cluster (width synced 1:1 to `44px + sidebarWidth`):**
  - `[● ● ●] [◧] [<] [>]` stays fixed beside macOS traffic lights (sidebar toggle, history back, history forward).
  - **`[GOAT logo SVG]`** is right-aligned (`margin-left: auto`) flush to the sidebar right edge — **no `GOAT` text wordmark** and **no topbar notification bell**.
- **Lineless Breadcrumb Separation:** Zero vertical divider line between left chrome and Main Well breadcrumb. Natural alignment + `26px` breathing room separates `[GOAT logo SVG]` from the `13px` breadcrumb (`project / thread title`, project `400` `--fg-muted`, title `500` `--fg-primary`), whose left edge tracks `44px + sidebarWidth` live during sidebar resize. Never render a 2-letter uppercase project monogram (`[AS]`) or duplicate folder icon in the breadcrumb (show a real project favicon if present, otherwise text only).
- **Right 4-Chip Order (Frozen):** `[Side chat] [Thread details] [Terminal] [Right panel]`.

### 4.2 Far-Left Rail (`44px`) & 9-Screen Parity Map

The `44px` rail renders pure monochrome `1.75px` SVGs (plus the main bot `@goat2/bot-face` at top; additional bots appear on the rail only when explicitly added via the rail `...` button) with the Account / Settings trigger permanently pinned to the bottom (`z-index: 30`):

| Position | Destination | Left Sidebar | Main Well (`L1-Well`) | Right Panel / Settings Link |
|---|---|---|---|---|
| 1 (Top) | **Bots** (`mode: "bots"`) | `Search ⌘K`, `+ New bot` keycap, Pinned bot grid, Bots list (`• Needs you`), bottom `Computers`/`Channels` status | Bot timeline + unified composer (`RENDER-STABILITY-01/02`) | `292px` editorial `BotInspector` (`Home` / `Library`, gear -> `/settings/bots`) |
| 2 (Top) | **Threads** (`mode: "threads"`) | `236px` default / `168px` min (see §4.3) | Open flat timeline + unified composer / New Chat (see §5) | Project & system summary or Diff Changes / Terminal / Side chat |
| 3 (Mid) | **Inbox** (`mode: "inbox"`) | `Waiting (N)` + single `All v` dropdown (never 3-way segmented switcher; holds at `168px`) + strict 2-line rows | Master-detail inline decision well (`Merge / Approve / Reply` + `Open conversation ->`) | None |
| 4 (Mid) | **Usage** (`mode: "usage"`) | None (`920px` single focused well) | `Remaining / Tokens & cost` segment, provider filter, `tabular-nums` quota bars (`@goat2/provider-icons`), unconfigured banner | Bottom `Configure in Providers ->` |
| 5 (Mid) | **Pulls** (`mode: "pulls"`) | None (single wide well) | `Open · Needs review · Ready` segment + full-width PR list | Top-right `Source Control ->` (`/settings/projects-git`) |
| 6 (Mid) | **Memory** | Unified 4-group Settings sidebar (`Memory & Storage` active, `<- Back` + `Esc`) | Folder-accordion tree + open TipTap 3 Live WYSIWYG canvas (see §7) | Uses Settings shell directly (zero duplicate screen) |
| 7 (Mid) | **Routines** (`mode: "routines"`) | `+ New routine` keycap + active/inactive routine list | Routine details (bot, Cron, last runs) + `Run now` + top-right `Defaults` sheet | Single home (no duplicate Settings page) |
| 8 (Bottom) | **Settings** (`⌘,` / Avatar) | `<- Back to [prev] (Esc)`, single `/` search, 4 groups · 13 pages (incl. `Fleet`, `Machines`, `Devices`; zero scroll) | `720px` single-column `<SettingsPageShell>` + `>` inner drill-down (`Providers` master-detail, `Memory & Storage` editorial split, `Fleet` & `Machines` wide responsive panels; see §6) | Returns to `ui.returnContext` in 1 action |

### 4.3 Threads Sidebar (`236px` default / `168px` min)

- **Geometry:** Default width `236px`, minimum width `168px`, compact `4px` left/right inner padding so rows retain readable titles even at narrow widths.
- **Header Controls (2 rows, aligned):**
  - **Row 1:** Inline `Search` field + `[Folder View]` monochrome SVG icon button.
  - **Row 2:** **`+ New chat`** tactile keycap chip (`⌘N` hint auto-hides via `@container` at `<= 205px`) + **`[Activity View]`** monochrome SVG icon button aligned 1:1 vertically beneath `[Folder View]`.
- **Section Order (Immutable):**
  1. **`Pinned`** — always first when non-empty, in user drag order.
  2. **`Priority (N)`** — rank 0 needs-you, rank 1 running, rank 2 unread finished. Header retains sort (`•••`) and clear-read (`≡✓`) `1.75px` monochrome SVGs. Child threads launched by a parent fold under the parent row on a **pinned `12px` single-line truncated launch fold** (`› N threads · M running`, `min-w-0 truncate`, `shrink-0` status dots — never wraps to 2 lines even at `168px`).
  3. **Bottom `Threads N ^` Collapsible Shelf Button** — clickable shelf footer at `z-index: 30` (collapsed by default, persisted per user), showing settled/idle threads.
  4. **`Cloud`** — after the thread sections and only while cloud sessions exist: what needs a person, what works, then the rest. Two-line rows, provider filter only with two or more providers. Opening a row never wakes a session.
  - **No fake `Recent` section.**
- **Strict 2-Line Row Truncation (`ROW-TRUNCATE-01`):** Every thread row renders exactly two single-line truncated rows (`min-w-0 truncate`): Line 1 (`13px`, leading `@goat2/provider-icons` SVG, title, status/age/hover actions, amber needs-you dot or blue unread dot) + Line 2 (`12px`, project folder, origin/PR badge, remote machine indicator). Never wrap titles to 2 lines and never add a 3rd preview line.

### 4.4 Bot Right Inspector (`292px`)

- **Header:** Top-left borderless Settings/Edit icon button (`-> /settings/bots?botId=`) and top-right borderless Close icon button; centered `56px` `@goat2/bot-face` avatar + centered bot name (`15px / 600`). No duplicate bottom `Customize` card.
- **Tabs:** Centered neutral segmented pill (`Home` / `Library`, `FE-COLOR-RESTRAINT-01`).
- **Empty-Section Collapse:** Omit empty `Tasks` / `Routines` blocks completely; when zero exist, render a single compact `+ New routine` action link.
- **Onboarding Banner:** At most one compact dismissible single-line inline banner (disappears immediately when dismissed).
- **Computers & Library:** Render `Computers` inside one `--surface-card` container (`--radius-card`, `1px` internal row dividers) showing at most 3 rows + `Show more` / `Manage machines`. `Library` uses an inline search bar + neutral `All · Media · Files` filter pills + date-grouped list (`Today`, `This week`, `Older`).

---

## 5. Composer & New Chat Contract

### 5.1 Unified Single-Layer Composer (Threads & Bots)

Threads and Bots share **one** unified composer component (`ComposerSurface` / `V1ThreadComposer`). Bots hide only the thread-specific permission slot.

- **Card Geometry:** Single-layer `20px` (`var(--radius-composer)`) card (`--surface-bevel-inner` / `surfaceRaised`, `§2.1`), uniform `1px` border (`--border-bevel-inner`), interior `1px` top catchlight, subtle `--composer-float`, floating `20px` above the bottom edge at `z-index: 30`. Attached banners share `var(--radius-composer)` (zero shoulder mismatch) and context strips render as a borderless `10px` recessed tray. Never wrap in a second outer frame.
- **Two-Row Layout:** Row 1 = editor (resting height 1 line, grows with content); Row 2 = frozen control bar.
- **Frozen Control Order (composer controls v23, Wave 5E `#6332`, `PHIL-02`/`PHIL-06`):**
  - **Left:** `[+]` -> `[permission icon]` *(thread-only, icon alone, no `Full access` text)*
  - **Right:** one fused phrase `[⚡ (Fast/Ultrafast only)] [Provider SVG] [Model] [Effort or ∞]` -> `[Context Ring]` -> `[Mic]` -> `[Send / Stop]` (`26×26px` monochrome ink keycap, `--fg-primary` fill / `--fg-on-primary` glyph). The model opens the 3-column picker (`ModelPickerPanel.tsx`) and the effort label opens the compact effort popover (`ComposerEffortPopover.tsx`).
  - Provider weekly quota rings do **not** appear in the composer (Usage screen only).
- **Compact Footer Spacing:** Outer padding `ps-1.25 pe-1.5 pb-1.25` (`5/6/5px`), left group `gap-0`, right group `ms-0 gap-0.5`, inner controls `gap-0.75 px-1 h-[26px]` (icon buttons `24px`, borderless at rest, flat `:hover` tint).
- **2-Line Description Menus, Pickers & Effort Controls (Wave 3D `#6276`, Wave 5E `#6332`):**
  - 2-line option rows (runtime mode menu, composer pickers, model/option menus) align onto a fixed **`16px` left icon gutter**, vertically aligned **`13px` semibold Title** (`--fg-primary`) + **`12px` muted Description** (`--fg-muted`, `leading-[1.4]`). A flat menu row marks its choice with a right-aligned checkmark (`✓`). A row that already shows a selected fill (the model picker list, pickers, lists) carries no checkmark (`PHIL-01`).
  - Menus and popovers follow concentric **`14px` outer / `4px` padding / `10px` row** geometry (`INV-05`) and **`:focus-visible`-only** focus rings (never sticking focus rings onto mouse clicks).
  - Reasoning effort uses one full-bodied concentric slider (`EffortSliders.tsx`, `PHIL-03`). It is horizontal in the compact effort popover and a vertical fader on the picker tray, with Claude `Ultracode` as its top stop and the circular Persistent (`∞`) switch beside it (`PHIL-05`). Wave 5E retired `EffortSegmentedControl`.

### 5.2 New Chat Empty State & `NEW-CHAT-MODEL-01`

- **Compact `NewThreadToolbar`:** Displays the **GOAT bot face** (`@goat2/bot-face`, `72px`) centered above `What do you need done in [project v]?` (`22px / 30px`, `600`), optional `or start without a project`, the unified composer card, and the compact sub-tray (`This machine v · Local v · branch v`). The tray stays one attached strip, never a row of chips. The floating details card stays. Preserve existing project/branch/machine behavior 100%.
- **Last-Used Model Persistence (`NEW-CHAT-MODEL-01`):** Every send or model/effort change persists `lastUsedModelSelection` (`providerInstanceId`, `modelId`, `effort`). Opening `+ New chat` immediately selects the last-used model and effort. If that model is unavailable or disabled, fall back automatically to the default model of the first healthy connected provider. Never present a blank/unselected model picker.

---

## 6. Settings IA Contract (`IA-RULE-01`..`05`)

### 6.1 Four-Group · Thirteen-Page Taxonomy (Zero Setting Loss)

All desktop and mobile Settings share one canonical registry (`SETTINGS_ROUTES`) and one unified search index. The entire desktop navigation fits on a 13-inch display without vertical scrolling; every retired legacy route resolves via permanent anchor redirect.

| # | Group | Canonical Pages (13) | Absorbed Sections & Drill-Down Structure |
|---|---|---|---|
| **1** | **App** (3) | `General` · `Appearance` · `Account` | `General` includes `#notifications`, `#shortcuts`, `#voice`, `#snapshots`; `/settings` defaults to `/settings/general`. `Account` keeps identity, plan, and deletion with direct links to `Fleet` and `Machines`. |
| **2** | **Agents** (3) | `Providers` · `Bots & Channels` · `Skills & MCP` | `Providers` preserves a side-by-side master-detail layout (provider list on the left, selected account/model/probe config immediately editable on the right) for rapid multi-provider switching. `Bots & Channels` and `Skills & MCP` stay in the clean `720px` single-column layout with `>` drill-downs. |
| **3** | **Workspace** (2) | `Projects & Git` · `Memory & Storage` | `Projects & Git` combines `Tracked Projects` + `Source Control & Worktrees` with per-project `>` drill-down. `Memory & Storage` hosts `Memory · Storage · Archived` tabs (see §7). |
| **4** | **System** (5) | `Computer Use` · `Security & System` · `Fleet` · `Machines` · `Devices` | `Computer Use` holds local screen control, OS permissions, and safety toggles (`blockSensitiveApps`). `Security & System` unifies `#secrets`, `#os-permissions` (single consolidated macOS permissions surface), `#developer`, and `#about`. `Fleet` (`/settings/fleet`) hosts cluster overview, topology, Tailscale proxy routing, and activity analysis. `Machines` (`/settings/machines`) hosts individual machine configuration, Home voters, and Relay transfer. `Devices` (`/settings/devices`) hosts physical iOS/Android devices, simulators, live preview & agent device access, and paired mobile devices. |

### 6.2 Structural Invariants

- **Single-Column Stack & Providers Master-Detail Exception (`IA-RULE-03`):** Settings pages render inside `<SettingsPageShell>` at `max-width: 720px` as a single vertical stack with `>` inner drill-down (`<- Back to [parent page]`), with two deliberate workspace exceptions: `Providers` preserves side-by-side master-detail (left provider list + right live account/model/probe detail) for rapid multi-provider switching, and `Memory & Storage` hosts the folder-accordion + editorial canvas split.
- **Universal Return (`IA-RULE-04`):** `<SettingsNav>` pins **`<- Back to [prev] (Esc)`** at the top of the sidebar. Pressing it, `Esc`, or `⌘,` returns to `ui.returnContext` in one action.
- **Scope Preservation:** Every cross-link and redirect inside Settings must preserve `?scopeMachine=`. `SettingsScopeFrame` (`apps/web/src/settings/SettingsScopeFrame.tsx`) wraps every routed page.
- **Which machine a page changes (owner 2026-12-22):** the frame follows the resolved scope, never the raw selection.
  - This machine shows nothing extra. Its picker carries the `This machine` tag.
  - Another machine gets a full four-sided `2px` frame and a bar above the scrolling page with its name and one click back to this machine. An unavailable selection uses the same treatment.
  - All environments gets the same bar in neutral ink with the online count, and no frame.
  - Pages and tabs that never follow the selected machine show neither. A page that also holds rows saved on this device says so in the bar.
  - The return action selects this machine by its node id, because an empty selection can mean all environments or the pooled hub. No motion, blur or shadow.
- **Single Search & Mandatory States (`UX-STATE-01`):** One search input at the top of `<SettingsNav>` (shared with `V1CommandPalette`, zero duplicate search bars inside page bodies). Every page implements `SettingsPageLead`, `SettingsDirtyBar`, `SettingsDangerZone` (where destructive), and all six `UX-STATE-01` states: Loading skeleton, Empty CTA, Error preserving user input, Offline, Remote Unavailable, and Permission tri-state.
- **Progressive Disclosure & Wall-of-Noise Hygiene (`UX-STATE-01`, Wave 3E `#6278`):** Collapse raw technical lists, CLI paths, and plugin hook inventories (`Providers > Hooks`, `Skills & MCP`, `Worktrees`, `Computer Use`, `Memory Prompt`) into scannable **1-line summary rows** by default, keeping raw paths and verbose diagnostics inside `Details` disclosures with zero `break-all` orphan wraps. Security, approval, and unhealthy exceptions always remain surfaced immediately (never hidden behind disclosure).

---

## 7. Memory Workspace (`Memory & Storage`)

Memory runs inside the unified `Memory & Storage` Settings surface (avoiding duplicate shells while preserving 1-action `<- Back to [prev] (Esc)` return):

- **Left Column (Folder-Accordion File Tree):** `Search memory files` input, collapsible folder accordions (`episodic`, `work`, `entities`, `playbooks`, `user`, `reference`, `routines`), and root files (`MEMORY.md`, `USER.md`, `TAXONOMY.md`), using monochrome `1.75px` SVGs.
- **Right Column (Open Editorial Live WYSIWYG Canvas):**
  - Powered by **TipTap 3** (`@tiptap/starter-kit`) with live Markdown input shortcuts (`#`, `-`, `` ` ``, `**`, `>`) rendered seamlessly in place.
  - Header contains `Overview` context and a single `Edit` / `Done` control pill.
  - **Strictly Forbidden:** No developer `B / I / </> / H2` formatting toolbar and no `WYSIWYG | Markdown` mode-switch toggle.

---

## 8. Typography, Iconography, Motion & Stability Contracts

### 8.1 Typography Scale (`14px` Desktop Base Target, `12px` Hard Floor, `FE-TYPO-FLOOR-01`, `INV-07`)

> **Shipped Baseline & `12px` Clamping Note (Wave 3C / Phase 18):** `packages/contracts/src/settingsFontSizes.ts:9` intentionally retains `DEFAULT_INTERFACE_FONT_SIZE = 16` so stored/missing-field decode semantics and existing `rem` layout spacing do not shift silently; all reading typography tokens (`--text-sm`, `--text-xs`, `--text-2xs`, `--text-3xs`, `--text-work-log`, `--text-composer-control*`, and narrow table/artifact/footnote rules) are clamped via `max(12px, ...)` so the `12px` hard floor (`INV-07`) holds cleanly at `12px`, `14px`, and `16px` root font sizes. (`--text-4xs`/`--text-5xs` remain non-reading icon-corner indicator badge exceptions only. Counts on the rail are `12px`, `apps/web/src/shell/railFooter.ts`.)

- **Fonts:** UI `--font-sans`: `-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", "Malgun Gothic", "Segoe UI", system-ui, sans-serif`; Code `--font-mono`: `ui-monospace, "SF Mono", "SFMono-Regular", "JetBrains Mono", Menlo, Consolas, monospace`.
- **Hard Floor & Weights:** Never render text below **`12px`** anywhere on Desktop or Mobile (`FE-TYPO-FLOOR-01`, `INV-07`). Restrict weights to `400`, `500`, and `600` (no `700`/`800`), and use **`>= 600`** for Korean bold/emphasis (Windows Malgun Gothic collapses `500` to `400`). Use `letter-spacing: 0` on Korean body copy and `font-variant-numeric: tabular-nums` on counts, timers, quotas, and diff line numbers.

| Role | Size | Line Height | Weight | Notes |
|---|---|---|---|---|
| Root Interface Base (`DEFAULT_INTERFACE_FONT_SIZE` target) | `14px` | `1.5` | `400` | Compact instrument scale (`origin/goat2` ships `16px` until Phase 02) |
| Chrome, Menus & `40px` Topbar Breadcrumb | `13px` | `18px` | `400` / `500` (`600` KO) | Project muted `400`, title ink `500`, unified across all menus & context fallbacks |
| Pinned Launch Fold Header (`N threads · M running`) | **`12px` (floor)** | `16px` | `500` | Strict 1-line `min-w-0 truncate`, `shrink-0` dots |
| Sidebar Thread Row (Title / Meta) | `13px` / `12px` | `18px` / `16px` | `600` (`400` muted while running) / `400` `--fg-faint` | Strict 2-line truncation (`ROW-TRUNCATE-01`). Unread shows the `--signal-unread` dot |
| Chat Prose (Agent & User) | `15px` | `1.65` (KO) / `1.6` (EN) | `400` | `--chat-content-max-width`: `52rem` (`728px` at `14px` root; `832px` at shipped `16px` root; `wide: 72rem` = `1008px`/`1152px`, `full: 100%`), `text-wrap: pretty` |
| Inline Code (`:not(pre) > code`) | `12.5px` | `1.45` | `400` | `--surface-code-well` + `1px` inset border, `6px` radius |
| Work Logs & Tool Call Rows | `12px` | `1.55` | `400` (tool `500`) | Open flat canvas, `tabular-nums` |
| Code Blocks & Diff Views (`DEFAULT_CODE_FONT_SIZE`) | `13px` | `1.55` | `400` | `font-mono`, `tabular-nums` |

### 8.2 Motion & Snappy Hover (`MOTION-HOVER-01`)

Full motion choreography lives in [docs/MOTION.md](docs/MOTION.md). Binding rules for every interactive surface:

- **100% Pure CSS `:hover`:** Never update React state via `onMouseMove` / `onMouseEnter` to highlight list rows. Reserve JS highlight state (`data-keyboard-highlighted`) strictly for keyboard arrow navigation (`ArrowUp` / `ArrowDown`).
- **Asymmetric Zero-Lag Hover Budget:**
  - List rows, rail buttons, toolbar icons, composer inline controls: Enter **`0ms`** (max `45ms`), Leave **`90ms ease-out`**, Active **`0–30ms`**. Remove symmetric Tailwind `150ms` `transition-colors` on high-density rows.
  - Tactile keycaps & primary CTAs: Enter/Leave **`90ms cubic-bezier(0.22, 1, 0.36, 1)`**, Active `30ms` `scale(0.985)`.
- **Pane Resize Handles:** `8–10px` hit zone, `80ms` leave, focus ring color only on keyboard focus and drag.
  - *Split dividers* (Threads multiplexer, Terminals, the bot home's split thread and docked panel) are one component, `apps/web/src/split/SplitDivider.tsx`: a `10px` band over a `1px` `--pane-divider-rest` line, `2px` `--pane-divider-hover` with a grip at `0ms` on hover, `--pane-divider-active` on focus and drag. One frame draws at most one preview and the release saves once. Escape restores the start, double-click and Enter give 50/50, arrows (with Shift for larger steps), Home and End resize.
  - *Pane rails* (right panel, terminal drawer) also answer at `0ms`.
  - *The sidebar seam* keeps a **`55ms` hover intent delay** and `90ms ease-out`, because the pointer crosses it all day.
- **Pane chrome:** bars are `--chrome-topbar-h` 40 / `--chrome-tabbar-h` 36 / `--chrome-pane-bar-h` 28px, buttons `.goat2-chrome-btn` 28px (16px icon) and `.goat2-pane-btn` 24px (14px icon) or its `data-size="micro"` 20px (12px icon), all `1.75` stroke. The active pane shows a raised neutral header, a `6px` ink dot and a semibold title; the other panes' actions rest at `--pane-inactive-action-opacity`. Never put `transform`, `opacity`, `filter`, `isolation` or `contain` on a pane itself: its terminal draws on a WebGL canvas.
- **3D Bot Face & Single-Owner Motion (`INV-10`):** Every bot face comes from `@goat2/bot-face`. A still face is plain SVG: one joined contour (`GOAT_BOT_UNIFIED_CONTOUR` for GOAT), obsidian in light and porcelain in dark, no circle behind it, no outer stroke, no CSS `filter`, no spinner beside it, no z mark when it sleeps. The moving face is drawn by the 3D engine on a canvas in a worker: the head may turn all the way, the eyes lie on a ball, and state changes happen inside a blink. **At most one face moves per screen**, ordered by state (`faceMotionStatePriority`), then place (`FACE_MOTION_RANK`), then recency. A face the person touches goes first until 3 s after the last input. A run that has just failed plays one head shake. Large picker and new-bot previews (`alwaysAnimate`) are the only exception. No frames while the engine rests, off screen, in a hidden tab or with `prefers-reduced-motion: reduce` / `html[data-reduced-motion="true"]`. The native apps keep their own motion until their engine lands. Moves, sizes, touch, budgets and the state table live in [docs/MOTION.md](docs/MOTION.md).
- **Live Voice Orbs (`Sculpted Velvet Acoustic Sphere`):** Replace the legacy 3-circle bullseye (`◎`) and dashed SVG ring (`stroke-dasharray: 0.01 2`) across `apps/web/src/voice/{LiveVoiceOrbCanvas.tsx,liveVoiceOrb.css,orbMotion.ts}` and `apps/mobile/src/features/voice-input/LivePresenceOrb.tsx` with a velvet acoustic sphere matching GOAT Bot's obsidian/porcelain material (calm breathing core, concentric velvet ripple, harmonic inner acoustic bars/lobe modulation, single clean inner-rim orbital light sweep, crisp muted/error glyphs), preserving the `450ms` silence-stop loop and full reduced-motion stillness ([docs/MOTION.md](docs/MOTION.md) §Live Orbs).

### 8.3 Rendering & Scroll Stability (`RENDER-STABILITY-01/02`)

- **`RENDER-STABILITY-01` (Zero-Flicker Live Markdown & Thinking):**
  1. Never collapse streaming `splitMarkdownBlocks(text)` (`N` nodes) into a single `[text]` node when `isStreaming` flips `true -> false`; preserve stable block keys across stream completion so completed messages never flash or remount.
  2. Never apply `@starting-style { opacity: 0 }` (`600ms`) fade-ins to code blocks (`.chat-markdown-shiki`) or completed markdown blocks.
  3. Freeze the `remarkPlugins` parsing pipeline per streaming turn so memoization never invalidates mid-stream.
  4. Pin the active Thinking / `Wrapping up` tail slot to `min-h-[28px]` with `overflow-anchor` so height never oscillates `0 -> 28px -> 0 -> 44px`.
- **`RENDER-STABILITY-02` (Zero Top-Jump on Bot Send):**
  1. On message send, force pin-to-end across 2 layout settlement frames regardless of prior follow state.
  2. Preserve the previous anchor row ID across `botChatRows` filtering so virtualized timelines never reset `scrollTop` to `0`.
  3. Guard `history.onLoadOlder` with a `300ms` post-send window to prevent spurious upward fetches during layout settlement.

---

## 9. Content Rendering (Markdown, Code/Diff, Inline Visualize)

- **Global `[data-v1]` Token Bridge:** `[data-v1]` scopes inherit global `--surface-*`, `--fg-*`, and `--border-*` variables directly so Light/Dark palette updates propagate uniformly to markdown, code blocks, and diffs.
- **Reading Width & Rich-Block Alignment (`lift-entry.css`, `botChatPolish.css`):**
  - Default (`comfortable`) reading column (`--chat-content-max-width`) is **`52rem`** (`728px` at `14px` root / `832px` at shipped `16px` root) across thread timelines, bot calm timelines, and the unified composer (`wide`: `72rem` = `1008px` at `14px` / `1152px` at `16px`; `full`: `100%`), keeping ordinary prose (`p`, `ul`, `ol`, `blockquote`, `h1`–`h6`), code blocks, and work logs comfortable to scan.
  - **One alignment axis:** every rich block (Markdown tables, `live-html` visuals, `chart-json` charts, `html-render` pages, Mermaid diagrams) starts on the prose column's left edge at every width. There is no symmetric breakout; the `wide` / `full` chat width setting is the reader's lever for more room.
  - **Visuals, charts, `html-render` pages and Mermaid** take the column width. A Mermaid diagram starts on the prose edge (it has no frame of its own); a diagram wider than the column scales down or scrolls in its frame and keeps its expand action.
  - **Tables:** columns size to their content (cells cap at `22rem` and wrap past it), the table is never narrower than the column, and only a table wider than the column scrolls horizontally inside its frame. In a thread timeline that frame may reach into the right gutter by at most half the pane's spare width (capped by `--chat-rich-max-width`); short tables never grow past the column. Bot replies, `full` chat width, narrow panes (`<= 56rem`) and docked/sheet right panels (`[data-right-panel-surface-content]`) keep the frame at the column. GOAT 1 (v1 `index.css`) sized every table to `width: 100%` and wrapped cells to their floor before scrolling.
  - Proof: `apps/web/e2e/chat-rich-block-alignment.spec.ts` (real thread view and bot chat, scene `v1-rich-blocks`).
- **Markdown Prose:**
  - Headings: `h1 20px`, `h2 17.5px`, `h3 15.5px`, `h4–h6 14px` (`600`, `text-wrap: balance`, scaled cleanly above `15px` prose).
  - Assistant prose preserves single line breaks and keeps single tildes literal (`singleTilde: false`; `~~double~~` still strikes).
  - Tables: `12.5–13px`, `1px solid var(--border-subtle)`, `3.5%` neutral header tint with `600` weight.
  - Blockquotes & Alerts: full `1px solid var(--border-subtle)` border + subtle `4–6%` flat surface + leading icon/label — **zero `border-s-2` side stripes** (`FE-SIDE-ACCENT-01`).
  - Links: `--fg-link` with persistent subtle underline (`42%` opacity -> `100%` on `:hover`).
  - **Unified Inline Thread Reference Chips (`INLINE-THREAD-REF-01`, Desktop + Mobile Parity):** Thread and conversation references across the composer input, sent user messages, and assistant chat markdown render with ONE unified neutral carbon/OLED inline pill (`<ContextChip kind="thread">`, `h-[1.4em]`, `rounded-[6px]`, `px-[0.42em]`, `gap-[0.3em]`, `max-w-[min(24rem,100%)]`, `--surface-code-well` fill, `1px` `--border-bevel-inner`, pure monochrome ink + `MessagesSquareIcon` in `--fg-muted`, `0ms` hover enter / `90ms` leave) — never borderless chromatic blue/teal links and never tall iconless line-breaking boxes. Mobile (`composerChipPresentation.ts`, `enrichedLinkPresentation.ts`, `useEnrichedLinkVariants.ts`) matches Desktop with the same neutral monochrome pill and `messages-square` icon.
- **Unified Code Well & WCAG AA Syntax / Diffs:**
  - All code blocks, shell blocks, and diffs share `--surface-code-well` (`§2.1`: `#F5F6F8` Light / `#101114` Dark, `1px` `--border-subtle`, `10px` radius). The shipped dark syntax theme (`goat-dark`, `apps/web/src/lib/readableSyntaxTheme.ts`) lifts every color to `>= 4.5:1` against luminance 0.037, above every dark code surface; the table lists the reference hues.
  - WCAG AA (`>= 4.5:1`) syntax palettes are active by default in both Light and Dark (no hidden feature-flag fallback):

| Token | Light (on `--surface-code-well`) | Dark (reference hue) |
|---|---|---|
| Identifier | `#17191E` | `#E6E8EE` |
| Keyword | `#7C2D96` | `#C792EA` |
| String | `#156E38` | `#7AD89E` |
| Function | `#0B56B3` | `#7DB4FF` |
| Number | `#9C4A0B` | `#F0B27A` |
| Type | `#0E6973` | `#6FD4DC` |
| Comment | `#69707D` | `#7C8292` |

  - **AA Diff Washes:** Added: Light `rgba(22, 163, 74, 0.11)` / Dark `rgba(34, 197, 94, 0.12)`. Deleted: Light `rgba(220, 38, 38, 0.10)` / Dark `rgba(239, 68, 68, 0.13)`. Hovering a diff line deepens alpha by `+5%` (never washes out). Keep `+`/`-` gutters non-color-dependent and maintain the `blue-orange` color-vision preset as first-class.
- **Inline Visualize Widgets:**
  - Zero double-box outer wrappers; monochrome ink widget controls (`FE-COLOR-RESTRAINT-01`, chromatic hues reserved for `--chart-1..6` series).
  - Single Web–Rust bootstrap parity (`htmlRender.ts` <-> `crates/goat2-host-assets/src/assets/html_bootstrap.html`): `10px` radius, `12px` minimum label floor, synced `--font-sans`/`--font-mono`, fullscreen `fullscreen: true` propagation, and immediate `themechange` sync.

---

## 10. Zero-Stub Hygiene & Mobile Parity Baseline

### 10.1 Zero-Stub & Zero-Raw-Literal Hygiene

- **No Raw Literals:** Screen components never hardcode hex/rgb colors or ad-hoc spacing/radius numbers outside semantic tokens.
- **No Lying Controls or Stale Stubs:** Never leave `Planned` placeholders on shipped Desktop surfaces (`docs/structure/60_planned.md`). Every visible control either works end-to-end through `goat2-host` or explicitly states why it is unavailable.
- **Downward-Only Ratchets:** Keep `pnpm check:ratchets` and `pnpm check:i18n` green; lower ratchet baselines (`node scripts/check-ratchets.ts --lower`) whenever cleanup removes legacy violations.

### 10.2 Mobile (`apps/mobile-ios`, `apps/mobile-android`) — Mobile Parity Baseline (Recessed Precision Phase 15)

> The React Native app this baseline was written for is archived (tag `archive-rn-mobile-legacy-20261223`). The tokens, geometry, navigation and typography rules below bind the native apps; React Native component, file and test names below refer to the archived source.

> **Scope Boundary:** Mobile parity updates ship under Recessed Precision Phase 15 (and Live Presence Orb updates under Phase 14) alongside before/after Release Hermes verification on the shared `GOAT Dev iPhone` simulator.

- Shares all Recessed Precision Light/Dark 6-palette surface & ink tokens (`§2.1–§2.2`; reported 288/288 WCAG AA in Roadmap v6 audit), `FE-COLOR-RESTRAINT-01`, `ICON-SYSTEM-01`, `ICON-PROVIDER-01`, `4-group / 13-page` `SETTINGS_ROUTES`, `Pinned -> Priority` ordering, strict 2-line row truncation, `12px` typography floor (`400/500/600`, Korean bold `>= 600`), inline code well styling, Unified 3D GOAT Bot (Native `Animated` + `useAppActive`, zero Reanimated infinite loops on bot faces), and Live Presence Orb velvet sphere parity (`LivePresenceOrb.tsx`).
- Preserves mobile ergonomics: `#F1F2F4` / `#0B0B0D` floor with concentric `24pt` (iOS) / `28dp` (Android) cards (zero default `blur intensity 80`), `44px` single-line hairline pill composer (`[ +  Message (16px)  [Provider SVG]  [Mic]  (↑) ]`, `max(16px, 1em)` input floor to prevent iOS auto-zoom), full-screen pushed chat screens without bottom 4-tab bar, Bottom Sheets (`20px` top radius, `36×4px` grab bar), and `44×44pt` (iOS) / `48×48dp` (Android) touch targets.
- **Mobile Navigation Unification (Wave 3F Contract):** Every route uses a single fixed native header (`Stack.Screen` / `AppBar` — iOS native + Android pinned), with **zero scrolling-away back buttons inside scroll views**, `>= 44×44pt` (iOS) / `48×48dp` (Android) back/action hit targets, and preserved native swipe-back plus unsaved-draft and fullscreen-viewer exit guards.
- **iPad & Pre-iOS 26 (`<= 25`) Compatibility Contract (Wave 4A):** Never rely on iOS 26-only Liquid Glass, native `UISplitViewController` columns (`supportsWorkspaceColumns`), or floating `UITabBar` chrome without an equivalent Recessed Precision opaque fallback:
  - **JS-Split iPad Tab Bar Placement:** When `NativeWorkspaceModeContext` is `false` (iPadOS `<= 25` JS-split, Slide Over, or collapsed sidebar), never constrain `WorkspaceSidebarTabs` to `left: 0, width: listPaneWidth` inside the right pane; span the full pane width with a centered floating Recessed Precision capsule bar (`>= 44×44pt` hit targets, `0.5px` hairline rim, opaque `--color-popover` fill, neutral `--color-thread-hover` (Light) / `--color-thread-selected` (Dark) active pill, and styled compose button), and hide the bar when a detail screen with a composer is pushed over the tab root (while exposing an explicit monochrome Back action and keyboard Back return path in JS-split detail headers).
  - **Zero UIKit `.systemBlue` or Swift `"sparkles"`:** On all iOS versions (including iOS 26+), Swift native controls use geometric SF Symbols (`"bubble.left.and.bubble.right"` for Bots, zero `"sparkles"`) and themed neutral monochrome ink (zero hardcoded `UIColor.systemBlue` / `.systemBlue`, enforced by `colorClassCoverage.test.ts`). On `!NATIVE_LIQUID_GLASS_SUPPORTED`, `V5StackHeader.ios`, sidebar headers, search bars, composer caret tint, `GoatImageViewerController`, and `GoatSegmentedControlView` explicitly apply Recessed Precision neutral foreground and surface tokens.
  - **Pre-iOS 26 Opaque Sheets & Scroll Clearance:** Sheet and inspector headers (`Sheet`, `ReviewSheet`, `GitOverviewSheet`, `ThreadBackgroundWorkSheet`, `ThreadAgentsSheet`, `ThreadQueueControl`, `thread-file-navigator-pane`, `ThreadInspectorHeader`) use opaque `--color-sheet-solid` (`translucent={NATIVE_LIQUID_GLASS_SUPPORTED}`, `titleFontWeight="600"`) while keeping `contentInsetAdjustmentBehavior="automatic"` on scroll views (including `ThreadNavigationSidebar` below stacked Search). All workspace tabs (`Bots`, `Inbox`, `Library`, `Settings`) share `workspace.bottomClearance` on iOS instead of hardcoding phone MuseDock clearance on iPad.
- **iOS V5 Sibling-Header Top-Inset Contract (Wave 4C):** In iOS V5 (`createV5StackNavigator.ios.tsx`), `<V5StackHeader>` and `<NativeColumnContent>` are siblings even when `headerTransparent: false` (`SOLID_HEADER_OPTIONS`), and `NativeColumnContent.ios.tsx` handles horizontal insets only while forwarding `top` through safe area and `HeaderHeightContext`. Every native-header screen body must have **exactly one top-inset owner on iOS** (and `0` extra top padding on Android or embedded/already-inset hosts):
  - **Single-scroll screens:** use `ScreenScrollView` / `NativeScrollView` / `NativeScrollViewMarker` with `contentInsetAdjustmentBehavior="automatic"` and never add manual `headerHeight` `paddingTop` on top of `automatic` (no double-padding on `ConnectionsNew`/`Pair`).
  - **Fixed-top, composite, banner, error, denied, or fallback screens:** wrap once in `NativeHeaderTopInset` (which reads the settled column/provider top inset synchronously and zeroes `top` in downstream `SafeAreaInsetsContext`, `HeaderHeightContext`, and `NativeColumnLayoutMetricsContext` so no child can double-pad), with inner scroll/web/source views set to `contentInsetAdjustmentBehavior="never"` / `headerInsetTop={0}` / `topInsetHandled`.
  - **Overlap-aware feeds (`Thread`, `GoatBot`, `Home`):** gate top clearance on actual iOS sibling-header overlap (`Platform.OS === "ios"`), **never** on `NATIVE_LIQUID_GLASS_SUPPORTED`, preserving scroll anchors, end-follow, and keyboard inset math across iOS versions. Enforced permanently across all 103 registered routes (`95` `Stack.tsx` + `8` `goat-settings-screens.ts`) by `apps/mobile/src/navigation/nativeHeaderTopInset.test.ts`.

#### 10.2.1 Mobile Interaction Craft (`MOB-CRAFT-01`..`MOB-CRAFT-10`)

Binding for `apps/mobile-ios` and `apps/mobile-android`, with the same behavior on both.

- **`MOB-CRAFT-01` Inputs Are Real:** A control that looks like a text field is one. It takes focus where it stands and never opens a page to type in. Only the tab bar yields, and it leaves together with the keyboard, never on press, because a field that moves before the finger lifts loses the tap. Check it with a real tap.
- **`MOB-CRAFT-02` One Input Mode:** Search or Find and the composer never show together. Entering one hides the other and keeps its draft.
- **`MOB-CRAFT-03` The Keyboard Gets Out of the Way:** A tap outside the focused field and a drag into the keyboard close it, on every screen and sheet. Buttons, links and rows keep their tap, and a Korean syllable in progress is kept. iOS: `GoatOutsideTapDismissal` at the app root. Android: `clearFocusOnOutsideTouch()` at the app root and on every sheet with a field. A screen that manages its own keyboard says so with `ownsKeyboard()`. Scrolling never opens the keyboard, so Android does not use `imeNestedScroll`.
- **`MOB-CRAFT-04` Search Never Moves the List:** Search replaces the header in place or sits above the keyboard. The first row stays where it was.
- **`MOB-CRAFT-05` Every Search Field Has an X:** Clearing and leaving look different. With text, a filled X empties the field and keeps the keyboard. Focused and empty, a plain X that reads as closing the search leaves it. Use `GoatSearchClearButton` on both platforms.
- **`MOB-CRAFT-06` One Sheet Header:** One shared component per platform sets the title, the close button and the action, so no two sheets differ. GOAT's choice is a centered title, close on the leading side and at most one action on the trailing side. Neither Apple nor Material requires a centered title. On iOS a sheet is attached to the page, never to a section or row of a list: the keyboard moves those, and the sheet closes.
- **`MOB-CRAFT-07` Two Trailing Actions at Most:** A header shows at most two trailing controls, the `...` menu included. Everything else goes into that menu. This is GOAT's own rule and stricter than either platform's guidance.
- **`MOB-CRAFT-08` Ask Once:** A consent question names the real recipient and appears once for each computer and provider. Late names and loading states never ask again. A recipient that is really new always asks, and an agreement about an unknown provider never covers a named one.
- **`MOB-CRAFT-09` New Chat Is the Chat:** A new chat and an open one share the header, the composer and the canvas. The first send moves nothing.
- **`MOB-CRAFT-10` Act Once:** A double tap does what one tap does. An action that sends, creates or costs something ignores a repeat while the first one runs, and a page that is already on top is not opened again. Doing it again on purpose stays possible.

---

## 11. Pre-Ship Verification Checklist & Shipped PR Ledger

Before landing any UI change, verify Light & Dark modes (plus narrow `768px` desktop viewport) against the 10 Design Invariants (`INV-01..INV-10`). Shipped Recessed Precision ledger on `goat2`:

- **Phase 01 Canon & Live Orbs Spec:** `#6234`
- **Phase 02 Shared Tokens, 6 Palettes & Retina Hairlines:** `#6241`
- **Phases 03–05 Flush-Dock Shell, Concentric Terminals Tray & 4-State Keycap:** `#6248`
- **Phases 06–08 Opaque-Default Overlays, Unified Menus & 11-Item Thread Menu:** `#6247`
- **Phases 09–10 Work-Log 6 Micro-Glyphs, Mid-Dot Dedupe & Command Cleanup:** `#6246`
- **Phases 11–12 Artifacts Kit, Zero Side Stripes & Composer 14px Alignment:** `#6255`
- **Phases 13–14 Unified 3D GOAT Bot, Spherical Eye Projection & Velvet Live Orbs:** `#6249` (+ `#6277` mobile `connecting` split eye art)
- **Phase 15 Mobile Recessed Precision Parity:** `#6260`
- **Phases 16–17 SettingsGroup, Primitives, Fleet/Board/Inbox 12px Floor & Resting Motion:** `#6257`
- **Wave 3A Shared Palettes, Desktop Material Policy, Rust `html_bootstrap` Parity & Skills Sync:** `#6267`
- **Wave 3B Secondary Web Surfaces & Artifact Chrome:** `#6268`
- **Wave 3D Composer Popovers, Model Picker, Effort Segmented Control & Thread Details:** `#6276`
- **Wave 3E Web Settings Progressive Disclosure & Wall-of-Noise Cleanup:** `#6278`
- **Wave 3C Central Solar Glyph/CSS Cleanup, Offscreen Orb Gate & Canon Sync:** `#6283`
- **Wave 3F Mobile Navigation Unification:** `#6281`
- **Phase 18 Final Integration Gate (Permanent CI Ratchets, Live Verification & Frame-Time Benchmark):** this wave (`goat2` PR; `scripts/lib/ratchet-recessed-precision.ts`, `apps/web/src/__tests__/recessedPrecisionGate.test.ts`, `apps/web/src/__tests__/recessedPrecisionGate.browser.test.tsx`, `docs/design/devlog/2026-12-18-recessed-precision-phase18-final-gate.md`)

Verification gates for every UI PR:

- [x] **Control Order Freeze:** Topbar, 44px rail, Threads sidebar, and composer footer preserve existing control order and behavior (`#6248`, `#6276`).
- [x] **Flush-Dock Shell & Seam Grammar (`INV-04`, `INV-05`, `INV-06`):** 3-step Rail -> Sidebar -> Well (`#6241`, `#6248`), `0px` outer margin, double bottom-left `14px` left-arc seams + `--hairline-width` (`0.5px` Retina), concentric `14 - 6 = 8px` `Terminals` tray with zero horizontal cut line (`#6248`), bounded resize handle (`54px/14px` in Threads, `14px/14px` in frame sidebars), 100% opaque default overlays (`#6247`, `#6267`, Phase 18 `KeybindingsSettings.tsx` & `SpacesChip.tsx`; Liquid Glass opt-in only), intact `KEYCAP-DEPTH-01`.
- [x] **Monochrome, Zero AI-Slop SVGs & Iconography (`INV-01`, `INV-02`, `INV-03`, `INV-09`):** Zero chromatic primary buttons/tabs, zero `border-s-2` side-accent bars (`#6255`, `#6283`), zero nested pill borders (`#6255`, `#6276`), zero AI-slop SVGs (`✨`, `👻`, `🚀`, `🧠`, `⌘`-for-terminal), unified `1.75px` geometric UI SVGs + `1.5px` `›_` terminal / 6-kind work-log micro-glyphs (`#6246`, `#6283`), `@goat2/provider-icons` on all model surfaces, unified seamless `@goat2/bot-face` with zero medallion backing (`#6249`, `#6260`, `#6277`; app icon & brand mark stay 2D).
- [x] **2-Line Menus, Effort Slider & Progressive Disclosure (`UX-STATE-01`):** Fixed `16px` icon gutter + `13px` semibold Title / `12px` muted Description + right checkmark (`✓`) on flat menu rows only, `12px`/`4px`/`8px` concentric geometry, `:focus-visible`-only rings (`#6276`), full-bodied concentric effort slider with `EffortSegmentedControl` retired (`#6332`), 1-line Settings summaries with raw paths inside `Details` and security/approval exceptions always surfaced (`#6278`).
- [x] **Typography & Truncation (`INV-07`):** `>= 12px` hard reading floor clamped across `12px`/`14px`/`16px` root sizes (`#6257`, `#6268`, `#6283`, Phase 18 web sweep; non-reading icon-corner indicator badges `--text-4xs`/`--text-5xs` are the sole documented badge exceptions), Korean sans stack + bold `>= 600`, `12px` 1-line truncated launch fold, strict 2-line sidebar rows (`ROW-TRUNCATE-01`), `400/500/600` weights only.
- [x] **Motion, Orbs & Stability (`INV-10`):** Pure CSS `:hover` (`0ms`/`90ms`), `0ms` split dividers and pane rails with a `55ms` sidebar seam, `80ms` (`12 × 30°`, `960ms` full rotation, single shared timer, zero compositor layers) discrete sidebar running ring, zero CSS `transition: all` / standing `will-change` on `ui/button.tsx` & `ui/dialog-styles.ts` / `box-shadow` transitions across web CSS and `components/ui/*.tsx` (`#6283`, Phase 18), `<= 1` moving bot face per runtime screen (`#6249`, `#6260`; `Face Picker` / `Gallery` `alwaysAnimate` previews are the sole documented exception), Live Voice velvet sphere with `450ms` silence-stop + offscreen `IntersectionObserver` pause gate + reduced-motion stillness (`#6249`, `#6283`), `timeline/rowVisibility.css` `content-visibility: auto`, zero streaming remount/opacity flicker (`RENDER-STABILITY-01`), zero bot-send scroll jump (`RENDER-STABILITY-02`).
- [x] **Settings, Memory & Content Hygiene:** 4 groups · 13 pages, `720px` single-column stack + `>` drill-down, open TipTap 3 Live WYSIWYG Memory, AA syntax/diff washes (`11–13%`), unified inline thread reference pills (`INLINE-THREAD-REF-01`), synced Web/Rust Inline Visualize bootstrap (`#6255`, `#6267`), zero `redesign:`/`redesignEnabled` web debt, `pnpm check:ratchets` (incl. `recessed-precision-web-invariants` `0 / 0`) and `pnpm check:i18n` green.
- [ ] **GOAT Design Philosophy (`PHIL-01..07`, §1.3):** Every changed surface answers the seven review questions in §1.3 on desktop, web and mobile. Open findings and their follow-up bundles live in `docs/design/devlog/2026-12-18-goat-design-philosophy-full-audit.md`.
- [x] **Mobile Navigation Unification (Wave 3F, `#6281`):** Single fixed native header (`Stack.Screen` / `AppBar`) across every route with zero scrolling-away back buttons inside scroll views, `>= 44×44pt` hit targets, and preserved swipe-back / unsaved / fullscreen guards.
- [x] **Phase 18 Final Integration Gate & Measured Production Baseline (2026-12-18):**
  - **Permanent CI Regression Guards:** `recessed-precision-web-invariants` (`0 / 0` in `scripts/ratchets.json`), `apps/web/src/__tests__/recessedPrecisionGate.test.ts` (`768 / 768` WCAG 2.2 AA pairs across 6 palettes × Light/Dark, 1:1 synced with `@goat2/client/theme-palettes`), and `apps/web/src/__tests__/recessedPrecisionGate.browser.test.tsx`.
  - **Live Production Bundle Verification (`apps/web/dist`, Playwright Chromium `1440×900 @2x` & `768×900` on macOS):** `0` console/page errors across Bot Home, Active Live Voice Orb, Threads (Work-Log + Terminals tray + Composer popovers), Settings (`Providers > Hooks` + `Appearance` 6 palettes), and `768px` narrow desktop; `0` active `backdrop-filter` elements in default Light/Dark; `1 / 10` animating bot faces on Bot Home (`<= 1`); `0` idle rAF callbacks over `2,000 ms`; `0` missed 60Hz main-thread rAF frames (`>= 33.34 ms`) across `480` active scroll rAF intervals (`v1-minimap` Dark/Light, `many-threads` 140-row sidebar, `bot-long-answer`: `p50 = 16.70 ms`, `p95 = 16.70–16.80 ms`, `p99 = 16.80 ms`, `max = 16.80 ms` at headless Chromium's locked 60Hz vsync; main-thread rAF intervals measure callback cadence, not GPU compositor presentation drops).
  - **`NOT RUN` (Hardware Boundaries):** Physical 120Hz ProMotion display pacing (`> 8.33 ms` headless Chromium values reflect 60Hz vsync lock, not 120Hz drops) and physical Android hardware visual verification.
