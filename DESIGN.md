# GOAT 2 Design Philosophy, System & IA Specification

> **Status:** Canonical UI Single Source of Truth (Phase 1 Desktop/Web shipped specification; Phase 2 Mobile parity baseline)
> **Applies to:** `apps/web/`, `apps/desktop/`, `packages/provider-icons/`, `packages/bot-face/`, Inline Visualize Runtime (`crates/goat2-host-assets/`), and `apps/mobile/` (Phase 2)
> **Related:** [Motion specification](docs/MOTION.md) · [Architecture & product decisions](docs/DECISIONS.md) · [Design skill reference](.agents/skills/goat2/references/design-system.md)

Every coding agent, designer, and reviewer touching GOAT 2 UI reads this document before modifying screens, chrome, styles, or navigation. New surfaces and components must derive deterministically from this specification rather than inventing local colors, radii, layouts, or interaction patterns.

---

## 1. Philosophy: Recessed Precision / Layered Neutral

GOAT 2 is a high-density Agentic Development Environment (ADE) built for eight-hour sessions orchestrating multiple agents, threads, diffs, and machines — paired with a lightweight mobile companion. Its visual language is **Recessed Precision / Layered Neutral** (Tactile Instrument):

- **Identity:** Warm neutral (Light) and charcoal (Dark) surfaces with whisper-close tonal stepping, razor-sharp `1px` seams, and selective tactile depth reserved strictly for active objects.
- **Dial Settings:**
  - `DESIGN_VARIANCE`: `3` (predictable, instrument-grade spatial stability across repeated daily workflows)
  - `MOTION_INTENSITY`: `2` (tool-class responsiveness; `scroll-driven = 0`; tactile pointer and state feedback only)
  - **Density:** Desktop `D8` (Developer Console) · Mobile `D4` (Productivity Companion)

### 1.1 Absolute Freeze Invariant (Control Order & Behavior Freeze)

Never alter the control arrangement, keyboard shortcuts, or host behavior of existing workspace chrome (composer footer, 40px topbar, 44px far-left rail, sidebars, right panel) unless explicitly requested. Preserve user muscle memory 100%; UI work concentrates on material depth, the docked left-rounded `14px` nested sheets with whisper-quiet idle rims and hover-reveal resize borders, pervasive SVG craft, typography density, snappy hover/streaming stability, content legibility, and unified IA.

### 1.2 Seven Core Principles

1. **Pure Monochrome Ink Primaries (`FE-COLOR-RESTRAINT-01`):** Every primary interactive control (send button, primary CTA, active row, active tab/segment, toolbar icon, inline visualize control) uses pure theme-neutral ink (`--fg-primary` / `--fg-on-primary` or neutral tonal steps). Chromatic hue is permitted **only** for:
   - Live signals: Needs-you / Unread (`--signal-needs`: `#356BA3` Light / `#87ADD5` Dark) and Needs sign-in / Needs repair / Destructive (`--signal-danger`: `#BE4545` Light / `#D99595` Dark). Failed and done thread states remain neutral ink/grey, never red/green.
   - Keyboard focus rings and prose hyperlinks (`--signal-needs`).
   - Bot face avatars (`@goat2/bot-face`), real provider marks (`@goat2/provider-icons`), syntax/diff/chart data series (`--chart-1..6`), and Fleet machine health/load heat (`#34C759` online, orange/red thermal load inside Fleet only).
2. **Pervasive Crisp SVG Iconography (`ICON-SYSTEM-01` & `ICON-PROVIDER-01`):**
   - `ICON-SYSTEM-01`: All navigation items, Settings groups/pages, Memory tree nodes, Thread Details, `Priority` sort (`•••`) and clear-read (`≡✓`) controls, and toolbar actions use unified **`1.75px` stroke `currentColor` monochrome SVGs**. Never use emoji, raw ASCII pseudo-glyphs (`›`, `▾`), or 2-letter uppercase project monograms (`[AS]`).
   - `ICON-PROVIDER-01`: Every surface identifying a model or agent — desktop composer, mobile 1-line composer, sidebar thread rows, Usage quota rows, and model picker — must render the real **`@goat2/provider-icons`** SVG mark.
   - Every bot avatar renders with **`@goat2/bot-face`** — never initials, emoji, or generic silhouettes.
