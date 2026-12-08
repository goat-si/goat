// GOAT Artifacts P1-D: React hooks over the artifacts feed (host/artifacts.ts).
import { useEffect, useRef } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { artifactsScopeKey, type ArtifactsFeed } from "../host/artifacts.ts";
import { useArtifactsFeed } from "./api.ts";

/** The feed, with these machines' artifacts listed and live while the calling view is mounted. */
export function useArtifactScopes(client: HostClient | null, machines: readonly (MachineRef | null)[]): ArtifactsFeed {
  const feed = useArtifactsFeed(client);
  const machinesRef = useRef(machines);
  machinesRef.current = machines;
  const key = machines.map((m) => artifactsScopeKey(m)).join("|");
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the host's artifact subscriptions for these machines while the view is mounted.
  useEffect(() => {
    if (!client) return;
    const releases = machinesRef.current.map((machine) => client.holdArtifacts(machine));
    return () => { for (const release of releases) release(); };
  }, [client, key]);
  return feed;
}
