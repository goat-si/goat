// Adapted from GOAT 1 useAgentScreenCards.ts:13-132 @916b5ccc1b2.

/** Aside's card width; browser and desktop cards share it. */
export const AGENT_CARD_WIDTH_PX = 240;
/** The floating mini player's edge gap, so a card and the player line up. */
export const AGENT_CARD_GAP_PX = 12;
/** Something on the column this close below the cards' top leaves no room for a card above it. */
const MIN_CARD_SPACE_PX = 160;
/**
 * Every card's picture is 16:10: the server browser opens pages at 1280x800, and Mac displays,
 * where desktop apps run, are 16:10. Any page or window letterboxes inside it.
 */
const AGENT_VIEW_ASPECT = 16 / 10;
/** The card's padding and two-line header around its picture's well, in px. */
const CARD_CHROME = { width: 24, height: 70 } as const;
const LARGE_BROWSER_CHROME = { width: 26, height: 100 } as const;
const LARGE_MAX_WIDTH_PX = 720;
/** The large view takes up to this share of the pane, so the conversation stays in sight. */
const LARGE_PANE_SHARE = 0.5;

/**
 * Whether a card fits in the gutter right of the conversation column. Cards overlay the pane, so
 * when one would cover the conversation they hide instead of moving it.
 */
export function agentCardFits(paneWidth: number, contentWidth: number) {
  const gutter = (paneWidth - Math.min(contentWidth, paneWidth)) / 2;
  return gutter >= AGENT_CARD_WIDTH_PX + 2 * AGENT_CARD_GAP_PX;
}

/** The card's height for a width; the picture keeps its aspect at every size. */
const agentCardHeight = (width: number, browser: boolean) => {
  const chrome = browser ? LARGE_BROWSER_CHROME : CARD_CHROME;
  return chrome.height + (width - chrome.width) / AGENT_VIEW_ASPECT;
};

/**
 * The large view's width: it follows the pane's width, capped so the whole card fits the height
 * it has. Only its frame changes size; the page inside keeps its own viewport.
 */
function largeAgentViewWidth(paneWidth: number, maxHeight: number, browser: boolean) {
  const chrome = browser ? LARGE_BROWSER_CHROME : CARD_CHROME;
  const byHeight = (maxHeight - chrome.height) * AGENT_VIEW_ASPECT + chrome.width;
  return (browser ? Math.floor : Math.round)(
    Math.max(
      AGENT_CARD_WIDTH_PX,
      Math.min(LARGE_MAX_WIDTH_PX, paneWidth * LARGE_PANE_SHARE, byHeight),
    ),
  );
}

interface Box {
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
}

export interface AgentCardsPlacement {
  readonly top: number;
  readonly right: number;
  readonly maxHeight: number;
}

/**
 * A column of `width` at the pane's right edge, starting under the thread header where the
 * floating mini player does. Something already in that column (the pinned thread details card,
 * the mini player) comes first and the column follows it, or, further down, the column ends above.
 * GOAT 2 (owner report 2026-12-05): when what fills the column leaves less than a card's room
 * (a tall Details card reaching the window's bottom gave the stack no height at all), the column
 * stands beside it instead, so a card never collapses to nothing.
 */
function placeAgentColumn(input: {
  readonly pane: Box;
  readonly viewport: { readonly width: number; readonly height: number };
  readonly width: number;
  readonly obstacles: ReadonlyArray<Box>;
}): AgentCardsPlacement {
  const edge = placeAgentColumnAt(input, input.pane.right - AGENT_CARD_GAP_PX);
  if (edge.maxHeight >= MIN_CARD_SPACE_PX) return edge;
  let columnRight = input.pane.right - AGENT_CARD_GAP_PX;
  for (let step = 0; step < input.obstacles.length; step += 1) {
    const columnLeft = columnRight - input.width;
    const blocking = input.obstacles.filter((obstacle) => obstacle.right > columnLeft && obstacle.left < columnRight);
    if (blocking.length === 0) break;
    columnRight = Math.min(...blocking.map((obstacle) => obstacle.left)) - AGENT_CARD_GAP_PX;
    if (columnRight - input.width < input.pane.left + AGENT_CARD_GAP_PX) break;
    const beside = placeAgentColumnAt(input, columnRight);
    if (beside.maxHeight >= MIN_CARD_SPACE_PX) return beside;
  }
  return edge;
}

function placeAgentColumnAt(input: {
  readonly pane: Box;
  readonly viewport: { readonly width: number; readonly height: number };
  readonly width: number;
  readonly obstacles: ReadonlyArray<Box>;
}, columnRight: number): AgentCardsPlacement {
  const { pane, viewport, width } = input;
  let top = pane.top + AGENT_CARD_GAP_PX;
  let bottom = viewport.height - AGENT_CARD_GAP_PX;
  const columnLeft = columnRight - width;
  for (const obstacle of [...input.obstacles].toSorted((a, b) => a.top - b.top)) {
    if (!(obstacle.right > columnLeft && obstacle.left < columnRight)) continue;
    if (obstacle.top - top < MIN_CARD_SPACE_PX)
      top = Math.max(top, obstacle.bottom + AGENT_CARD_GAP_PX);
    else bottom = Math.min(bottom, obstacle.top - AGENT_CARD_GAP_PX);
  }
  return {
    top,
    right: viewport.width - columnRight,
    maxHeight: Math.max(0, bottom - top),
  };
}

export interface AgentScreenLayout {
  readonly card: AgentCardsPlacement;
  /** Null when the large view cannot fit its 16:10 picture; the session then stays a card. */
  readonly large: (AgentCardsPlacement & { readonly width: number }) | null;
}

const OBSTACLES = ["[data-thread-details-card]", "[data-preview-mini-player]"] as const;

/** Lays out cards and the large view for a pane, a viewport, and what already floats there. */
export function layoutAgentScreen(input: {
  readonly pane: Box;
  readonly viewport: { readonly width: number; readonly height: number };
  readonly obstacles: ReadonlyArray<Box>;
  readonly browser: boolean;
}): AgentScreenLayout {
  const paneWidth = input.pane.right - input.pane.left;
  const card = placeAgentColumn({ ...input, width: AGENT_CARD_WIDTH_PX });
  const roomy = largeAgentViewWidth(
    paneWidth,
    input.viewport.height - input.pane.top,
    input.browser,
  );
  const placed = placeAgentColumn({ ...input, width: roomy });
  const width = largeAgentViewWidth(paneWidth, placed.maxHeight, input.browser);
  const fits =
    agentCardHeight(width, input.browser) <= placed.maxHeight &&
    width <= paneWidth - 2 * AGENT_CARD_GAP_PX;
  return { card, large: fits ? { ...placed, width } : null };
}
