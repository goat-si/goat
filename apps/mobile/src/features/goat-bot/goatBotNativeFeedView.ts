/**
 * Whether this build registered the native thread feed's Expo view (modules/goat-thread-feed: GoatThreadFeedModule
 * Name). Kept apart from goatBotNativeRowMapper so GoatBotScreen can ask without loading the native feed's code.
 */
export const GOAT_THREAD_FEED_VIEW = "GoatThreadFeed";

interface ExpoGlobalWithViewConfig {
  readonly expo?: { getViewConfig?: (moduleName: string, viewName?: string) => unknown };
}

/** The native feed view is linked into this build (never in Jest/Vitest or a build without the module). */
export function goatBotNativeFeedViewAvailable(): boolean {
  return (globalThis as typeof globalThis & ExpoGlobalWithViewConfig).expo?.getViewConfig?.(GOAT_THREAD_FEED_VIEW) != null;
}
