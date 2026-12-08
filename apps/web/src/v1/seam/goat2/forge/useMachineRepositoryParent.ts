import { useEffect, useState, useSyncExternalStore } from "react";
import type { HostClient } from "../../../../host/client";

const noSubscription = () => () => {};
const disconnected = () => false;

/** Unknown peers never receive repository-parent fields. */
export function useMachineRepositoryParent(client: HostClient | null, nodeId: string | undefined): readonly [boolean, boolean] {
  const connected = useSyncExternalStore(client?.subscribe ?? noSubscription, client ? () => client.getSnapshot().connection === "open" : disconnected, disconnected);
  const [held, setHeld] = useState<{ client: HostClient; nodeId: string; supported: boolean; fork: boolean } | null>(null);
  // ratchet-allow react-effect-hooks -- read the target peer's advertised capability, discarding stale answers
  useEffect(() => {
    if (!client || !nodeId || !connected || typeof client.command !== "function") return;
    let live = true;
    void client.command({ type: "get_machine_new_thread_options", machine: { nodeId, name: nodeId } }).then((result) => {
      const options = result.ok ? result.value?.machineNewThreadOptions as ({ repositoryParent?: boolean; createPrFork?: boolean } | undefined) : undefined;
      if (live) setHeld({ client, nodeId, supported: options?.repositoryParent === true, fork: options?.createPrFork === true });
    }, () => { if (live) setHeld({ client, nodeId, supported: false, fork: false }); });
    return () => { live = false; };
  }, [client, nodeId, connected]);
  const valid = connected && !!nodeId && held?.client === client && held.nodeId === nodeId;
  return [!!valid && held.supported, !!valid && held.fork];
}
