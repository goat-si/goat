/** Live, fail-closed host capability, scoped to the active connection. */
const capabilities = new Map<string, { owner: object; supported: boolean }>();
const listeners = new Set<() => void>();
const notify = () => { for (const listener of listeners) listener(); };
export function subscribeGitPullCapability(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export function getGitPullCapability(environmentId: string): boolean {
  return capabilities.get(environmentId)?.supported === true;
}
export function registerGitPullCapability(environmentId: string, owner: object): void {
  capabilities.set(environmentId, { owner, supported: false });
  notify();
}
export function setGitPullCapability(environmentId: string, owner: object, supported: boolean): void {
  if (capabilities.get(environmentId)?.owner !== owner) return;
  capabilities.set(environmentId, { owner, supported });
  notify();
}
export function clearGitPullCapability(environmentId: string, owner: object): void {
  if (capabilities.get(environmentId)?.owner === owner) {
    capabilities.delete(environmentId);
    notify();
  }
}
