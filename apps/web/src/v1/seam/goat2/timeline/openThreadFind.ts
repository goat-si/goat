import { ThreadId } from "@goat/contracts";
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import {
  closeThreadFind,
  openThreadFind,
  openThreadFindOnQuery,
  useThreadFindStore,
} from "../../../components/chat/threadFindStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

function findKeyForId(id: string): string {
  return scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(id)));
}

export function openThreadFindForId(id: string): void {
  openThreadFind(findKeyForId(id));
}

export function openThreadFindQueryForId(id: string, query: string): void {
  openThreadFindOnQuery(findKeyForId(id), { query });
}

export function closeThreadFindForSurface(): void {
  closeThreadFind();
}

export function useThreadFindQueryForId(id: string | null): string {
  const expected = id ? findKeyForId(id) : null;
  return useThreadFindStore((state) => (expected !== null && state.threadKey === expected ? state.query.trim().toLowerCase() : ""));
}
