import { useState, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";

type Status = "idle" | "pending" | "done" | "failed";

// Subscribe only for a committed route. A page lookup can outlive its route,
// so its completion belongs to this target and never settles the next one.
function selection(client: HostClient, target: string | null) {
  let status: Status = target === null ? "idle" : "pending";
  return {
    client, target,
    read: () => status,
    subscribe(notify: () => void) {
      if (target === null || status !== "pending") return () => {};
      let current = true;
      void client.lookupProjectCards([target]).then(ok => {
        if (!current) return;
        status = ok ? "done" : "failed";
        notify();
      });
      return () => { current = false; };
    },
  };
}

export function usePendingProjectCard(client: HostClient, key: string | null, caughtUp: boolean) {
  const target = caughtUp && client.projectPages?.partial ? key : null;
  const [lookup, setLookup] = useState(() => selection(client, target));
  if (lookup.client !== client || lookup.target !== target) setLookup(selection(client, target));
  return useSyncExternalStore(lookup.subscribe, lookup.read, lookup.read);
}
