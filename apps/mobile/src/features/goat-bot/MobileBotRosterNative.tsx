import { createElement, type ComponentProps } from "react";

type Props = ComponentProps<typeof import("./MobileBotRosterNativeView").MobileBotRosterNative>;

/**
 * The Bots tab's native roster, loaded on first use: only binaries with the native view draw it, so the
 * barrel stays light for app start and for every test that imports it.
 */
export function MobileBotRosterNative(props: Props) {
  const View = (require("./MobileBotRosterNativeView") as typeof import("./MobileBotRosterNativeView"))
    .MobileBotRosterNative;
  return createElement(View, props);
}
