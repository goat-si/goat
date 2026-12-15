import { deferredScreen } from "./deferredRouteScreen";

// Metro resolves the list on its first mount, even when the tab host mounts it hidden.
export const SplitSidebarHome = deferredScreen(
  () => (require("./AndroidSidebarHomeSwitch") as typeof import("./AndroidSidebarHomeSwitch")).AndroidSidebarHomeSwitch,
);
