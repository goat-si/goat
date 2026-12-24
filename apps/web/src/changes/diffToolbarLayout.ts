// GOAT 2: which diff tools the Diff panel's header row shows, decided from the row's measured width and the chosen
// scope. Branch names, file lists and line counts never take part, so nothing moves while a diff loads.

/** The diff tools in their order: actions, layout pair, view options. */
export const DIFF_TOOL_SLOTS = [
  "refresh",
  "collapse",
  "stacked",
  "split",
  "wrap",
  "whitespace",
  "tests",
  "tree",
] as const;
export type DiffToolSlot = (typeof DIFF_TOOL_SLOTS)[number];

export interface DiffToolbarLayout {
  /** How many tools stay in the strip, from the start. The rest are in the overflow menu. */
  readonly toolCount: number;
  /** Whether a comparison has room for the line counts beside its branch names (without it the menu holds them). */
  readonly comparisonStat: boolean;
  /** Whether a comparison has room for the head branch beside the base branch. */
  readonly comparisonHead: boolean;
}

export const FULL_DIFF_TOOLBAR_LAYOUT: DiffToolbarLayout = {
  toolCount: DIFF_TOOL_SLOTS.length,
  comparisonStat: true,
  comparisonHead: true,
};

// Room in rem, so it follows the interface font size as the controls do.
const SCOPE_BUTTON = 7.5;
/** 4.5rem of base branch name ("origin/main" in full) with its button's padding and chevron. */
const BASE_BRANCH = 6.75;
/** 3rem of head branch name with the arrow after it. */
const HEAD_BRANCH = 4.375;
const LINE_COUNTS = 4.25;
const SCOPE_GAP = 0.75;
const GAP = 0.5;
const TOOL_GAP = 0.25;
/** A hairline with its margins and the strip's gap after it. */
const GROUP_SEPARATOR = 0.5625;

/** Tool counts that never part the stacked and split pair, and never trade one tool for the menu button. */
const TOOL_COUNTS = [8, 6, 5, 4, 2, 1, 0] as const;

function stripWidth(toolCount: number, control: number): number {
  const controls = toolCount === DIFF_TOOL_SLOTS.length ? toolCount : toolCount + 1;
  const separators = (toolCount > 2 ? 1 : 0) + (toolCount > 4 ? 1 : 0);
  return controls * control + (controls - 1) * TOOL_GAP + separators * GROUP_SEPARATOR;
}

/** What the header row measured, in px: the width its contents share, one tool's width and the root font size. */
export interface DiffToolbarRoom {
  readonly room: number;
  readonly control: number;
  readonly rem: number;
}

/**
 * comparison: the scope names two branches in the row (Branch vs base, Pull request).
 * Without a measurement (a hidden panel, no layout engine) every tool is in the strip.
 */
export function diffToolbarLayout(
  { room, control, rem }: DiffToolbarRoom,
  comparison: boolean,
): DiffToolbarLayout {
  if (!(room > 0) || !(control > 0) || !(rem > 0)) return FULL_DIFF_TOOLBAR_LAYOUT;
  const tool = control / rem;
  const available = room / rem;
  const toolsBeside = (width: number) =>
    TOOL_COUNTS.find((count) => width + stripWidth(count, tool) <= available) ?? 0;
  if (!comparison) {
    return { ...FULL_DIFF_TOOLBAR_LAYOUT, toolCount: toolsBeside(SCOPE_BUTTON + GAP + LINE_COUNTS) };
  }
  const menuOnly = stripWidth(0, tool);
  const base = SCOPE_BUTTON + SCOPE_GAP + BASE_BRANCH + GAP;
  const withHead = base + HEAD_BRANCH + GAP;
  const withStat = withHead + LINE_COUNTS;
  return {
    toolCount: toolsBeside(withStat),
    comparisonStat: withStat + menuOnly <= available,
    comparisonHead: withHead + menuOnly <= available,
  };
}
