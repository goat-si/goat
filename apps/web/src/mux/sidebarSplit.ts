// SidebarSplit (Part 7 P1-26, MUX-2; Ovis snap-fold): the handle between Priority and the TERMINALS drawer. Dragging
// reports a raw drawer height; the drawer folds to a 28px bar below 76px and opens again (at least 112px) from 96px, a
// 20px hysteresis band so it never chatters on one line. During a drag only the CSS variable --sidebar-terminals-height
// changes (no React commit); the release commits and persists the state. Pure: no DOM or storage.
export const SIDEBAR_TERMINALS_SPLIT_KEY = "goat:sidebar:terminals-split:v1";
export const SIDEBAR_TERMINALS_HEIGHT_VAR = "--sidebar-terminals-height";
export const TERMINALS_FOLDED_HEIGHT = 28;
export const TERMINALS_MIN_OPEN_HEIGHT = 112;
export const TERMINALS_FOLD_BELOW = 76;
export const TERMINALS_UNFOLD_AT = 96;
export const TERMINALS_DEFAULT_HEIGHT = 200;

export interface SidebarSplitState {
  readonly folded: boolean;
  /** The drawer's height while open (kept while folded, so a click opens it at the same height). */
  readonly openHeight: number;
}

export const DEFAULT_SIDEBAR_SPLIT: SidebarSplitState = { folded: true, openHeight: TERMINALS_DEFAULT_HEIGHT };

function clampOpen(height: number, maxHeight: number): number {
  const max = Math.max(TERMINALS_MIN_OPEN_HEIGHT, maxHeight);
  return Math.round(Math.min(max, Math.max(TERMINALS_MIN_OPEN_HEIGHT, height)));
}

/** One drag step: the state for a raw drawer height (pointer distance from the sidebar's bottom). */
export function dragSidebarSplit(current: SidebarSplitState, rawHeight: number, maxHeight: number): SidebarSplitState {
  if (!Number.isFinite(rawHeight)) return current;
  if (current.folded) {
    if (rawHeight < TERMINALS_UNFOLD_AT) return current;
    return { folded: false, openHeight: clampOpen(rawHeight, maxHeight) };
  }
  if (rawHeight < TERMINALS_FOLD_BELOW) return { folded: true, openHeight: current.openHeight };
  const openHeight = clampOpen(rawHeight, maxHeight);
  return openHeight === current.openHeight ? current : { folded: false, openHeight };
}

export function sidebarSplitHeight(state: SidebarSplitState): number {
  return state.folded ? TERMINALS_FOLDED_HEIGHT : state.openHeight;
}

export function toggleSidebarSplit(state: SidebarSplitState): SidebarSplitState {
  return { ...state, folded: !state.folded };
}

export function parseSidebarSplit(raw: string | null): SidebarSplitState {
  if (!raw) return DEFAULT_SIDEBAR_SPLIT;
  try {
    const value: unknown = JSON.parse(raw);
    if (typeof value !== "object" || value === null) return DEFAULT_SIDEBAR_SPLIT;
    const { folded, openHeight } = value as Record<string, unknown>;
    if (typeof folded !== "boolean" || typeof openHeight !== "number" || !Number.isFinite(openHeight)) return DEFAULT_SIDEBAR_SPLIT;
    return { folded, openHeight: clampOpen(openHeight, 4096) };
  } catch {
    return DEFAULT_SIDEBAR_SPLIT;
  }
}

export function serializeSidebarSplit(state: SidebarSplitState): string {
  return JSON.stringify({ folded: state.folded, openHeight: state.openHeight });
}

