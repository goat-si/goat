import { requireOptionalNativeModule } from "expo";

import { GOAT_THREAD_FEED, goatThreadFeedViewRegistered } from "./goatThreadFeedView";

let linked: boolean | null = null;

/**
 * The native thread feed is linked into this build (checked once per process): its Expo module and its view. The
 * thread screen draws it through requireNativeView, which needs the view config; without one React Native renders an
 * unknown host component (a blank feed) instead of failing, so the module alone is not enough.
 */
export function goatThreadFeedLinked(): boolean {
  linked ??= requireOptionalNativeModule(GOAT_THREAD_FEED) !== null && goatThreadFeedViewRegistered();
  return linked;
}
