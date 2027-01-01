// Adapted from GOAT 1 useAgentScreenCards.ts:13-132 @916b5ccc1b2.

/** Aside's card width; browser and desktop cards share it. */
export const AGENT_CARD_WIDTH_PX = 240;
/** The floating mini player's edge gap, so a card and the player line up. */
export const AGENT_CARD_GAP_PX = 12;
/** Something on the column this close below the cards' top leaves no room for a card above it. */
const MIN_CARD_SPACE_PX = 160;
/** The expanded landscape card. */
export const EXPANDED_CARD_WIDTH_PX = 480;
/** The height the stack may use. */
export const AGENT_STACK_HEIGHT_VAR = "--agent-stack-height";
/** A card's header with its page line, the handoff line and the borders, in px. */
const CARD_CHROME_PX = 72;

/** An expanded card is never taller than the stack, so its picture and controls stay in view without scrolling. */
export function expandedCardWidth(maxWidth: number, minWidth: number, aspect: number): string {
  return `min(${maxWidth}px, 75vw, max(${minWidth}px, calc((var(${AGENT_STACK_HEIGHT_VAR}, 100vh) - ${CARD_CHROME_PX}px) * ${aspect})))`;
}

/** Hide cards that would cover the conversation so the column never shifts. */
export function agentCardFits(paneWidth: number, contentWidth: number) {
  const gutter = (paneWidth - Math.min(contentWidth, paneWidth)) / 2;
  return gutter >= AGENT_CARD_WIDTH_PX + 2 * AGENT_CARD_GAP_PX;
}

interface Box {
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
}

interface AgentColumnInput {
  readonly pane: Box;
  readonly viewport: { readonly width: number; readonly height: number };
  readonly width: number;
  readonly obstacles: ReadonlyArray<Box>;
  /** A column over the composer always ends above it, however little room that leaves. */
  readonly composer: Box | null;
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
export function placeAgentColumn(input: AgentColumnInput): AgentCardsPlacement {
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

function placeAgentColumnAt(input: AgentColumnInput, columnRight: number): AgentCardsPlacement {
  const { pane, viewport, width } = input;
  let top = pane.top + AGENT_CARD_GAP_PX;
  let bottom = Math.min(viewport.height, pane.bottom) - AGENT_CARD_GAP_PX;
  const columnLeft = columnRight - width;
  const { composer } = input;
  if (composer && composer.right > columnLeft && composer.left < columnRight)
    bottom = Math.min(bottom, composer.top - AGENT_CARD_GAP_PX);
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
