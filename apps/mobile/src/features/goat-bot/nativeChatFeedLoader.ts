import { deferredScreen } from "../layout/deferredRouteScreen";

export const NativeChatFeed = deferredScreen(
  () => (require("./GoatBotNativeFeed") as typeof import("./GoatBotNativeFeed")).GoatBotNativeFeed,
);
