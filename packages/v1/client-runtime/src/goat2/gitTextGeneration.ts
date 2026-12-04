// GOAT 2 host capability per live environment. Ownership prevents an old connection's
// finalizer from clearing a newer connection's status.
const states = new Map<string, { owner: object; enabled: boolean }>();
/** Owner of a GOAT 2 environment whose session ended: known GOAT 2, not ready. Never matches a
 * live owner, so a late event from the closed session cannot flip it back to ready. */
const DISCONNECTED: object = Object.freeze({});
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
export const watchGitTextGeneration = (listener: () => void) => {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
};
export const gitTextGenerationStatus = (environmentId: string | null): boolean | null =>
  environmentId === null ? null : states.get(environmentId)?.enabled ?? null;
export const gitTextGenerationEnabled = (environmentId: string | null): boolean =>
  gitTextGenerationStatus(environmentId) === true;
export function beginGitTextGeneration(environmentId: string, owner: object): void {
  states.set(environmentId, { owner, enabled: false });
  notify();
}
export function setGitTextGeneration(environmentId: string, owner: object, enabled: boolean): void {
  if (states.get(environmentId)?.owner !== owner) return;
  states.set(environmentId, { owner, enabled });
  notify();
}
export function clearGitTextGeneration(environmentId: string, owner: object): void {
  // Keep the environment known as GOAT 2 (false, not null): null would send the phone to the
  // GOAT 1 config route, which can claim generation is ready on a host that cannot answer.
  if (states.get(environmentId)?.owner === owner) {
    states.set(environmentId, { owner: DISCONNECTED, enabled: false });
    notify();
  }
}
