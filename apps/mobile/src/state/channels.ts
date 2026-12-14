import { CHANNEL_GATEWAY_WS_METHODS } from "@goat2/contracts";
import { createEnvironmentRpcCommand } from "@goat2/client-runtime/state/runtime";
import { createChannelEnvironmentAtoms } from "@goat2/client-runtime/state/channels";
import { connectionAtomRuntime } from "../connection/runtime";

export const channelEnvironment = createChannelEnvironmentAtoms(connectionAtomRuntime);

// Pool confirmation must read the committed physical bot. ensureBot can create a
// standalone bot and on older sessions may return the first local profile.
export const readPoolBot = createEnvironmentRpcCommand(connectionAtomRuntime, {
  label: "environment-data:channel:read-pool-bot",
  tag: CHANNEL_GATEWAY_WS_METHODS.getBotStatus,
});
