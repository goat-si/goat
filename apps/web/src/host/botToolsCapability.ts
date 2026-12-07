// goat2_p7_host_events S1: whether the connected host keeps bot tools (host_status.botTools), read without an effect: a
// shared watch per client while any component reads it (@goat2/client createClientWatch). null before a status.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { HostClient } from "./client.ts";

type Watchable = Pick<HostClient, "watchBotToolsCapability">;

const watch = createClientWatch<"botTools", boolean | null>();

const watchable = (client: Watchable | null | undefined): client is Watchable =>
  Boolean(client) && typeof client?.watchBotToolsCapability === "function";

function subscribe(client: Watchable | null | undefined, onChange: () => void): () => void {
  if (!watchable(client)) return () => {};
  return watch.subscribe(client, "botTools", (emit) => client.watchBotToolsCapability(emit), onChange);
}

/** true: the host takes update_bot.tools; false: it does not (it would drop them); null: not known yet. */
export function useBotToolsSupported(client: Watchable | null | undefined): boolean | null {
  return useSyncExternalStore(
    (onChange) => subscribe(client, onChange),
    () => (watchable(client) ? watch.read(client, "botTools") : null),
    () => null,
  );
}
