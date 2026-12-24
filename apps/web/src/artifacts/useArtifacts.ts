import { useLatestRef } from "../lib/useLatest.ts";
// GOAT Artifacts P1-D: React hooks over the artifacts feed (host/artifacts.ts).
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { EMPTY_ARTIFACT_RECORD, EMPTY_ARTIFACT_WINDOW, artifactsScopeKey, type ArtifactPageSource, type ArtifactRecordView, type ArtifactWindowView, type ArtifactsFeed } from "../host/artifacts.ts";
import { useArtifactsFeed } from "./api.ts";
import { internMachine } from "./artifactMachines.ts";

export { useArtifactsFeed };

const NO_RECORD = () => EMPTY_ARTIFACT_RECORD;

/** What useSyncExternalStore reads for one artifact; a new one releases the record and holds it again. */
function recordSource(client: HostClient | null, machine: MachineRef | null, artifactId: string | null) {
  const held = client !== null && artifactId !== null;
  return {
    client, machine, artifactId,
    subscribe: (changed: () => void) => (held ? client.holdArtifactRecord(machine, artifactId, changed) : () => {}),
    read: () => (held ? client.artifactRecord(machine, artifactId) : EMPTY_ARTIFACT_RECORD),
  };
}

/**
 * One artifact on one machine, read by itself and live while the calling view is mounted (null: none yet, nothing is
 * asked). The machine is not listed, and the view draws again only when this artifact changed.
 */
export function useArtifactRecord(client: HostClient | null, machine: MachineRef | null, artifactId: string | null): ArtifactRecordView {
  const owner = machine ? internMachine(machine) : null;
  const [kept, setKept] = useState(() => recordSource(client, owner, artifactId));
  let source = kept;
  if (source.client !== client || source.machine !== owner || source.artifactId !== artifactId) {
    source = recordSource(client, owner, artifactId);
    setKept(source);
  }
  return useSyncExternalStore(source.subscribe, source.read, NO_RECORD);
}

const NO_WINDOW = () => EMPTY_ARTIFACT_WINDOW;

/** What useSyncExternalStore reads for one window; a new one releases the window and holds it again. */
function windowSource(client: HostClient | null, machine: MachineRef | null, pages: ArtifactPageSource | null) {
  const held = client !== null && pages !== null;
  return {
    client, machine, key: pages?.key ?? null,
    subscribe: (changed: () => void) => (held ? client.holdArtifactWindow(machine, pages, changed) : () => {}),
    read: () => (held ? client.artifactWindow(machine, pages) : EMPTY_ARTIFACT_WINDOW),
    loadMore: () => { if (held) client.loadMoreArtifacts(machine, pages); },
  };
}

/**
 * A window on one machine's artifacts, live while the calling view is mounted (null: none yet, nothing is asked), and
 * loadMore, which reads its next page or again the one that failed. Only the first page is read without it.
 */
export function useArtifactWindow(client: HostClient | null, machine: MachineRef | null, pages: ArtifactPageSource | null): { readonly view: ArtifactWindowView; readonly loadMore: () => void } {
  const owner = machine ? internMachine(machine) : null;
  const [kept, setKept] = useState(() => windowSource(client, owner, pages));
  let source = kept;
  if (source.client !== client || source.machine !== owner || source.key !== (pages?.key ?? null)) {
    source = windowSource(client, owner, pages);
    setKept(source);
  }
  return { view: useSyncExternalStore(source.subscribe, source.read, NO_WINDOW), loadMore: source.loadMore };
}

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
