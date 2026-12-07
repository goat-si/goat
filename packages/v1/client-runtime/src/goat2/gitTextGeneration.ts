import { createOwnedFlags } from "@goat2/client";

// GOAT 2 host capability per live environment. Ownership prevents an old connection's finalizer from clearing a newer
// connection's status. A GOAT 2 environment whose session ended stays known and not ready (false, not null): null would
// send the phone to the GOAT 1 config route, which can claim generation is ready on a host that cannot answer; a late
// event from the closed session cannot flip it back to ready.
const flags = createOwnedFlags<boolean>({ notifyClaim: "always", release: { keep: false } });
export const watchGitTextGeneration = flags.subscribe;
export const gitTextGenerationStatus = (environmentId: string | null): boolean | null =>
  environmentId === null ? null : flags.read(environmentId) ?? null;
export const gitTextGenerationEnabled = (environmentId: string | null): boolean =>
  gitTextGenerationStatus(environmentId) === true;
export const beginGitTextGeneration = (environmentId: string, owner: object): void =>
  flags.claim(environmentId, owner, false);
export const setGitTextGeneration = flags.update;
export const clearGitTextGeneration = flags.release;
