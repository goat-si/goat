import { createElement, type ComponentProps } from "react";

type Props = ComponentProps<typeof import("./GoatBotNativeFeed").GoatBotNativeFeed>;

export function NativeChatFeed(props: Props) {
  const Screen = (require("./GoatBotNativeFeed") as typeof import("./GoatBotNativeFeed")).GoatBotNativeFeed;
  return createElement(Screen, props);
}
