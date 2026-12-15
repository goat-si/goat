import { createElement, type ComponentProps } from "react";

type Props = ComponentProps<typeof import("./HomeRouteScreen").HomeRouteScreen>;

export function HomeRouteScreen(props: Props) {
  const Screen = (require("./HomeRouteScreen") as typeof import("./HomeRouteScreen")).HomeRouteScreen;
  return createElement(Screen, props);
}