3. **Docked Left-Rounded `14px` Nested Sheets & Whisper-Quiet Hover-Reveal Rims (`WELL-DOCK-01`, `KEYCAP-DEPTH-01`):**
   - Tonal shell-to-sidebar-to-well separation: Light `#EFEFEE` outer shell (Topbar + Rail) -> `#F7F7F6` whisper-subtle sidebar -> `#FFFFFF` docked workspace well; Dark `#222222` outer shell -> `#1B1B1B` whisper-subtle sidebar -> `#151515` docked workspace well. Zero right/bottom floating moat (`margin: 0`).
   - Both `[data-card]` / `[data-workspace-bg]` (Sidebar sheet) and `[data-main-well]` (Primary workspace sheet) round ONLY their left corners (`border-top-left-radius: 14px; border-bottom-left-radius: 14px;`), dock flush to the right and bottom window edges (`0px`), and use whisper-quiet `1px` idle rims (`--shell-rim` 4.8–5.2%, `--well-rim` 5.5–6%) with `overflow: clip` (zero `box-shadow`, zero `backdrop-filter`, zero bottom merge-fade overlay layer).
   - Hovering, focusing, or dragging the sidebar resize handle (`top: 54px; bottom: 14px` in Threads, `top: 14px; bottom: 14px` in frame sidebars) sets `data-edge-hover="true"` directly on `[data-main-well]` (zero `:has()`, zero React re-renders) to smoothly illuminate the curved divider rim (`--well-rim-hover`, 24–26%) alongside the bounded `1.5px` resize rail.
   - Intact tactile keycap depth on active objects without clipped top edges.
4. **Zero Decorative Chrome (`FE-GRADIENT-02`, `FE-SIDE-ACCENT-01`, `FE-BORDER-SHADOW-01`, `FE-PILL-NEST-01`):**
   - No gradient washes or muddy drop shadows on opaque panels.
   - No single-side colored accent stripes (`border-s-2` / left bars) on selected rows, callouts, or blockquotes.
   - No resting borders/backgrounds on inner composer chips or resting list rows.
5. **Lineless Topbar Alignment & Frozen Chrome:** Topbar controls align cleanly with the sidebar boundary without vertical divider bars; right 4-chip order is frozen; no notification bell in the topbar.
6. **Tokens, Not Literals (`FE-COLOR-TOKEN-01`, `FE-COLOR-FALLBACK-01`):** Screens consume semantic/component CSS tokens only — zero hardcoded hex, rgb, or arbitrary pixel literals in view code. Define Hex fallbacks before `@supports (color: oklch(...))` declarations where OKLCH is used.
7. **Operate vs Configure Clarity (`IA-RULE-01`):** Daily operational workspaces (including the unified `Fleet` control center) live on the 44px Left Rail. Persistent policies, credentials, integrations, and host permissions live in Settings. Contextual creation/switching uses lightweight sheets or popovers.

---

The web and desktop shell resolve these roles in `apps/web/src/app.css`. The default palette in `packages/v1/shared/src/themePalettes.ts` supplies the mobile theme generator, Appearance previews and embedded visualizations.

## 2. Four-Tier Surface Hierarchy & Exact Token Table

Every UI element maps to exactly one tier in the Surface Decision Tree:

```text
Surface role?
├─ 1. Outer Window Chrome & Secondary Navigation (44px Rail, 40px Topbar, 236px default / 168px min Sidebar)
│    └─ L0-Shell (#EFEFEE Light / #222222 Dark) + L0.5-Sidebar (#F7F7F6 / #1B1B1B, 14px left-rounded, whisper rim)
├─ 2. Right Inspector (292px Right Inspector)
│    └─ L0.5-Inspector: Calm secondary surface inside or beside the docked well
├─ 3. Primary Workspace (Threads, Bots, Fleet, Inbox, Pulls, Usage, Memory, Settings body)
│    ├─ Pane boundary ──► L1-Well: Docked left-rounded 14px sheet (#FFFFFF Light / #151515 Dark)
│    │                    1px whisper rim on top & left (illuminates on resize hover), 0px right/bottom inset, overflow: clip
│    └─ Internal prose / tool logs / settings body ──► L1-Flat: Open transparent canvas (no card boxing)
├─ 4. Direct Manipulation & Active Objects
│    ├─ Composer ──► L2-Card: Single-layer 14px tactile card (#FFFFFF Light / #222222 Dark)
│    │               Uniform 1px border + interior 1px top catchlight + subtle --composer-float
│    ├─ User Message Bubble ──► L2-Bubble: Neutral matte fill (14px radius, 1px hairline border)
│    ├─ Threads / Settings sidebar actions ──► flat 1px rim (8px radius)
│    └─ Resting rows / auxiliary buttons / inner composer chips / topbar icons ──► Flat Borderless
└─ 5. Ephemeral Floating Layer (Menu, Popover, Tooltip, Dialog, Bottom Sheet)
     └─ L3-Overlay: #FFFFFF Light / #2B2B2A Dark, 1px crisp rim + grounded shadow, portal z-index
```

### 2.1 Surface, Border & Elevation Tokens

