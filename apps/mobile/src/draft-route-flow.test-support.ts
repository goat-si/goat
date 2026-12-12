// @effect-diagnostics nodeBuiltinImport:off - loads React Navigation's own router package for real stack states.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import type { NavigationState } from "@react-navigation/native";

// React Navigation's real StackRouter, the router the root stack runs, for tests that need real root stack states.
function loadRouters() {
  const requireFromMobile = NodeModule.createRequire(
    NodePath.join(NodePath.resolve(__dirname, ".."), "package.json"),
  );
  const requireNavigation = NodeModule.createRequire(
    NodeFS.realpathSync(requireFromMobile.resolve("@react-navigation/native/package.json")),
  );
  return requireNavigation("@react-navigation/routers") as {
    StackRouter: typeof import("@react-navigation/native").StackRouter;
    StackActions: typeof import("@react-navigation/native").StackActions;
    CommonActions: typeof import("@react-navigation/native").CommonActions;
  };
}

export const { StackActions, CommonActions } = loadRouters();
const router = loadRouters().StackRouter({ initialRouteName: "Home" });
const options = {
  routeNames: ["Home", "Thread", "NewTaskProject", "AddProject", "SettingsClientStorage"],
  routeParamList: {},
  routeGetIdList: {},
};

export function rootStackStart(): NavigationState {
  return router.getInitialState(options) as NavigationState;
}

export function rootStackApply(
  state: NavigationState,
  action: Parameters<typeof router.getStateForAction>[1],
): NavigationState {
  const next = router.getStateForAction(state as never, action, options);
  if (next === null) throw new Error(`${action.type} was not handled`);
  return next as NavigationState;
}
