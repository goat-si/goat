// What the connected host advertises, for the feature slot gate (@goat2/features gateFeature): the host_status flags that
// are true, and host_status.contractsVersion (a host before that field sends none, which is 0). Null until the first
// status, so a gated feature waits instead of reading a host it has not heard from as an old one. A host that refuses
// subscribe_host_status advertises nothing (too old for any gated feature); a reconnect keeps the last hello until the
// next status, so a rendered feature is not unmounted by it.
import { useSyncExternalStore } from "react";
import type { HostFrame } from "@goat2/contracts-rs";
import type { HostHello } from "@goat2/features";
import { useOptionalHostClient } from "../host/HostProvider.tsx";

type HostStatus = Extract<HostFrame, { type: "host_status" }>;
type StatusSource = { watchHostStatus(cb: (status: HostStatus | null, event?: "status" | "error" | "reset") => void): () => void };

/** A host that refuses subscribe_host_status: no capability and contracts version 0. */
const REFUSED: HostHello = { capabilities: new Set(), contractsVersion: 0 };

export function hostHelloOf(status: HostStatus | null): HostHello | null {
  if (status === null) return null;
  const capabilities = new Set<string>();
  for (const [key, value] of Object.entries(status)) if (value === true) capabilities.add(key);
  return { capabilities, contractsVersion: status.contractsVersion ?? 0 };
}

// One hello per status frame and one subscribe function per client: the feed replays its latest status on every
// subscribe, so a fresh object or a fresh subscribe each render would make React subscribe and render again forever. The
// last hello is kept only while a gated slot is subscribed: after the last one unmounts the feed's later statuses do not
// reach this map, so a remount starts from "not known yet" (pending) until the feed replays the live status.
const hellos = new WeakMap<HostStatus, HostHello>();
const latest = new WeakMap<StatusSource, HostHello | null>();
const subscriberCounts = new WeakMap<StatusSource, number>();
const subscribers = new WeakMap<StatusSource, (onChange: () => void) => () => void>();
const NO_SUBSCRIBE = () => () => {};
const UNKNOWN = () => null;

function helloFor(status: HostStatus | null): HostHello | null {
  if (status === null) return null;
  const known = hellos.get(status);
  if (known) return known;
  const hello = hostHelloOf(status);
  if (hello) hellos.set(status, hello);
  return hello;
}

function subscribeTo(source: StatusSource): (onChange: () => void) => () => void {
  const known = subscribers.get(source);
  if (known) return known;
  const subscribe = (onChange: () => void) => {
    subscriberCounts.set(source, (subscriberCounts.get(source) ?? 0) + 1);
    const stop = source.watchHostStatus((status, event) => {
      if (event === "error") latest.set(source, REFUSED);
      else if (status !== null) latest.set(source, helloFor(status));
      else if (!latest.get(source)) latest.set(source, null);
      onChange();
    });
    return () => {
      stop();
      const left = (subscriberCounts.get(source) ?? 1) - 1;
      if (left > 0) subscriberCounts.set(source, left);
      else {
        subscriberCounts.delete(source);
        latest.delete(source);
      }
    };
  };
  subscribers.set(source, subscribe);
  return subscribe;
}

/** The host's hello while `enabled` (a feature that requires nothing does not subscribe), else null. */
export function useHostHello(enabled: boolean): HostHello | null {
  const client = useOptionalHostClient();
  const source: StatusSource | null = enabled && client !== null && typeof client.watchHostStatus === "function" ? client : null;
  return useSyncExternalStore(
    source ? subscribeTo(source) : NO_SUBSCRIBE,
    source ? () => latest.get(source) ?? null : UNKNOWN,
    UNKNOWN,
  );
}
