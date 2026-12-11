import { createChannelEnvironmentAtoms } from "@goat2/client-runtime/state/channels";
import { connectionAtomRuntime } from "../connection/runtime";

export const channelEnvironment = createChannelEnvironmentAtoms(connectionAtomRuntime);
