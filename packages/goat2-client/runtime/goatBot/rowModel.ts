
/**
 * GOAT Bot's messenger timeline. Only conversation survives: the user's
 * messages, the bot's replies and one card per piece of work. The bot thread
 * holds no tool calls; activitySteps.ts reads them from the session and worker
 * threads and places a collapsed line between these rows, which it leaves as
 * they are.
 *
 * The types here are display models with finished labels. Channel metadata
 * reaches them through readers. A turn is not a card, but its chip still says
 * which questions are open.
 */

/**
 * Reception gives up after 45 seconds and then sends a failure note, so a reply that has not come
 * by this point is not coming and the reading indicator stops.
 */
export const GOAT_BOT_READING_LIMIT_MS = 90_000;
