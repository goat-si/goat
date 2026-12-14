/** The native thread feed's Expo module and view name (modules/goat-thread-feed GoatThreadFeedModule Name). */
export const GOAT_THREAD_FEED = "GoatThreadFeed";

interface ExpoGlobalWithViewConfig {
  readonly expo?: { modules?: { GoatThreadFeed?: { historyRevision?: number } }; getViewConfig?: (moduleName: string, viewName?: string) => unknown };
}

/** This build registered the native thread feed's view (never in Jest/Vitest or a build without the module). */
export function goatThreadFeedViewRegistered(): boolean {
  return (globalThis as typeof globalThis & ExpoGlobalWithViewConfig).expo?.getViewConfig?.(GOAT_THREAD_FEED) != null;
}

// The screen probes the same installed Expo registry as the view. Older
// binaries and builds without the JSI module keep the RN paging path.
export function goatThreadFeedHistoryAvailable(): boolean {
  return (globalThis as ExpoGlobalWithViewConfig).expo?.modules?.GoatThreadFeed?.historyRevision === 1;
}
