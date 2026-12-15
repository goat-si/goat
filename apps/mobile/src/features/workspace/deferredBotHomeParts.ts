import { createElement, type ComponentProps } from "react";

type Props = ComponentProps<typeof import("./BotsTabNewBotSheet").BotsTabNewBotSheet>;

export function BotsTabNewBotSheet(props: Props) {
  const Screen = (require("./BotsTabNewBotSheet") as typeof import("./BotsTabNewBotSheet")).BotsTabNewBotSheet;
  return createElement(Screen, props);
}
