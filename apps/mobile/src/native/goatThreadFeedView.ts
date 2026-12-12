/** The native thread feed's Expo module and view name (modules/goat-thread-feed GoatThreadFeedModule Name). */
export const GOAT_THREAD_FEED = "GoatThreadFeed";

interface ExpoGlobalWithViewConfig {
  readonly expo?: { getViewConfig?: (moduleName: string, viewName?: string) => unknown };
}

/** This build registered the native thread feed's view (never in Jest/Vitest or a build without the module). */
export function goatThreadFeedViewRegistered(): boolean {
  return (globalThis as typeof globalThis & ExpoGlobalWithViewConfig).expo?.getViewConfig?.(GOAT_THREAD_FEED) != null;
}