| Semantic Token | Layer / Role | Light (Warm neutral) | Dark (Charcoal) |
|---|---|---|---|
| `--surface-shell` | L0 Outer shell (Topbar, Rail) | `#EFEFEE` | `#222222` |
| `--surface-sidebar` | L0.5 Whisper-subtle docked left-rounded sidebar surface | `#F7F7F6` | `#1B1B1B` |
| `--surface-well` | L1 Docked left-rounded `14px` primary workspace well | `#FFFFFF` | `#151515` |
| `--surface-code-well` | L1 Code, Diff, Inline Visualize & grouped inset well | `#F7F7F6` | `#1B1B1B` |
| `--surface-bevel-outer` | L2 Segmented control track | `#F1F1EF` | `#222222` |
| `--surface-bevel-inner` | L2 Single-layer Composer & tactile keycaps | `#FFFFFF` | `#222222` |
| `--surface-user-bubble` | L2 User utterance bubble | `#F1F1EF` | `#262625` |
| `--surface-row-hover` | Resting row / control `:hover` tint | `rgba(0, 0, 0, 0.038)` | `rgba(255, 255, 255, 0.048)` |
| `--surface-row-selected` | L2 Active selected row keycap fill | `#EAEAE8` | `rgba(255, 255, 255, 0.072)` |
| `--surface-popover` | L3 Menu / Popover / Dialog | `#FFFFFF` | `#2B2B2A` |
| `--well-rim` | L1 Floating `14px` rounded well `1px` 4-side hairline rim | `rgba(0, 0, 0, 0.065)` | `rgba(255, 255, 255, 0.068)` |
| `--border-subtle` | `1px` hairline divider & table border | `rgba(0, 0, 0, 0.068)` | `rgba(255, 255, 255, 0.070)` |
| `--border-bevel-outer` | L2 Segmented track rim | `rgba(0, 0, 0, 0.068)` | `rgba(255, 255, 255, 0.070)` |
| `--border-bevel-inner` | L2 Composer / bubble / keycap uniform 4-side `1px` rim | `rgba(0, 0, 0, 0.092)` | `rgba(255, 255, 255, 0.105)` |
| `--border-strong` | Resize rail active indicator & strong rim | `#C4C4C0` | `#454544` |
| `--bevel-highlight` | L2 Interior `1px` top catchlight (`inset 0 1px 0`) | `rgba(255, 255, 255, 0.92)` | `rgba(255, 255, 255, 0.085)` |
| `--bevel-contact-shadow` | L2 Tight grounding contact shadow | `rgba(0, 0, 0, 0.035)` | `rgba(0, 0, 0, 0.45)` |
| `--composer-float` | Subtle floating elevation for desktop composer card | `0 2px 6px rgba(0, 0, 0, 0.045), 0 10px 24px -12px rgba(0, 0, 0, 0.09)` | `0 3px 10px rgba(0, 0, 0, 0.58), 0 12px 28px -10px rgba(0, 0, 0, 0.82)` |

### 2.2 Ink & Signal Tokens (WCAG 2.2 AA Verified)

| Semantic Token | Light | Dark | Light Contrast (Well / Shell) | Dark Contrast (Well / Shell) | Rating |
|---|---|---|---|---|---|
| `--fg-primary` | `#222221` | `#EAE9E6` | `15.92:1` / `13.84:1` | `15.04:1` / `13.10:1` | AAA / AAA |
| `--fg-on-primary` | `#FFFFFF` | `#151515` | `15.92:1` | `15.04:1` | AAA / AAA |
| `--fg-secondary` | `#424240` | `#CFCFCC` | `10.07:1` / `8.75:1` | `11.70:1` / `10.19:1` | AAA / AAA |
| `--fg-muted` | `#646460` | `#A5A4A0` | `5.94:1` / `5.17:1` | `7.32:1` / `6.38:1` | AA / AA |
| `--fg-faint` | `#696965` | `#959591` | `5.51:1` / `4.79:1` | `6.07:1` / `5.29:1` | AA / AA |
| `--signal-needs` | `#356BA3` | `#87ADD5` | `5.55:1` / `4.82:1` | `7.80:1` / `6.79:1` | AA / AA |
| `--signal-danger` | `#BE4545` | `#D99595` | `5.09:1` / `4.42:1` | `7.55:1` / `6.58:1` | 3:1+ UI / AA |
| `--signal-danger-text` | `#BE4545` | `#D99595` | `5.09:1` / `4.42:1` | `7.55:1` / `6.58:1` | 3:1+ UI / AA |

- **Selected-Row Promotion Rule:** Inside `--surface-row-selected`, promote timestamps and secondary metadata one step from `--fg-faint` to `--fg-muted` so contrast stays comfortably above `5:1` in both themes.
- **Retired State Hues:** Never use green or red for thread completion/failure status dots (`--color-done` / `--color-decide` are retired). Green `#34C759` and thermal load orange/red are permitted only for Fleet machine health telemetry.

---

## 3. Docked Well Geometry, Bounded Resize & Selective Depth Budget

### 3.1 Docked Left-Rounded `14px` Nested Sheets & Hover-Reveal Rim (`WELL-DOCK-01`)

