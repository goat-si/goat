// S5c-C2: whether the connected host runs the bot model policy (host_status.botModelPolicy, S5c-C1b), read without an
// effect: a shared watch per client while any component reads it (@goat2/client createClientWatch). null before a
// host status arrives.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostClient } from "./client.ts";

type Watchable = Pick<HostClient, "watchBotModelPolicyCapability">;

const watch = createClientWatch<"botModelPolicy", boolean | null>();

const watchable = (client: Watchable | null | undefined): client is Watchable =>
  Boolean(client) && typeof client?.watchBotModelPolicyCapability === "function";

function subscribe(client: Watchable | null | undefined, onChange: () => void): () => void {
  if (!watchable(client)) return () => {};
  return watch.subscribe(client, "botModelPolicy", (emit) => client.watchBotModelPolicyCapability(emit), onChange);
}

/** true: send approvedFallbacks / modelOverride; false: the host does not run the policy; null: not known yet. */
export function useBotModelPolicySupported(client: Watchable | null | undefined): boolean | null {
  return useSyncExternalStore(
    (onChange) => subscribe(client, onChange),
    () => (watchable(client) ? watch.read(client, "botModelPolicy") : null),
    () => null,
  );
}
