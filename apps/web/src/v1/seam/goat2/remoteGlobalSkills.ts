// Settings > Skills & MCP for another machine of the fleet (host_status.remoteSkillsMcp): that machine's own global
// skills inventory, rescanned and changed there over Pen 2 (ui_remote_settings.skills_mcp/1). Kept apart from the
// connected host's shared global skills feed (globalSkillsFeed.ts), which the composer reads for this machine.
import { useEffect, useRef, useState } from "react";
import type { GlobalSkillsInventory, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";

export type RemoteSkillsOutcome =
  | { readonly ok: true; readonly value: GlobalSkillsInventory }
  | { readonly ok: false; readonly error: string };

export interface RemoteGlobalSkills {
  readonly inventory: GlobalSkillsInventory | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly rescan: () => Promise<RemoteSkillsOutcome>;
  readonly remove: (name: string) => Promise<RemoteSkillsOutcome>;
}

const STALE: RemoteSkillsOutcome = { ok: false, error: "The selected machine changed." };

/** `machine` null: nothing (the local feed serves this machine). Reloads when the client, machine or live state
 * changes. Every request takes a new generation, as does every such change: only the newest request's answer is shown,
 * so an older answer (A -> B -> A, a reconnect, two rescans in flight) never replaces a newer inventory. */
export function useRemoteGlobalSkills(client: HostClient | null, machine: MachineRef | null, live: boolean): RemoteGlobalSkills {
  const [inventory, setInventory] = useState<GlobalSkillsInventory | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  const nodeId = machine?.nodeId ?? null;

  const run = async (send: () => ReturnType<HostClient["rescanGlobalSkills"]>): Promise<RemoteSkillsOutcome> => {
    const mine = ++generation.current;
    setLoading(true);
    const result = await send();
    if (generation.current !== mine) return STALE;
    setLoading(false);
    if (!result.ok || !result.value?.globalSkills) {
      const message = result.error?.message || "Could not load skills from that machine.";
      setError(message);
      return { ok: false, error: message };
    }
    setError(null);
    setInventory(result.value.globalSkills);
    return { ok: true, value: result.value.globalSkills };
  };

  const rescan = (): Promise<RemoteSkillsOutcome> =>
    client && machine ? run(() => client.rescanGlobalSkills({ machine })) : Promise.resolve({ ok: false, error: "Not connected to the GOAT host." });
  const remove = (name: string): Promise<RemoteSkillsOutcome> =>
    client && machine ? run(() => client.removeGlobalSkill(name, undefined, machine)) : Promise.resolve({ ok: false, error: "Not connected to the GOAT host." });

  // oxlint-disable-next-line goat/react-effect-budget -- load the selected machine's skills when its settings feed becomes live
  useEffect(() => {
    generation.current += 1;
    setInventory(null);
    setError(null);
    setLoading(false);
    if (client && machine && live) void rescan();
  }, [client, nodeId, live]); // eslint-disable-line react-hooks/exhaustive-deps -- reload per client, machine and live state only

  return { inventory, loading, error, rescan, remove };
}

