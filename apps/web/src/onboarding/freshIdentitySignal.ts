// Keep an observed fresh identity across transient capability loss for this host client only.
const observations = new WeakMap<object, { fresh: boolean; listeners: Set<() => void> }>();
function entry(client: object) {
  let value = observations.get(client);
  if (!value) { value = { fresh: false, listeners: new Set() }; observations.set(client, value); }
  return value;
}
export function readFreshIdentityObserved(client: object): boolean { return entry(client).fresh; }
export function watchFreshIdentityObserved(client: object, listener: () => void): () => void {
  const value = entry(client);
  value.listeners.add(listener);
  return () => { value.listeners.delete(listener); };
}
/** null is an unavailable identity, not evidence that the earlier observation changed. */
export function observeFreshIdentity(client: object, needsConfirmation: boolean | null): void {
  if (needsConfirmation === null) return;
  const value = entry(client);
  if (value.fresh === needsConfirmation) return;
  value.fresh = needsConfirmation;
  for (const listener of [...value.listeners]) listener();
}
