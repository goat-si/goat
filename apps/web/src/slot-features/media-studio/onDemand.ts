// One chunk that is fetched once, when something first needs it; after a failure the next load fetches it again.
export interface OnDemandState<T> { readonly value: T | null; readonly failed: boolean }

export function onDemand<T>(fetchChunk: () => Promise<T>) {
  let state: OnDemandState<T> = { value: null, failed: false };
  let pending: Promise<T> | null = null;
  const listeners = new Set<() => void>();
  const settle = (next: OnDemandState<T>) => {
    state = next;
    for (const listener of [...listeners]) listener();
  };
  return {
    read: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    load: (): Promise<T> =>
      (pending ??= fetchChunk().then(
        (value) => {
          settle({ value, failed: false });
          return value;
        },
        (error: unknown) => {
          pending = null;
          settle({ value: null, failed: true });
          throw error;
        },
      )),
  };
}
