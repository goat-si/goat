import { useSyncExternalStore } from "react";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import type { HostClient } from "./client.ts";
import { webT, type WebLocale } from "../i18n/index.ts";

interface ClientCapabilityEntry {
  value: boolean | null;
  readonly listeners: Set<() => void>;
  unsubscribe: (() => void) | null;
}

const clientEntries = new WeakMap<object, ClientCapabilityEntry>();

function getEntry(client: object): ClientCapabilityEntry {
  let entry = clientEntries.get(client);
  if (!entry) {
    entry = { value: null, listeners: new Set(), unsubscribe: null };
    clientEntries.set(client, entry);
  }
  return entry;
}

function subscribeClient(
  client: Pick<HostClient, "watchRemoteThreadContextCapability"> | null | undefined,
  onStoreChange: () => void,
): () => void {
  if (!client || typeof client.watchRemoteThreadContextCapability !== "function") {
    return () => {};
  }
  const entry = getEntry(client);
  entry.listeners.add(onStoreChange);
  if (!entry.unsubscribe) {
    entry.unsubscribe = client.watchRemoteThreadContextCapability((supported) => {
      if (entry.value !== supported) {
        entry.value = supported;
        for (const listener of entry.listeners) {
          listener();
        }
      }
    });
  }
  return () => {
    entry.listeners.delete(onStoreChange);
    if (entry.listeners.size === 0 && entry.unsubscribe) {
      entry.unsubscribe();
      entry.unsubscribe = null;
      entry.value = null;
    }
  };
}

function snapshotClient(
  client: Pick<HostClient, "watchRemoteThreadContextCapability"> | null | undefined,
): boolean | null {
  if (!client || typeof client.watchRemoteThreadContextCapability !== "function") {
    return null;
  }
  return clientEntries.get(client)?.value ?? null;
}

/**
 * Tracks `host_status.remoteThreadContext` without extra `useEffect` or memo hooks:
 * - `null`: `host_status` has not arrived yet (do not block sends optimistically).
 * - `true`: host advertises `remoteThreadContext` support.
 * - `false`: host sent `host_status` without `remoteThreadContext: true` (older host would strip `machine`).
 */
export function useRemoteThreadContextSupported(
  client: Pick<HostClient, "watchRemoteThreadContextCapability"> | null | undefined,
): boolean | null {
  return useSyncExternalStore(
    (onStoreChange) => subscribeClient(client, onStoreChange),
    () => snapshotClient(client),
    () => null,
  );
}

/** True when `records` includes at least one remote `@thread` mention (`machine` present). */
export function hasRemoteThreadContextRecord(
  records: ReadonlyArray<ComposerContextRecord> | null | undefined,
): boolean {
  if (!records || records.length === 0) return false;
  return records.some((record) => record.kind === "thread" && Boolean(record.machine));
}

/**
 * Returns a localized error notice when the connected host explicitly lacks `remoteThreadContext`
 * (`supported === false`) and the outgoing message includes a remote `@thread` context record.
 * Returning this notice prevents sending a record that an older host would silently strip of `machine`.
 */
export function remoteThreadContextUnsupportedError(
  records: ReadonlyArray<ComposerContextRecord>,
  supported: boolean | null,
  locale: WebLocale,
): string | null {
  if (supported !== false || records.length === 0) return null;
  const seen = new Set<string>();
  const names: string[] = [];
  for (const record of records) {
    if (record.kind !== "thread" || !record.machine) continue;
    const label = record.machine.name.trim() || record.machine.nodeId;
    if (!seen.has(label)) {
      seen.add(label);
      names.push(label);
    }
  }
  if (names.length === 0) return null;
  return webT("context.remoteThreadUnsupported", { machines: names.join(", ") }, locale);
}
