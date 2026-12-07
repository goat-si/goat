// Whether the machine that owns a remote thread checks out pull requests into a worktree of its own
// (MachineNewThreadOptions.prWorktreeCheckout, set by this host from that machine's capability). Read through
// get_machine_new_thread_options, the per-machine read the remote model chip already uses (providers/machineProviders.ts).
import { useEffect, useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useClient, useHostSelector } from "../../../../host/HostProvider.tsx";

/** "yes" / "no" once the machine answered; "unknown" while loading, after a failed read, or without a machine. */
export type MachinePrWorktree = "yes" | "no" | "unknown";

export function useMachinePrWorktree(machine: MachineRef | null | undefined): MachinePrWorktree {
  const client = useClient();
  const connected = useHostSelector((snapshot) => snapshot.connection === "open", Object.is);
  const nodeId = machine?.nodeId ?? null;
  const [held, setHeld] = useState<{ client: unknown; nodeId: string; value: MachinePrWorktree } | null>(null);
  // ratchet-allow react-effect-hooks -- asks the owning machine over a peer RPC and drops a stale reply
  useEffect(() => {
    if (!machine || !connected) return;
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
