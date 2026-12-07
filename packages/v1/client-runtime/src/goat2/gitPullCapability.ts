import { createOwnedFlags } from "@goat2/client";

/** Live, fail-closed host capability, scoped to the active connection. */
const flags = createOwnedFlags<boolean>({ notifyClaim: "always" });
export const subscribeGitPullCapability = flags.subscribe;
export const getGitPullCapability = (environmentId: string): boolean => flags.read(environmentId) === true;
export const registerGitPullCapability = (environmentId: string, owner: object): void =>
  flags.claim(environmentId, owner, false);
export const setGitPullCapability = flags.update;
export const clearGitPullCapability = flags.release;
