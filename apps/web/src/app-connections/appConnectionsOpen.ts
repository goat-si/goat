// Lightweight open/close state for App Connections so the Bot Home entry buttons and host mount
// stay out of the heavy connector/OAuth/model/i18n modules until the deferred watcher or dialog loads.
import { useSyncExternalStore } from "react";
import type { AppFlow } from "./appConnectionsModel.ts";

export interface AppConnectionsState {
  readonly open: boolean;
  /** The app whose page is shown; null shows the list. */
  readonly appId: string | null;
  /** The app whose page was just left, so its row takes the keyboard focus back. */
  readonly leftId: string | null;
  readonly flows: Readonly<Record<string, AppFlow>>;
}

let state: AppConnectionsState = { open: false, appId: null, leftId: null, flows: {} };
const listeners = new Set<() => void>();
let onOpenHook: (() => void) | null = null;

export function getAppConnectionsState(): AppConnectionsState {
  return state;
}

export function setAppConnectionsState(next: Partial<AppConnectionsState>): void {
  state = { ...state, ...next };
  for (const listener of listeners) listener();
}

export function registerAppConnectionsOpenHook(hook: () => void): void {
  onOpenHook = hook;
}

const subscribeState = (listener: () => void) => {
  listeners.add(listener);
  return () => listeners.delete(listener);
};

export const useAppConnectionsState = (): AppConnectionsState => useSyncExternalStore(subscribeState, () => state, () => state);

/**
 * Opens the list, or one app's page. When the full store is loaded it also settles any cancelled notice
 * and refreshes the connector list; when opened before the store loads, the store refreshes on init.
 */
export function openAppConnections(appId: string | null = null): void {
  onOpenHook?.();
  setAppConnectionsState({
    open: true,
    appId,
    leftId: null,
    flows: Object.fromEntries(Object.entries(state.flows).filter(([, flow]) => flow.kind !== "failed")),
  });
}

export const closeAppConnections = (): void => setAppConnectionsState({ open: false, appId: null, leftId: null });
export const showApp = (appId: string | null): void => setAppConnectionsState({ appId, leftId: appId === null ? state.appId : null });
