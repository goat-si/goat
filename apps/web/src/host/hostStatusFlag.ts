// A host_status flag read while rendering. The flags live beside HostClient's snapshot and a status changes no snapshot by
// itself: client.subscribe fires only when the client also re-reads its cards for that status (launchPages), so a screen
// that relies on it can keep the answer from before the status. Read a flag in render through this hook; an event handler
// may still ask the client directly.
import { useSyncExternalStore } from "react";

/** The part of the host client this needs; fakes in tests may lack it, and then hear nothing. */
export interface HostStatusWatchable {
  readonly watchHostStatus?: (cb: (status: unknown) => void) => () => void;
}

type Subscribe = (onChange: () => void) => () => void;
const noSubscribe: Subscribe = () => () => {};
const subscribers = new WeakMap<HostStatusWatchable, Subscribe>();

/** One subscribe function per client, so a render never subscribes again. */
export function hostStatusSubscriber(client: HostStatusWatchable | null | undefined): Subscribe {
  const watch = client?.watchHostStatus;
  if (!client || typeof watch !== "function") return noSubscribe;
  let subscribe = subscribers.get(client);
  if (!subscribe) {
    subscribe = (onChange) => watch.call(client, () => onChange());
    subscribers.set(client, subscribe);
  }
  return subscribe;
}

/** The flag as the host said it, read again on every status; null without a client and until a status arrives. */
export function useHostStatusFlag<C extends HostStatusWatchable>(
  client: C | null | undefined,
  read: (client: C) => boolean | null | undefined,
): boolean | null {
  return useSyncExternalStore(
    hostStatusSubscriber(client),
    () => (client ? (read(client) ?? null) : null),
    () => null,
  );
}
