# 72 Thread Sidebar (Thread Mode)

Canonical UI specification: root [`DESIGN.md`](../../DESIGN.md) §4.3. Applies to **thread mode** only; the bot sidebar keeps its flat bot roster with no sub-thread tree under bots.

## Geometry & Header Controls

- **Width & Padding:** `236px` default, `168px` minimum width, compact `4px` horizontal padding so rows keep readable titles even at narrow widths.
- **Pane Seam:** L0.5 matte surface (`--surface-sidebar`: `#FAFAFA` Light / `#070708` Dark OLED) with dual `14px` left-arc (`border-top` + `border-left` `1px solid var(--well-rim)` only; never bottom/right border).
- **Header (2 rows, aligned):**
  - **Row 1:** Inline `Search` input + `[Folder View]` monochrome `1.75px` SVG button.
  - **Row 2:** **`+ New chat`** tactile keycap chip (`KEYCAP-DEPTH-01`; `⌘N` hint auto-hides via `@container` at `<= 205px`) + **`[Activity View]`** monochrome `1.75px` SVG button aligned 1:1 vertically beneath `[Folder View]`.

## Sections, Top to Bottom

| Section | Visibility | Contents |
|---|---|---|
| **`Pinned`** | Always first (when non-empty) | User-pinned threads in drag order. |
| **`Priority (N)`** | Always shown (when non-empty) | Rank 0: request waiting on the user (approval, question, sign-in, or a child that needs you); Rank 1: running work; Rank 2: unread finished work. Header keeps sort (`•••`) and clear-read (`≡✓`) `1.75px` monochrome SVG actions. |
| **`Threads N ^` (Collapsible Shelf)** | Clickable bottom footer (`z-index: 30`), **collapsed by default** | Settled/idle threads (read, not running, no open request). State remembered per user. |

- **No fake `Recent` section:** `Pinned` + `Priority` form the default view; settled threads live behind the bottom `Threads N ^` shelf button.
- Expanded, the settled shelf lists the newest 10 rows followed by `Show more` (`SETTLED_TAIL_INITIAL_COUNT = 10`). The currently open thread remains visible even while the shelf is collapsed.
- Reading a `Priority` row does not yank it away while mounted; `Clear read` (`≡✓`) releases finished read rows into the settled shelf.

## Dispatched (Child) Threads & Pinned `12px` Launch Fold

- A child thread launched by another thread (`thread.start` / task children) folds directly under its launcher row and is never listed twice.
- Under the parent sits one compact **`12px` pinned** single-line truncated launch fold (`min-w-0 truncate`, `tabular-nums`, `shrink-0` status dots): chevron + `N threads · M running` + up to 8 state dots. Even at `168px` minimum width, this fold **never** wraps to 2 lines.
- **Status Dot Color Contract (`FE-COLOR-RESTRAINT-01`):**
  - Needs you: amber (`--signal-needs`). Unread: blue (`--signal-unread`). Both values are in `DESIGN.md` §2.2.
  - Running / finished / failed: **neutral ink and grey** (running = muted grey ring/spinner; finished and failed = neutral ink/grey glyphs, never green or red).
  - Needs sign-in / needs repair (provider chip dot only): red (`--signal-danger`: `#D83A3A` Light / `#F05252` Dark).
  - A parent whose child needs you lifts the amber dot onto the parent row so a collapsed group is never silent.
- **Collapsed by default.** Expanded children indent one level (`pl-3`), showing up to 5 rows + `+N more` (`LAUNCH_GROUP_CHILD_LIMIT = 5`). Any child on the active thread path stays visible.
- Priority lifts from children: a child needing input lifts the parent to Priority rank 0; a running child lifts the parent to rank 1. A finished parent and its finished children move together into the `Threads N ^` shelf.

## Row Format (`ROW-TRUNCATE-01`)

Every thread row across `Pinned`, `Priority`, nested children, and the `Threads N ^` shelf uses the exact same **strict 2-line truncated card row**:

- **Line 1 (`13px`, `18px` line height, `min-w-0 truncate`):** Leading `@goat2/provider-icons` SVG, single-line truncated title (`600`, or `400` muted while running), right-aligned status slot / age / hover actions, and the amber needs-you dot or the blue unread dot when applicable.
- **Line 2 (`12px`, `16px` line height, `min-w-0 truncate`):** Project folder name, origin/archive hint, right-aligned PR badge, and remote device indicator.
- Never wrap titles onto a second line and never add a third preview line. Resting rows are flat and borderless (`border: 1px solid transparent`); only the active selected row takes `L2-Keycap` styling (`KEYCAP-DEPTH-01`) and promotes faint metadata to `--fg-muted`.

## Hover & Motion (`MOTION-HOVER-01`)

- Row hover is **100% pure CSS `:hover`** (`0ms` enter / `90ms ease-out` leave; `--surface-row-hover`). Never attach `onMouseMove` React state updates to sidebar rows; reserve `data-keyboard-highlighted` strictly for keyboard arrow navigation.
- Section reorder transitions animate `150ms ease-out`, capped at `40px` travel and at most 40 fading rows per update, respecting `prefers-reduced-motion: reduce` ([`docs/MOTION.md`](../MOTION.md)).
