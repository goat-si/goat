import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import type { HostClient } from "./client.ts";
import { webT, type WebLocale } from "../i18n/index.ts";

type Watchable = Pick<HostClient, "watchRemoteThreadContextCapability">;

const watch = createClientWatch<"remoteThreadContext", boolean | null>();

const watchable = (client: Watchable | null | undefined): client is Watchable =>
  Boolean(client) && typeof client?.watchRemoteThreadContextCapability === "function";

/**
 * Tracks `host_status.remoteThreadContext` without extra `useEffect` or memo hooks (@goat2/client createClientWatch):
 * - `null`: `host_status` has not arrived yet (do not block sends optimistically).
 * - `true`: host advertises `remoteThreadContext` support.
 * - `false`: host sent `host_status` without `remoteThreadContext: true` (older host would strip `machine`).
 */
export function useRemoteThreadContextSupported(client: Watchable | null | undefined): boolean | null {
  return useSyncExternalStore(
    (onChange) =>
      watchable(client)
        ? watch.subscribe(client, "remoteThreadContext", (emit) => client.watchRemoteThreadContextCapability(emit), onChange)
        : () => {},
    () => (watchable(client) ? watch.read(client, "remoteThreadContext") : null),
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
