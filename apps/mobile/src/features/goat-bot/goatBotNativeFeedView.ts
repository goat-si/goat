import {
  GOAT_THREAD_FEED,
  goatThreadFeedBackendAvailable,
  goatThreadFeedViewRegistered,
} from "../../native/goatThreadFeedView";

/**
 * Whether this build registered the native thread feed's Expo view (modules/goat-thread-feed: GoatThreadFeedModule
 * Name). Kept apart from goatBotNativeRowMapper so GoatBotScreen can ask without loading the native feed's code.
 */
export const GOAT_THREAD_FEED_VIEW = GOAT_THREAD_FEED;

/**
 * The native feed view is linked and has an active reducer backend in this build (never in
 * Jest/Vitest, a build without the module, or a build where `GOAT_MOBILE_LINK_PEN_RS=0` left the
 * Rust reducer unlinked).
 */
export function goatBotNativeFeedViewAvailable(): boolean {
  return goatThreadFeedViewRegistered() && goatThreadFeedBackendAvailable();
}
