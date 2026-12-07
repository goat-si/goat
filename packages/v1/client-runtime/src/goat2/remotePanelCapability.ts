import { createOwnedFlags } from "@goat2/client";

/** Live panel forwarding capability of each paired GOAT 2 session (a new session takes it over). */
const flags = createOwnedFlags<boolean>({ notifyClaim: "changed" });
export const setRemotePanelCapability = flags.claim;
export const clearRemotePanelCapability = flags.release;
export const remotePanelCapability = (environmentId: string | null): boolean =>
  environmentId !== null && flags.read(environmentId) === true;
export const subscribeRemotePanelCapability = flags.subscribe;
