// Whether the host has said if it has pull requests (host_status). Until then "not enabled" is not known either.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostClient } from "../host/client.ts";

const watch = createClientWatch<"forge", boolean>();
const canWatch = (client: HostClient | null): client is HostClient => typeof client?.watchHostStatus === "function";

export function useForgeKnown(client: HostClient | null): boolean {
  return useSyncExternalStore(
    (onChange) => (canWatch(client)
      ? watch.subscribe(client, "forge", (emit) => client.watchHostStatus((status, event) =>
        emit(status !== null || event === "error" || Boolean(client.getSnapshot().accessRefused))), onChange)
      : () => {}),
    () => !canWatch(client) || watch.read(client, "forge") === true,
    () => true,
  );
}
