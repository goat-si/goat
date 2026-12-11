import { WS_METHODS } from "@goat2/contracts";
import type { Atom } from "effect/reactivity";

import type { EnvironmentRegistry } from "../connection/registry.ts";
import { createEnvironmentRpcCommand } from "./runtime.ts";

/** Settings → Hub's device commands; web and mobile share them. */
export function createHubDeviceCommands<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
) {
  return {
    verifyHubDevice: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-verify",
      tag: WS_METHODS.hubDeviceVerify,
    }),
    joinHubDevice: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-join",
      tag: WS_METHODS.hubDeviceJoin,
    }),
    leaveHubDevice: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-leave",
      tag: WS_METHODS.hubDeviceLeave,
    }),
    repairHubDevice: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-repair",
      tag: WS_METHODS.hubDeviceRepair,
    }),
    /** A person's standing consent to join an SSH host as the hub's OpenCodex Child. */
    setHubDeviceChildOptIn: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-child-opt-in",
      tag: WS_METHODS.hubDeviceChildOptIn,
    }),
    /** Retries or finishes a Child's setup; "Continue setup" on a Child linked before it. */
    setupOpenCodexChild: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-setup",
      tag: WS_METHODS.hubDeviceSetup,
    }),
    /** A Remote Link Child's SSH routes on the Home, read when a person opens them. */
    listHubDeviceRoutes: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-routes",
      tag: WS_METHODS.hubDeviceRoutes,
    }),
    /** A person adds, removes or reorders those routes; the Home proves a new one first. */
    updateHubDeviceRoutes: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:hub:device-routes-update",
      tag: WS_METHODS.hubDeviceRoutesUpdate,
    }),
  };
}
