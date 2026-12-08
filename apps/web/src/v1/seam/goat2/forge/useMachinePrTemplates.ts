import { useEffect, useState, useSyncExternalStore } from "react";
import type { HostClient } from "../../../../host/client";

const NO_SUBSCRIPTION = () => () => {};
const NOT_CONNECTED = () => false;

/** An unknown or older peer is never sent template-specific fields. */
export function useMachinePrTemplates(client: HostClient | null, nodeId: string | undefined): boolean {
  const connected = useSyncExternalStore(client?.subscribe ?? NO_SUBSCRIPTION, client ? () => client.getSnapshot().connection === "open" : NOT_CONNECTED, NOT_CONNECTED);
  const [held, setHeld] = useState<{ client: HostClient; nodeId: string; supported: boolean } | null>(null);
  // ratchet-allow react-effect-hooks -- read the owning peer's capability and discard stale replies
  useEffect(() => {
    if (!client || !nodeId || !connected || typeof client.command !== "function") return;
    let live = true;
    void client.command({ type: "get_machine_new_thread_options", machine: { nodeId, name: nodeId } }).then((result) => {
      const options = result.ok ? result.value?.machineNewThreadOptions as ({ prTemplates?: boolean } | undefined) : undefined;
      if (live) setHeld({ client, nodeId, supported: options?.prTemplates === true });
    }, () => { if (live) setHeld({ client, nodeId, supported: false }); });
    return () => { live = false; };
  }, [client, nodeId, connected]);
  return connected && !!nodeId && held?.client === client && held.nodeId === nodeId && held.supported;
}
