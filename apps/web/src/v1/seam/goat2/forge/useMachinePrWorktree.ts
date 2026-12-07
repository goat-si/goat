// Whether the machine that owns a remote thread checks out pull requests into a worktree of its own
// (MachineNewThreadOptions.prWorktreeCheckout, set by this host from that machine's capability). Read through
// get_machine_new_thread_options, the per-machine read the remote model chip already uses (providers/machineProviders.ts).
import { useEffect, useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";

/** "yes" / "no" once the machine answered; "unknown" while loading, after a failed read, or without a machine or client. */
export type MachinePrWorktree = "yes" | "no" | "unknown";

const NO_SUBSCRIPTION = () => () => {};
const NOT_CONNECTED = () => false;

/** `client` is the PR surface's optional host client: the surface also renders without a HostProvider (Code tab tests). */
export function useMachinePrWorktree(client: HostClient | null, machine: MachineRef | null | undefined): MachinePrWorktree {
  const connected = useSyncExternalStore(client?.subscribe ?? NO_SUBSCRIPTION, client ? () => client.getSnapshot().connection === "open" : NOT_CONNECTED, NOT_CONNECTED);
  const nodeId = machine?.nodeId ?? null;
  const [held, setHeld] = useState<{ client: unknown; nodeId: string; value: MachinePrWorktree } | null>(null);
  // ratchet-allow react-effect-hooks -- asks the owning machine over a peer RPC and drops a stale reply
  useEffect(() => {
    if (!client || !machine || !connected) return;
    let active = true;
    const done = (value: MachinePrWorktree) => { if (active) setHeld({ client, nodeId: machine.nodeId, value }); };
    client.command({ type: "get_machine_new_thread_options", machine }).then((result) => {
      const options = result.ok ? result.value?.machineNewThreadOptions : undefined;
      done(options ? (options.prWorktreeCheckout === true ? "yes" : "no") : "unknown");
    }, () => done("unknown"));
    return () => { active = false; };
  }, [client, nodeId, connected]);
  return held && held.client === client && held.nodeId === nodeId ? held.value : "unknown";
}
