// These screens share workspace chrome, but neither is needed to display the Bots list.
import { deferredScreen } from "../layout/deferredRouteScreen";

export const HomeRouteScreen = deferredScreen(
  () => (require("../home/HomeRouteScreen") as typeof import("../home/HomeRouteScreen")).HomeRouteScreen,
);
export const BotsTabNewBotSheet = deferredScreen(
  () => (require("./BotsTabNewBotSheet") as typeof import("./BotsTabNewBotSheet")).BotsTabNewBotSheet,
);
