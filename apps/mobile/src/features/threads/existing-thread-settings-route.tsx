import { createContext, use, useState, useSyncExternalStore, type ReactNode } from "react";
import type { ThreadSettingsSessionProps } from "./thread-settings-session";

export type ExistingThreadSettingsRouteSession = ThreadSettingsSessionProps & {
  readonly ownerId: string;
};

type StoreValue = {
  readonly getSession: () => ExistingThreadSettingsRouteSession | null;
  readonly subscribe: (listener: () => void) => () => void;
  readonly present: (session: ExistingThreadSettingsRouteSession) => void;
  readonly clear: (ownerId: string) => void;
};

function createExistingThreadSettingsRouteStore(): StoreValue {
  let current: ExistingThreadSettingsRouteSession | null = null;
  const listeners = new Set<() => void>();
  const notify = () => {
    for (const listener of listeners) {
      listener();
    }
  };
  return {
    getSession: () => current,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    present: (next) => {
      if (current === next) return;
      current = next;
      notify();
    },
    clear: (ownerId) => {
      if (current?.ownerId !== ownerId) return;
      current = null;
      notify();
    },
  };
}

const Context = createContext<StoreValue | null>(null);

export function ExistingThreadSettingsRouteProvider(props: { readonly children: ReactNode }) {
  // Stable external store keeps provider value constant so present()/clear() never broadcast
  // root-level React re-renders across unrelated mounted screens and composers.
  const [store] = useState(createExistingThreadSettingsRouteStore);
  return <Context.Provider value={store}>{props.children}</Context.Provider>;
}

function useExistingThreadSettingsRouteStore(): StoreValue {
  const value = use(Context);
  if (!value) {
    throw new Error(
      "useExistingThreadSettingsRoutePresentation must be used inside ExistingThreadSettingsRouteProvider.",
    );
  }
  return value;
}

function useSettingsRouteSnapshot<T>(select: (session: ExistingThreadSettingsRouteSession | null) => T): T {
  const store = useExistingThreadSettingsRouteStore();
  const snapshot = () => select(store.getSession());
  return useSyncExternalStore(store.subscribe, snapshot, snapshot);
}

/** Subscribes to the active settings route session (used only by the presented route screens). */
export function useExistingThreadSettingsRouteSession(): ExistingThreadSettingsRouteSession | null {
  return useSettingsRouteSnapshot((session) => session);
}

/**
 * Who owns the presented settings session, or null when none is presented. Re-renders only when the
 * owner changes, not on every prompt or option change the sheet publishes.
 */
export function useExistingThreadSettingsRouteOwner(): string | null {
  return useSettingsRouteSnapshot((session) => session?.ownerId ?? null);
}

/**
 * Stable actions-only presentation hook (`present`/`clear`) for composers. Does NOT subscribe to
 * `session`, so tapping the model picker never re-renders the root provider or sibling composers.
 */
export function useExistingThreadSettingsRoutePresentation() {
  const store = useExistingThreadSettingsRouteStore();
  return { present: store.present, clear: store.clear };
}