Topbar and far-left Rail sit on `--surface-shell`. Inside, the Sidebar sheet (`[data-card]` / `[data-workspace-bg]`, `--surface-sidebar`) and every primary workspace (`Threads`, `Bots`, `Inbox`, `Usage`, `Pulls`, `Routines`, `Fleet`, `Settings` — `[data-main-well]`, `--surface-well`) dock flush to the right and bottom window edges (`0px` gap) with **left-only `14px` rounding** (`border-top-left-radius: 14px; border-bottom-left-radius: 14px;`) and whisper-quiet `1px` idle rims (`--shell-rim`, `--well-rim`):

```css
[data-main-well] {
  background-color: var(--surface-well);
  border-top: 1px solid var(--well-rim);
  border-left: 1px solid var(--well-rim);
  border-top-left-radius: 14px;
  border-bottom-left-radius: 14px;
  overflow: clip;
  transition: border-color 140ms ease;
  /* ThreadFrame: top 40px, right 0, bottom 0, left 0 */
  /* P.Frame: margin 0 inside docked left-rounded [data-card] */
  /* Hover/drag on sidebar resize edge sets data-edge-hover="true" -> --well-rim: var(--well-rim-hover) */
  /* FORBIDDEN on well: box-shadow, backdrop-filter, filter, extra overlay layers */
}
```

Keeping `[data-main-well]` strictly to a pure `1px` top/left border, left-only `14px` radii, and `overflow: clip` (with zero floating moat, zero drop shadows, zero blur filters, and zero `:has()` hover selectors) keeps frame pacing locked at 60fps while maximizing usable viewport area.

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
  border-radius: 14px;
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
| **YES 1** | Floating 4-Corner `14px` Rounded Main Well inside Seamless Outer Shell | Unified `--surface-shell` (Topbar + Rail + Sidebar, zero vertical divider) + floating `14px` 4-corner `1px solid var(--well-rim)` well with `8px` right/bottom inset and zero shadows/filters |
| **YES 2** | Single-Layer Tactile Composer Card (`14px`) | Uniform `1px` rim + interior top catchlight + `--composer-float`, `20px` bottom offset (no double border) |
| **YES 3** | User Message Bubble (`14px`) | `--surface-user-bubble` + uniform `1px` hairline rim |
| **YES 4** | Unified Pane Resize Handles (4 types) | `8–10px` hit zone + `55ms` intent delay + `90ms` `scaleY/X` `1.5px` rail + adjacent seam highlight |
| **NO** | Threads and Settings header actions, Settings selection | Flat outline on actions, neutral fill on selection; 8px radius |
| **NO 1** | Agent Prose Responses | Open flat canvas; zero card boxes, backgrounds, or shadows |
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
- **Native window controls:** The desktop shell reserves the caption-button area reported by Electron. On macOS the left cluster follows the traffic lights. On Windows and Linux it follows the available titlebar rectangle. The chat header or the right panel tab row owns the trailing inset, whichever touches the window edge.
- **Right 4-Chip Order (Frozen):** `[Side chat] [Thread details] [Terminal] [Right panel]`.

#### Shell icon buttons and working examples

| Part | Measurement | Placement |
|---|---:|---|
| App-owned icon button | 28 × 28 px | Center vertically in the 40 px titlebar (6 px above and below). |
| Navigation glyph | 16 × 16 px | Center in its button. Rail portraits and status badges keep their own artwork sizes. |
| Adjacent icon buttons | 4 px gap | Apply inside the history group as well as between groups. |
| Outer gutter | 8 px | With no native controls on the left, the toggle sits at x=8, directly above the 44 px rail's center at x=22. With native controls, measure from the free titlebar rectangle. |

Use the `--chrome-control-size`, `--chrome-icon-size`, and `--chrome-control-gap` tokens in `apps/web/src/app.css` for desktop shell buttons. The history buttons keep their positions when disabled. Opening the sidebar moves the logo to the end of the sidebar column. The toggle and history stay in place.

**Working examples.** Run the web development server and open [the design system gallery](apps/web/design-system/index.html) at `/design-system/`. Switch between Bot expanded, Bot collapsed and Threads. Each example runs the production components with fixture data. Use Tab to inspect focus, press Space on the toggle, or resize the window to check the compact layout. The browser preview includes simulated traffic lights. Use the local Electron app for native caption placement.

| Windows · sidebar expanded | Windows · sidebar collapsed |
|---|---|
| ![Expanded sidebar with the GOAT logo at the far edge](docs/design/titlebar-expanded.png) | ![Collapsed sidebar with the GOAT logo beside Forward](docs/design/titlebar-collapsed.png) |

**[Decision Log]**

