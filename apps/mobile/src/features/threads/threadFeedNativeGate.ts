import { requireOptionalNativeModule } from "expo";

import { part12Flags } from "../../perf/part12Flags";

/** The native thread feed's Expo module and view name (modules/goat-thread-feed GoatThreadFeedModule Name). */
const GOAT_THREAD_FEED = "GoatThreadFeed";

interface ExpoGlobalWithViewConfig {
  readonly expo?: { getViewConfig?: (moduleName: string, viewName?: string) => unknown };
}

let linked: boolean | null = null;

/**
 * The native thread feed is linked into this build (checked once per process): its Expo module and its view. The
 * adapter draws through requireNativeView, which needs the view config; without one React Native renders an unknown
 * host component (a blank feed) instead of failing, so the module alone is not enough.
 */
export function threadFeedNativeLinked(): boolean {
  linked ??=
    requireOptionalNativeModule(GOAT_THREAD_FEED) !== null &&
    (globalThis as typeof globalThis & ExpoGlobalWithViewConfig).expo?.getViewConfig?.(GOAT_THREAD_FEED) != null;
  return linked;
}

/** Flag "mobile.feedThread" is "native" and the native feed is linked into this build. */
export function nativeThreadFeedEnabled(): boolean {
  return part12Flags()["mobile.feedThread"] === "native" && threadFeedNativeLinked();
}
