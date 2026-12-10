import { createOwnedFlags } from "../capability.ts";

/** Live, fail-closed host capability, scoped to the active connection. */
const flags = createOwnedFlags<boolean>({ notifyClaim: "always" });
export function subscribeGitPullCapability(listener: () => void): () => void {
  return flags.subscribe(listener);
}
export function getGitPullCapability(environmentId: string): boolean {
  return flags.read(environmentId) === true;
}
export function registerGitPullCapability(environmentId: string, owner: object): void {
  flags.claim(environmentId, owner, false);
}
export function setGitPullCapability(environmentId: string, owner: object, supported: boolean): void {
  flags.update(environmentId, owner, supported);
}
export function clearGitPullCapability(environmentId: string, owner: object): void {
  flags.release(environmentId, owner);
}