- **Purpose.** Keep shell navigation in the same place as the person switches screens.
- **Constraint.** The generated Paper bot header, v1 history buttons, and thread header each supplied their own dimensions. Native caption buttons occupy different parts of the window.
- **Alternatives.** Considered changing each board export and adding a second static component gallery.
- **Choice.** Share the shell size tokens, size the v1 width probe to match its visible row, and reuse real app scenes for examples.
- **Reason.** Generated boards can be replaced during an import. The GOAT 2 seam owns its shell overrides and retains v1 navigation behavior.
- **Trade-off.** Real scenes exercise keyboard and layout behavior but use browser caption simulation in the gallery. The Windows images above show native desktop placement.

### 4.2 Far-Left Rail (`44px`) & 9-Screen Parity Map

The `44px` rail uses monochrome `1.75px` SVGs and the main bot’s `@goat2/bot-face`. The table lists the default order. People can drag any navigation icon, including Threads, More and bots pinned from More, onto another icon to move it to that position. With an icon focused, Alt+Shift+Up/Down moves it one position. The order persists on this client. More’s reset restores the default order and visibility while keeping pinned bots. Account / Settings starts in the footer. Dragging it into the navigation list saves its new position. Drag it back onto the outlined bottom slot to restore its dock. Alt+Shift+Down past the final icon also docks it. Host and update status stay pinned in the footer (`z-index: 30`).

Hover and keyboard focus emphasize the glyph itself on every enabled rail button, including the active destination and footer controls. Light surfaces darken the glyph, dark surfaces brighten it. Bot portraits and host pressure keep their own colors, and the change applies only to the drawing so notification badges retain their contrast.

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
- **Header Controls (Threads and Settings):** Measure the first row 8px from the outer top and left edges. Search comes first; the main action and any auxiliary button come second. Both rows are 32px tall, separated by 4px. Align the 14px leading icons and the 13px text in both rows. Header actions have a flat 1px rim and 8px corners.
  - **Row 1:** Inline `Search` field + `[Folder View]` monochrome SVG icon button.
  - **Row 2:** **`+ New chat`** flat action (`⌘N` hint auto-hides via `@container` at `<= 205px`) + **`[Activity View]`** monochrome SVG icon button aligned 1:1 vertically beneath `[Folder View]`.
- **Section Order (Immutable):**
  1. **`Pinned`** — always first when non-empty, in user drag order.
  2. **`Priority (N)`** — rank 0 needs-you, rank 1 running, rank 2 unread finished. Header retains sort (`•••`) and clear-read (`≡✓`) `1.75px` monochrome SVGs. Child threads launched by a parent fold under the parent row on a **pinned `12px` single-line truncated launch fold** (`› N threads · M running`, `min-w-0 truncate`, `shrink-0` status dots — never wraps to 2 lines even at `168px`).
  3. **Bottom `Threads N ^` Collapsible Shelf Button** — clickable shelf footer at `z-index: 30` (collapsed by default, persisted per user), showing settled/idle threads.
  - **No fake `Recent` section.**
- **Strict 2-Line Row Truncation (`ROW-TRUNCATE-01`):** Every thread row renders exactly two single-line truncated rows (`min-w-0 truncate`): Line 1 (`13px`, leading `@goat2/provider-icons` SVG, title, status/age/hover actions, blue needs-you dot) + Line 2 (`12px`, project folder, origin/PR badge, remote machine indicator). Never wrap titles to 2 lines and never add a 3rd preview line.

### 4.4 Bot Right Inspector (`292px`)

- **Header:** Top-left borderless Settings/Edit icon button (`-> /settings/bots?botId=`) and top-right borderless Close icon button; centered `56px` `@goat2/bot-face` avatar + centered bot name (`15px / 600`). No duplicate bottom `Customize` card.
- **Tabs:** Centered neutral segmented pill (`Home` / `Library`, `FE-COLOR-RESTRAINT-01`).
- **Empty-Section Collapse:** Omit empty `Tasks` / `Routines` blocks completely; when zero exist, render a single compact `+ New routine` action link.
- **Onboarding Banner:** At most one compact dismissible single-line inline banner (disappears immediately when dismissed).
- **Computers & Library:** Render `Computers` inside one `--surface-code-well` container (`10px` radius, `1px` internal row dividers) showing at most 3 rows + `Show more` / `Manage machines`. `Library` uses an inline search bar + neutral `All · Media · Files` filter pills + date-grouped list (`Today`, `This week`, `Older`).

---

## 5. Composer & New Chat Contract

### 5.1 Unified Single-Layer Composer (Threads & Bots)

Threads and Bots share **one** unified composer component (`ComposerSurface` / `V1ThreadComposer`). Bots hide only the thread-specific `Full access` slot.

