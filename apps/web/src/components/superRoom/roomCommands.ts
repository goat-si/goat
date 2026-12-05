import { createEnvironmentRpcCommand } from "@goat/client-runtime/state/runtime";
import { WS_METHODS } from "@goat/contracts";
import { connectionAtomRuntime } from "../../connection/runtime";

export const readRoom = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Read Super room",
  tag: WS_METHODS.superRoomRead,
});
export const changeRoom = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "Change Super room",
  tag: WS_METHODS.superRoomChange,
});
