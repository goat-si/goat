import { addDismissedFailover, parseDismissedFailovers } from "@goat2/client/pool-brain";
import { nativeSecretStore } from "../../../persistence/namespaced-secure-store";
import { useSyncExternalStore } from "react";
import { whenProtectedDataAvailable } from "../../../lib/protectedData";

const key = "goat.pool-failovers-dismissed.v1";
let ids: readonly string[] | null = null;
let loading: Promise<void> | null = null;
let writing = false;
let dirty = false;
const listeners = new Set<() => void>();
const emit = () => { for (const listener of listeners) listener(); };
function load() {
  loading ??= (async () => {
    let stored: readonly string[] = [];
    try { await whenProtectedDataAvailable(); stored = parseDismissedFailovers(await nativeSecretStore.getItemAsync(key)); } catch { /* Keep session dismissals when protected storage is unavailable. */ }
    for (const id of ids ?? []) stored = addDismissedFailover(stored, id);
    ids = stored;
    emit();
  })();
}
function subscribe(listener: () => void) { listeners.add(listener); load(); return () => { listeners.delete(listener); }; }
export function useDismissedPoolFailovers() { return useSyncExternalStore(subscribe, () => ids, () => null); }
export function dismissPoolFailover(id: string) {
  ids = addDismissedFailover(ids ?? [], id);
  emit();
  dirty = true;
  if (writing) return;
  writing = true;
  void (async () => {
    while (dirty) {
      dirty = false;
      try { await whenProtectedDataAvailable(); await nativeSecretStore.setItemAsync(key, JSON.stringify(ids)); } catch { /* Dismissal remains for this session. */ }
    }
    writing = false;
  })();
}
