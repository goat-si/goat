import { useLatestRef } from "../lib/useLatest.ts";
// GOAT Artifacts P1-D: React hooks over the artifacts feed (host/artifacts.ts).
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { EMPTY_ARTIFACT_RECORD, EMPTY_ARTIFACT_WINDOW, artifactsScopeKey, libraryFilterKey, type ArtifactFacetsView, type ArtifactLibraryFilter, type ArtifactPageSource, type ArtifactRecordView, type ArtifactWindowView, type ArtifactsFeed } from "../host/artifacts.ts";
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
function windowSource(client: HostClient | null, machine: MachineRef | null, pages: ArtifactPageSource | null, everyPage: boolean) {
  const held = client !== null && pages !== null;
  const subscribe = (changed: () => void) => {
    if (!held) return () => {};
    if (!everyPage) return client.holdArtifactWindow(machine, pages, changed);
    let live = true;
    // One page after another, each asked for after the feed has told everyone about the last.
    const readOn = () => queueMicrotask(() => {
      if (!live) return;
      const view = client.artifactWindow(machine, pages);
      if (view.status === "ready" && view.hasMore && !view.reading && view.message === null) client.loadMoreArtifacts(machine, pages);
    });
    const release = client.holdArtifactWindow(machine, pages, () => { changed(); readOn(); });
    readOn();
    return () => {
      live = false;
      release();
    };
  };
  return {
    client, machine, key: pages?.key ?? null,
    subscribe,
    read: () => (held ? client.artifactWindow(machine, pages) : EMPTY_ARTIFACT_WINDOW),
    loadMore: () => { if (held) client.loadMoreArtifacts(machine, pages); },
  };
}

/**
 * A window on one machine's artifacts, live while the calling view is mounted (null: none yet, nothing is asked), and
 * loadMore, which reads its next page or again the one that failed. Only the first page is read without it, unless the
 * view asks for everyPage: then the next is read after each one, until the last or a page that fails.
 */
export function useArtifactWindow(client: HostClient | null, machine: MachineRef | null, pages: ArtifactPageSource | null, everyPage = false): { readonly view: ArtifactWindowView; readonly loadMore: () => void } {
  const owner = machine ? internMachine(machine) : null;
  const [kept, setKept] = useState(() => windowSource(client, owner, pages, everyPage));
  let source = kept;
  if (source.client !== client || source.machine !== owner || source.key !== (pages?.key ?? null)) {
    source = windowSource(client, owner, pages, everyPage);
    setKept(source);
  }
  return { view: useSyncExternalStore(source.subscribe, source.read, NO_WINDOW), loadMore: source.loadMore };
}

/** One thing the feed holds for a view. */
interface Held<T> {
  readonly key: string;
  readonly subscribe: (changed: () => void) => () => void;
  readonly read: () => T;
}

/**
 * Several held things as one store: a new array only when one of them changed. The release waits a moment: when one of
 * them comes or goes, the others are held by the next store first, so they keep what they have read.
 */
function heldSource<T>(client: HostClient | null, key: string, held: readonly Held<T>[]) {
  let last: readonly T[] = [];
  return {
    client, key,
    subscribe: (changed: () => void) => {
      const releases = held.map((one) => one.subscribe(changed));
      return () => queueMicrotask(() => { for (const release of releases) release(); });
    },
    read: () => {
      const next = held.map((one) => one.read());
      if (next.length !== last.length || next.some((view, i) => view !== last[i])) last = next;
      return last;
    },
  };
}

function useHeld<T>(client: HostClient | null, held: readonly Held<T>[]): readonly T[] {
  const key = held.map((one) => one.key).join("\u0001");
  const [kept, setKept] = useState(() => heldSource(client, key, held));
  let source = kept;
  if (source.client !== client || source.key !== key) {
    source = heldSource(client, key, held);
    setKept(source);
  }
  return useSyncExternalStore(source.subscribe, source.read, source.read);
}

/** Library counts, one view per request in the same order, live while the calling view is mounted. */
export function useArtifactFacets(client: HostClient | null, requests: readonly { readonly machine: MachineRef | null; readonly filter: ArtifactLibraryFilter }[]): readonly ArtifactFacetsView[] {
  return useHeld(client, client === null ? [] : requests.map(({ machine, filter }) => ({
    key: artifactsScopeKey(machine) + "\u0000" + libraryFilterKey(filter),
    subscribe: (changed) => client.holdArtifactFacets(machine, filter, changed),
    read: () => client.artifactFacets(machine, filter),
  })));
}

/** Windows on several machines' artifacts, one view per request in the same order; client.loadMoreArtifacts reads on. */
export function useArtifactWindows(client: HostClient | null, requests: readonly { readonly machine: MachineRef | null; readonly source: ArtifactPageSource }[]): readonly ArtifactWindowView[] {
  return useHeld(client, client === null ? [] : requests.map(({ machine, source }) => ({
    key: artifactsScopeKey(machine) + "\u0000" + source.key,
    subscribe: (changed) => client.holdArtifactWindow(machine, source, changed),
    read: () => client.artifactWindow(machine, source),
  })));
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
