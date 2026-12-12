import { GOAT_THREAD_FEED, goatThreadFeedViewRegistered } from "../../native/goatThreadFeedView";

/**
 * Whether this build registered the native thread feed's Expo view (modules/goat-thread-feed: GoatThreadFeedModule
 * Name). Kept apart from goatBotNativeRowMapper so GoatBotScreen can ask without loading the native feed's code.
 */
export const GOAT_THREAD_FEED_VIEW = GOAT_THREAD_FEED;

/** The native feed view is linked into this build (never in Jest/Vitest or a build without the module). */
export function goatBotNativeFeedViewAvailable(): boolean {
  return goatThreadFeedViewRegistered();
}
