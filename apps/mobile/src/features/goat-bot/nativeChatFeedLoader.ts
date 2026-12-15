import { createElement, type ComponentProps } from "react";
import { goatBotNativeFeedViewAvailable } from "./goatBotNativeFeedView";

type Props = ComponentProps<typeof import("./GoatBotNativeFeed").GoatBotNativeFeed>;

/** Warms GoatBotNativeFeed during idle route preload so the first tap avoids synchronous module eval. */
export function preloadNativeChatFeed(): void {
  if (!goatBotNativeFeedViewAvailable()) return;
  void (require("./GoatBotNativeFeed") as typeof import("./GoatBotNativeFeed"));
}

export function NativeChatFeed(props: Props) {
  const Screen = (require("./GoatBotNativeFeed") as typeof import("./GoatBotNativeFeed")).GoatBotNativeFeed;
  return createElement(Screen, props);
}
