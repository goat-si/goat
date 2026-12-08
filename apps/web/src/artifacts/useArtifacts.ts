import { useLatestRef } from "../lib/useLatest.ts";
// GOAT Artifacts P1-D: React hooks over the artifacts feed (host/artifacts.ts).
import { useEffect, useRef } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { artifactsScopeKey, type ArtifactsFeed } from "../host/artifacts.ts";
import { useArtifactsFeed } from "./api.ts";

/**
 * The feed, with these machines' artifacts listed and live while the calling view is mounted. ART-UX: a change in the
 * machine set holds only the machines that came and releases only the ones that went; the others keep their feed
 * and their list (releasing and re-holding every machine reset them all to "loading", one cause of the flicker).
 */
export function useArtifactScopes(client: HostClient | null, machines: readonly (MachineRef | null)[]): ArtifactsFeed {
  const feed = useArtifactsFeed(client);
  const machinesRef = useLatestRef(machines);
  const held = useRef(new Map<string, () => void>());
  const key = machines.map((m) => artifactsScopeKey(m)).join("|");
  // oxlint-disable-next-line goat/react-effect-budget -- Releases every held machine feed when the view unmounts or the host client changes.
  useEffect(() => {
    const holds = held.current;
    return () => {
      for (const release of holds.values()) release();
      holds.clear();
    };
  }, [client]);
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the host's artifact subscriptions for these machines while the view is mounted.
  useEffect(() => {
    if (!client) return;
    const wanted = new Map(machinesRef.current.map((m) => [artifactsScopeKey(m), m] as const));
    for (const [scope, release] of held.current) {
      if (!wanted.has(scope)) { release(); held.current.delete(scope); }
    }
    for (const [scope, machine] of wanted) {
      if (!held.current.has(scope)) held.current.set(scope, client.holdArtifacts(machine));
    }
  }, [client, key]);
  return feed;
}
