// host_status.cloudAgents: this host has a cloud provider that works. Nothing of this folder shows or loads without it.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostClient } from "../host/client.ts";

type StatusClient = Pick<HostClient, "watchHostStatus">;
const watch = createClientWatch<"cloudAgents", boolean | null>();
const watchable = (client: Partial<StatusClient> | null | undefined): client is StatusClient => typeof client?.watchHostStatus === "function";

/** The flag as the sidebar's slot last heard it, for code outside a render. */
export const cloudAgentsOn = (client: object | null): boolean => {
  const host = client as Partial<StatusClient> | null;
  return watchable(host) && watch.read(host, "cloudAgents") === true;
};

export function useCloudAgentsFlag(client: Partial<StatusClient> | null | undefined): boolean {
  return useSyncExternalStore(
    (onChange) => watchable(client)
      ? watch.subscribe(client, "cloudAgents", (emit) => client.watchHostStatus((status) => emit(status?.cloudAgents === true)), onChange)
      : () => {},
    () => watchable(client) && watch.read(client, "cloudAgents") === true,
    () => false,
  );
}
