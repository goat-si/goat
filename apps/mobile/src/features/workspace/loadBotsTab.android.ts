import { createElement, type ComponentType } from "react";

type BotsTabProps = { readonly onOpenAccountMenu: () => void };
let botsTabScreenComponent: ComponentType<BotsTabProps> | undefined;
export function loadBotsTabScreen(): ComponentType<BotsTabProps> {
  botsTabScreenComponent ??= (
    require("./BotsTabScreen") as { readonly BotsTabScreen: ComponentType<BotsTabProps> }
  ).BotsTabScreen;
  return botsTabScreenComponent;
}
export function DeferredBotsTabScreen(props: BotsTabProps) {
  return createElement(loadBotsTabScreen(), props);
}
