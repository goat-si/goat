import { createOwnedFlags } from "@goat2/client";

/** Live panel forwarding capability of each paired GOAT 2 session (a new session takes it over). */
const flags = createOwnedFlags<boolean>({ notifyClaim: "changed" });
export function setRemotePanelCapability(environmentId: string, owner: object, supported: boolean): void {
  flags.claim(environmentId, owner, supported);
}
export function clearRemotePanelCapability(environmentId: string, owner: object): void {
  flags.release(environmentId, owner);
}
export function remotePanelCapability(environmentId: string | null): boolean {
  return environmentId !== null && flags.read(environmentId) === true;
}
export function subscribeRemotePanelCapability(listener: () => void): () => void {
  return flags.subscribe(listener);
}