- **Card Geometry:** Single-layer `14px` card (`--surface-bevel-inner` `#FFFFFF` Light / `#222222` Dark), uniform `1px` border (`--border-bevel-inner`), interior `1px` top catchlight, subtle `--composer-float`, floating `20px` above the bottom edge at `z-index: 30`. Never wrap in a second outer frame.
- **Two-Row Layout:** Row 1 = editor (resting height 1 line, grows with content); Row 2 = frozen control bar.
- **Frozen Control Order:**
  - **Left:** `[+]` -> `[Full access]` *(thread-only)*
  - **Right:** `[Context Ring]` -> `[Provider SVG + Model]` -> `[Effort]` *(or unified Model/Effort/Speed panel)* -> `[Mic]` -> `[Send / Stop]` (`26×26px` monochrome ink keycap, `--fg-primary` fill / `--fg-on-primary` glyph, `ms-[3px]`).
  - Provider weekly quota rings do **not** appear in the composer (Usage screen only).
- **Compact Footer Spacing:** Outer padding `ps-1.25 pe-1.5 pb-1.25` (`5/6/5px`), left group `gap-0`, right group `ms-0 gap-0.5`, inner controls `gap-0.75 px-1 h-[26px]` (icon buttons `24px`, borderless at rest, flat `:hover` tint).

### 5.2 New Chat Empty State & `NEW-CHAT-MODEL-01`

- **Compact `NewThreadToolbar`:** Displays the **GOAT logo SVG** centered directly above `What should we build in [project v] ?`, optional `or start without a project`, the unified composer card, and the compact sub-tray (`This machine v · Local v · branch v`). Preserve existing project/branch/machine behavior 100%.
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
- **Universal Return (`IA-RULE-04`):** `<SettingsNav>` pins **`<- Back to [prev] (Esc)`** in the second row below the search field. Pressing it, `Esc`, or `⌘,` returns to `ui.returnContext` in one action. The return button uses a flat surface with one thin neutral border. Hover adds a row tint and keyboard focus shows the shared focus outline.
- **Scope Preservation:** Every cross-link and redirect inside Settings must preserve `?scopeMachine=`. `SettingsScopeBar` mounts automatically from `SETTINGS_ROUTES` metadata.
- **Single Search & Mandatory States (`UX-STATE-01`):** One search input at the top of `<SettingsNav>` (shared with `V1CommandPalette`, zero duplicate search bars inside page bodies). Every page implements `SettingsPageLead`, `SettingsDirtyBar`, `SettingsDangerZone` (where destructive), and all six `UX-STATE-01` states: Loading skeleton, Empty CTA, Error preserving user input, Offline, Remote Unavailable, and Permission tri-state.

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

### 8.1 Typography Scale (`DEFAULT_INTERFACE_FONT_SIZE = 14px`, `FE-TYPO-FLOOR-01`)

- **Fonts:** UI `--font-sans`: `-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Inter", system-ui, sans-serif`; Code `--font-mono`: `"SF Mono", "JetBrains Mono", Menlo, Consolas, monospace`.
- **Hard Floor & Weights:** Never render text below **`12px`** anywhere on Desktop or Mobile (`FE-TYPO-FLOOR-01`). Restrict weights to `400`, `500`, and `600` (no `700`/`800`). Use `letter-spacing: 0` on Korean body copy and `font-variant-numeric: tabular-nums` on counts, timers, quotas, and diff line numbers.

| Role | Size | Line Height | Weight | Notes |
|---|---|---|---|---|
| Root Interface Base (`DEFAULT_INTERFACE_FONT_SIZE`) | `14px` | `1.5` | `400` | Down from `16px`; compact instrument scale |
| `40px` Topbar Breadcrumb | `13px` | `18px` | `400` / `500` | Project muted `400`, title ink `500`, tracks sidebar edge |
| Pinned Launch Fold Header (`N threads · M running`) | **`12px` (pinned)** | `16px` | `500` | Strict 1-line `min-w-0 truncate`, `shrink-0` dots |
| Sidebar Thread Row (Title / Meta) | `13px` / `12px` | `18px` / `16px` | `500` (`600` active/unread) / `400` | Strict 2-line truncation (`ROW-TRUNCATE-01`) |
| Chat Prose (Agent & User) | `13.5–14px` | `1.6` | `400` | `--chat-content-max-width`: `52rem` (`832px`) default (`wide: 72rem`, `full: 100%`), `text-wrap: pretty` |
| Inline Code (`:not(pre) > code`) | `12.5px` | `1.45` | `400` | `--surface-code-well` + `1px` inset border, `6px` radius |
| Work Logs & Tool Call Rows | `12px` | `1.55` | `400` (tool `500`) | Open flat canvas, `tabular-nums` |
| Code Blocks & Diff Views (`DEFAULT_CODE_FONT_SIZE`) | `13px` | `1.55` | `400` | `font-mono`, `tabular-nums` |

### 8.2 Motion & Snappy Hover (`MOTION-HOVER-01`)

Full motion choreography lives in [docs/MOTION.md](docs/MOTION.md). Binding rules for every interactive surface:

