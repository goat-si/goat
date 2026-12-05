/** The list's bottom content padding, below its footer (GoatBotScreen's contentContainerStyle). */
export const GOAT_BOT_LIST_PADDING = 16;
/**
 * How close to its end, as a share of the viewport, the chat still counts as read to the bottom.
 * The list keeps itself at the end within this distance (LegendList's maintainScrollAtEndThreshold),
 * so beyond it new messages wait below and the "new messages" pill points down to them.
 */
export const GOAT_BOT_AT_END_FRACTION = 0.1;
/** The part of the progress line that must show before its motion may run. */
const MIN_VISIBLE_FRACTION = 0.5;

/** Whether the chat shows its end, within GOAT_BOT_AT_END_FRACTION; a short chat always does. */
export function goatBotListAtEnd(input: {
  readonly offsetY: number;
  readonly viewportHeight: number;
  readonly contentHeight: number;
}): boolean {
  if (input.viewportHeight <= 0) return true;
  const belowViewport = input.contentHeight - input.offsetY - input.viewportHeight;
  return belowViewport <= input.viewportHeight * GOAT_BOT_AT_END_FRACTION;
}

/**
 * Whether at least half of the progress line shows. The line is the list's footer, so its top is the
 * content height less the bottom padding and its own measured height. Unmeasured counts as hidden.
 */
export function goatBotFooterInView(input: {
  readonly offsetY: number;
  readonly viewportHeight: number;
  readonly contentHeight: number;
  readonly footerHeight: number;
}): boolean {
  if (input.footerHeight <= 0 || input.viewportHeight <= 0) return false;
  const footerTop = input.contentHeight - GOAT_BOT_LIST_PADDING - input.footerHeight;
  const visible =
    Math.min(input.offsetY + input.viewportHeight, footerTop + input.footerHeight) -
    Math.max(input.offsetY, footerTop);
  return visible >= input.footerHeight * MIN_VISIBLE_FRACTION;
}
