/** The native thread feed's Expo module and view name (modules/goat-thread-feed GoatThreadFeedModule Name). */
export const GOAT_THREAD_FEED = "GoatThreadFeed";

interface ExpoGlobalWithViewConfig {
  readonly expo?: {
    modules?: {
      GoatThreadFeed?: {
        historyRevision?: number;
        visibleRangeRevision?: number;
        structuredBatch?: boolean;
        isBackendAvailable?: () => boolean;
      };
    };
    getViewConfig?: (moduleName: string, viewName?: string) => unknown;
  };
}

/** This build registered the native thread feed's view (never in Jest/Vitest or a build without the module). */
export function goatThreadFeedViewRegistered(): boolean {
  return (globalThis as typeof globalThis & ExpoGlobalWithViewConfig).expo?.getViewConfig?.(GOAT_THREAD_FEED) != null;
}

/**
 * Whether the native thread feed's Rust reducer backend is registered in this build.
 * Older pre-refactor binaries do not define `isBackendAvailable` and remain usable (`true`);
 * current binaries where `GOAT_MOBILE_LINK_PEN_RS=0` left `goat-pen-rs` out return `false`.
 */
export function goatThreadFeedBackendAvailable(): boolean {
  const mod = (globalThis as ExpoGlobalWithViewConfig).expo?.modules?.GoatThreadFeed;
  return typeof mod?.isBackendAvailable === "function" ? mod.isBackendAvailable() : true;
}

// The screen probes the same installed Expo registry as the view. Older
// binaries and builds without the JSI module keep the RN paging path.
export function goatThreadFeedHistoryAvailable(): boolean {
  return (globalThis as ExpoGlobalWithViewConfig).expo?.modules?.GoatThreadFeed?.historyRevision === 1;
}

/**
 * Whether the native feed emits revision-tagged post-layout visible ranges (used for unread
 * divider tracking without stale pre-insertion settlement). Older OTA binaries stay on RN for unread.
 */
export function goatThreadFeedVisibleRangeAvailable(): boolean {
  const revision = (globalThis as ExpoGlobalWithViewConfig).expo?.modules?.GoatThreadFeed?.visibleRangeRevision;
  return typeof revision === "number" && revision >= 1;
}
