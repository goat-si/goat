// Static Actions / Reactive State separation primitive (H-21, Zone A pure TS).
// Keeps reactive snapshots strictly data-only while exposing a single Object.freeze'd action bundle created once at
// store construction, so action-only consumers never subscribe to high-frequency state updates and action references
// remain `===` invariant across every state transition.

export interface StaticActionsStoreApi<S> {
  get(): S;
  set(next: S | ((current: S) => S)): void;
  batch<R>(run: () => R): R;
}

export interface StaticActionsStore<S, A extends object> {
  getSnapshot(): S;
  subscribe(listener: () => void): () => void;
  /** Frozen action object created once; never mutated and never included inside getSnapshot(). */
  readonly actions: Readonly<A>;
}

export function createStaticActionsStore<S, A extends object>(
  initialState: S,
  buildActions: (api: StaticActionsStoreApi<S>) => A,
): StaticActionsStore<S, A> {
  let state = initialState;
  const listeners = new Set<() => void>();
  let batchDepth = 0;
  let batchBaseline: S | undefined;
  let batchDirty = false;

  const notify = () => {
    for (const listener of [...listeners]) {
      if (listeners.has(listener)) listener();
    }
  };

  const api: StaticActionsStoreApi<S> = {
    get: () => state,
    set: (updater) => {
      const next = typeof updater === "function" ? (updater as (current: S) => S)(state) : updater;
      if (Object.is(next, state)) return;
      state = next;
      if (batchDepth > 0) {
        batchDirty = true;
        return;
      }
      notify();
    },
    batch: (run) => {
      if (batchDepth === 0) {
        batchBaseline = state;
        batchDirty = false;
      }
      batchDepth += 1;
      try {
        return run();
      } finally {
        batchDepth -= 1;
        if (batchDepth === 0) {
          const changed = batchDirty && !Object.is(state, batchBaseline);
          batchBaseline = undefined;
          batchDirty = false;
          if (changed) notify();
        }
      }
    },
  };

  const actions = Object.freeze({ ...buildActions(api) });

  return {
    getSnapshot: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    actions,
  };
}
