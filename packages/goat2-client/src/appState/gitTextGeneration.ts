import { createOwnedFlags } from "../capability.ts";

// GOAT 2 host capability per live environment. Ownership prevents an old connection's finalizer from clearing a newer
// connection's status. A GOAT 2 environment whose session ended stays known and not ready (false, not null): null would
// send the phone to the GOAT 1 config route, which can claim generation is ready on a host that cannot answer; a late
// event from the closed session cannot flip it back to ready.
const flags = createOwnedFlags<boolean>({ notifyClaim: "always", release: { keep: false } });
export const watchGitTextGeneration = (listener: () => void) => flags.subscribe(listener);
export const gitTextGenerationStatus = (environmentId: string | null): boolean | null =>
  environmentId === null ? null : flags.read(environmentId) ?? null;
export const gitTextGenerationEnabled = (environmentId: string | null): boolean =>
  gitTextGenerationStatus(environmentId) === true;
export function beginGitTextGeneration(environmentId: string, owner: object): void {
  flags.claim(environmentId, owner, false);
}
export function setGitTextGeneration(environmentId: string, owner: object, enabled: boolean): void {
  flags.update(environmentId, owner, enabled);
}
export function clearGitTextGeneration(environmentId: string, owner: object): void {
  flags.release(environmentId, owner);
}
