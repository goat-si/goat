// The Terminals workspace's tabs and split trees (terminalsWorkspace.ts), kept in localStorage per browser profile so a
// reload brings the same arrangement back; the PTYs themselves live on their hosts and are re-listed from there.
import { useSyncExternalStore } from "react";
import { EMPTY_TERMINALS_WORKSPACE, parseTerminalsWorkspace, serializeTerminalsWorkspace, type TerminalsWorkspaceState } from "./terminalsWorkspace.ts";

export const TERMINALS_WORKSPACE_STORAGE_KEY = "goat2:terminals-workspace:v1";

export class TerminalsStore {
  private state: TerminalsWorkspaceState;
  private readonly listeners = new Set<() => void>();
  private readonly key: string | null;
  constructor(key: string | null) {
    this.key = key;
    let raw: string | null = null;
    try {
      raw = key && typeof localStorage !== "undefined" ? localStorage.getItem(key) : null;
    } catch {
      raw = null;
    }
    this.state = raw ? parseTerminalsWorkspace(raw) : EMPTY_TERMINALS_WORKSPACE;
  }
  getSnapshot = (): TerminalsWorkspaceState => this.state;
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  update = (fn: (state: TerminalsWorkspaceState) => TerminalsWorkspaceState): void => {
    const next = fn(this.state);
    if (next === this.state) return;
    this.state = next;
    if (this.key) {
      try { localStorage.setItem(this.key, serializeTerminalsWorkspace(next)); } catch { /* Storage full or off: the layout still works for this window. */ }
    }
    for (const listener of this.listeners) listener();
  };
}

let shared: TerminalsStore | null = null;

export function terminalsStore(): TerminalsStore {
  shared ??= new TerminalsStore(TERMINALS_WORKSPACE_STORAGE_KEY);
  return shared;
}

export function useTerminalsWorkspace(store: TerminalsStore): TerminalsWorkspaceState {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}
