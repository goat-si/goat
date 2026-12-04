/** Live panel forwarding capability of each paired GOAT 2 session. */
const capabilities = new Map<string, { owner: object; supported: boolean }>();
const listeners = new Set<() => void>();

export function setRemotePanelCapability(environmentId: string, owner: object, supported: boolean): void {
  const previous = capabilities.get(environmentId);
  capabilities.set(environmentId, { owner, supported });
  if (previous?.supported !== supported) for (const listener of listeners) listener();
}

export function clearRemotePanelCapability(environmentId: string, owner: object): void {
  if (capabilities.get(environmentId)?.owner !== owner) return;
  capabilities.delete(environmentId);
  for (const listener of listeners) listener();
}

export function remotePanelCapability(environmentId: string | null): boolean {
  return environmentId !== null && capabilities.get(environmentId)?.supported === true;
}

export function subscribeRemotePanelCapability(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
