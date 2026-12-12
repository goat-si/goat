// What the connected host advertises, for the feature slot gate (@goat2/features gateFeature): the host_status flags that
// are true, and host_status.contractsVersion (a host before that field sends none, which is 0). Null until the first
// status, so a gated feature waits instead of reading a host it has not heard from as an old one.
import { useSyncExternalStore } from "react";
import type { HostFrame } from "@goat2/contracts-rs";
import type { HostHello } from "@goat2/features";
import { useOptionalHostClient } from "../host/HostProvider.tsx";

type HostStatus = Extract<HostFrame, { type: "host_status" }>;
type StatusSource = { watchHostStatus(cb: (status: HostStatus | null) => void): () => void };

export function hostHelloOf(status: HostStatus | null): HostHello | null {
  if (status === null) return null;
  const capabilities = new Set<string>();
  for (const [key, value] of Object.entries(status)) if (value === true) capabilities.add(key);
  return { capabilities, contractsVersion: status.contractsVersion ?? 0 };
}

const latest = new WeakMap<StatusSource, HostHello | null>();
const NO_SUBSCRIBE = () => () => {};
const UNKNOWN = () => null;

/** The host's hello while `enabled` (a feature that requires nothing does not subscribe), else null. */
export function useHostHello(enabled: boolean): HostHello | null {
  const client = useOptionalHostClient();
  const source: StatusSource | null = enabled && client !== null && typeof client.watchHostStatus === "function" ? client : null;
  return useSyncExternalStore(
    source
      ? (onChange) =>
          source.watchHostStatus((status) => {
            latest.set(source, hostHelloOf(status));
            onChange();
          })
      : NO_SUBSCRIBE,
    source ? () => latest.get(source) ?? null : UNKNOWN,
    UNKNOWN,
  );
}