- **100% Pure CSS `:hover`:** Never update React state via `onMouseMove` / `onMouseEnter` to highlight list rows. Reserve JS highlight state (`data-keyboard-highlighted`) strictly for keyboard arrow navigation (`ArrowUp` / `ArrowDown`).
- **Asymmetric Zero-Lag Hover Budget:**
  - List rows, rail buttons, toolbar icons, composer inline controls: Enter **`0ms`** (max `45ms`), Leave **`90ms ease-out`**, Active **`0–30ms`**. Remove symmetric Tailwind `150ms` `transition-colors` on high-density rows.
  - Tactile keycaps & primary CTAs: Enter/Leave **`90ms cubic-bezier(0.22, 1, 0.36, 1)`**, Active `30ms` `scale(0.985)`.
- **Unified Pane Resize Handles (4 types):** Single shared primitive across sidebar, right panel, split thread, and terminal drawer: `8–10px` hit zone, **`55ms` hover intent delay**, `90ms ease-out` `scaleY(0->1)` / `scaleX(0->1)` (`0ms` while dragging or keyboard-focused), Leave `80ms` (`0ms` delay).
- **Bot Faces & Reduced Motion:** Working bots animate their `@goat2/bot-face` (no spinner beside a face; list/tile/rail faces step ~1 Hz, active chat animates smoothly). Honor `prefers-reduced-motion: reduce` everywhere.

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
- **Reading Width & Rich-Block Alignment (`v1-entry.css`, `botChatPolish.css`):**
  - Default (`comfortable`) reading column (`--chat-content-max-width`) is **`52rem` (`832px`)** across thread timelines, bot calm timelines, and the unified composer (`wide`: `72rem` / `1152px`; `full`: `100%`), keeping ordinary prose (`p`, `ul`, `ol`, `blockquote`, `h1`–`h6`), code blocks, and work logs comfortable to scan.
  - **One alignment axis:** every rich block (Markdown tables, `live-html` visuals, `chart-json` charts, `html-render` pages, Mermaid diagrams) starts on the prose column's left edge at every width. There is no symmetric breakout; the `wide` / `full` chat width setting is the reader's lever for more room.
  - **Visuals, charts, `html-render` pages and Mermaid** take the column width. A Mermaid diagram starts on the prose edge (it has no frame of its own); a diagram wider than the column scales down or scrolls in its frame and keeps its expand action.
  - **Tables:** columns size to their content (cells cap at `22rem` and wrap past it), the table is never narrower than the column, and only a table wider than the column scrolls horizontally inside its frame. In a thread timeline that frame may reach into the right gutter by at most half the pane's spare width (capped by `--chat-rich-max-width`); short tables never grow past the column. Bot replies, `full` chat width, narrow panes (`<= 56rem`) and docked/sheet right panels (`[data-right-panel-surface-content]`) keep the frame at the column. GOAT 1 (v1 `index.css`) sized every table to `width: 100%` and wrapped cells to their floor before scrolling.
  - Proof: `apps/web/e2e/chat-rich-block-alignment.spec.ts` (real thread view and bot chat, scene `v1-rich-blocks`).
- **Markdown Prose:**
  - Headings: `h1 18px`, `h2 16px`, `h3 14.5px`, `h4–h6 13.5px` (`600`, `text-wrap: balance`).
  - Assistant prose preserves single line breaks and keeps single tildes literal (`singleTilde: false`; `~~double~~` still strikes).
  - Tables: `12.5–13px`, `1px solid var(--border-subtle)`, `3.5%` neutral header tint with `600` weight.
  - Blockquotes & Alerts: full `1px solid var(--border-subtle)` border + subtle `4–6%` flat surface + leading icon/label — **zero `border-s-2` side stripes** (`FE-SIDE-ACCENT-01`).
  - Links: `--signal-needs` with persistent subtle underline (`42%` opacity -> `100%` on `:hover`).
  - **Unified Inline Thread Reference Chips (`INLINE-THREAD-REF-01`, Desktop + Mobile Parity):** Thread and conversation references across the composer input, sent user messages, and assistant chat markdown render with ONE unified neutral neutral inline pill (`<ContextChip kind="thread">`, `h-[1.4em]`, `rounded-[6px]`, `px-[0.42em]`, `gap-[0.3em]`, `max-w-[min(24rem,100%)]`, `--surface-code-well` fill, `1px` `--border-bevel-inner`, pure monochrome ink + `MessagesSquareIcon` in `--fg-muted`, `0ms` hover enter / `90ms` leave) — never borderless chromatic blue/teal links and never tall iconless line-breaking boxes. Mobile (`composerChipPresentation.ts`, `enrichedLinkPresentation.ts`, `useEnrichedLinkVariants.ts`) matches Desktop with the same neutral monochrome pill and `messages-square` icon.
- **Unified Code Well & WCAG AA Syntax / Diffs:**
  - All code blocks, shell blocks, and diffs share `--surface-code-well` (`#F7F7F6` Light / `#1B1B1B` Dark, `1px` `--border-subtle`, `10px` radius).
  - WCAG AA (`>= 4.5:1`) syntax palettes are active by default in both Light and Dark (no hidden feature-flag fallback):

| Token | Light (on `#F7F7F6`) | Dark (on `#1B1B1B`) |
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

## 10. Zero-Stub Hygiene & Mobile Phase 2 Parity

### 10.1 Zero-Stub & Zero-Raw-Literal Hygiene

- **No Raw Literals:** Screen components never hardcode hex/rgb colors or ad-hoc spacing/radius numbers outside semantic tokens.
- **No Lying Controls or Stale Stubs:** Never leave `Planned` placeholders on shipped Phase 1 Desktop surfaces (`docs/structure/60_planned.md`). Every visible control either works end-to-end through `goat2-host` or explicitly states why it is unavailable.
- **Downward-Only Ratchets:** Keep `pnpm check:ratchets` and `pnpm check:i18n` green; lower ratchet baselines (`node scripts/check-ratchets.ts --lower`) whenever cleanup removes legacy violations.

### 10.2 Mobile (`apps/mobile`) — Phase 2 Parity Baseline

> **Phase 1 Scope Freeze:** `apps/mobile/` is intentionally untouched during Phase 1 Desktop delivery. Phase 2 applies this baseline alongside before/after verification on the shared `GOAT Dev iPhone` simulator.

- Shares all Phase 1 Light/Dark surface & ink tokens, `FE-COLOR-RESTRAINT-01`, `ICON-SYSTEM-01`, `ICON-PROVIDER-01`, `4-group / 13-page` `SETTINGS_ROUTES`, `Pinned -> Priority` ordering, strict 2-line row truncation, `12px` typography floor (`400/500/600` weights), and inline code well styling.
- Preserves mobile ergonomics: `44px` single-line hairline pill composer (`[ +  Message (16px)  [Provider SVG]  [Mic]  (↑) ]`, `16px` minimum input font size to prevent iOS auto-zoom), full-screen pushed chat screens without bottom 4-tab bar, Bottom Sheets (`20px` top radius, `36×4px` grab bar), and `44×44pt` (iOS) / `48×48dp` (Android) touch targets.

---

## 11. Pre-Ship Verification Checklist

Before landing any UI change, verify Light & Dark modes (plus narrow `768px` desktop viewport):

- [ ] **Control Order Freeze:** Topbar, 44px rail, Threads sidebar, and composer footer preserve existing control order and behavior.
- [ ] **Surface & Seam Grammar:** Warm neutral Light (`#EFEFEE` unified shell -> `#FFFFFF` floating well) & Charcoal Dark (`#222222` unified shell -> `#151515` floating well), crisp 4-corner `14px` rounded `[data-main-well]` with `1px solid var(--well-rim)` and `8px` right/bottom inset (zero `box-shadow`/`backdrop-filter`), zero straight vertical sidebar divider, bounded resize handle (`54px/22px` in Threads, `14px/22px` in frame sidebars), intact `KEYCAP-DEPTH-01`.
- [ ] **Monochrome & Iconography:** Zero chromatic primary buttons/tabs, zero side-accent bars, zero 2-letter uppercase monograms, unified `1.75px` SVGs, `@goat2/provider-icons` on all model surfaces, `@goat2/bot-face` on all bots.
- [ ] **Typography & Truncation:** `14px` base, `>= 12px` floor everywhere, `12px` 1-line truncated launch fold, strict 2-line sidebar rows (`ROW-TRUNCATE-01`), `400/500/600` weights only.
- [ ] **Motion & Stability:** Pure CSS `:hover` (`0ms`/`90ms`), `55ms` unified resize handles, zero streaming remount/opacity flicker (`RENDER-STABILITY-01`), zero bot-send scroll jump (`RENDER-STABILITY-02`), `NEW-CHAT-MODEL-01` pre-selected model.
- [ ] **Settings & Memory IA:** 4 groups · 13 pages (incl. first-class `Fleet`, `Machines`, `Devices` under `System`), `720px` single-column stack + `>` drill-down (`Providers`, `Memory & Storage`, `Fleet`, and `Machines` wide responsive layouts preserved), `<- Back to [prev] (Esc)`, `?scopeMachine=` preserved, open TipTap 3 Live WYSIWYG Memory (no dev toolbar, no mode toggle).
- [ ] **Content & Hygiene:** AA syntax/diff washes (`11–13%`), unified inline thread reference pills across Composer + Markdown + Mobile (`INLINE-THREAD-REF-01`), synced Inline Visualize Web/Rust bootstrap, zero raw literals, zero stale stubs, `pnpm check:ratchets` green.
