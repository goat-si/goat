// The artifact library as the page shows it: every machine's pages and counts for one choice, as one list. A machine
// without the library is listed as before (its newest 2,000) and browsed here by the same rules.
import type { MachineRef } from "@goat2/contracts-rs";
import { artifactsScopeKey, browseArtifacts, isArtifactLibraryOutdated, libraryOrder, librarySource, servesArtifactLibrary, type ArtifactsFeed } from "../../host/artifacts.ts";
import type { HostClient } from "../../host/client.ts";
import { useArtifactFacets, useArtifactScopes, useArtifactWindows } from "../useArtifacts.ts";
import { machineCountFilter, machineFilter, machineKey, mergeCounts, mergeLibrary, type LibraryChoice, type LibraryCounts, type LibraryPart, type LibraryRow } from "./libraryModel.ts";

/** Artifacts of the first page: fewer from each machine when many are asked at once. */
const FEW_MACHINES = 4;
const PAGE = 40;
const SMALL_PAGE = 12;

export interface LibraryTrouble {
  readonly machine: MachineRef | null;
  readonly message: string | null;
}

export interface ArtifactLibrary {
  readonly rows: readonly LibraryRow[];
  /** Null until a machine has counted. */
  readonly counts: LibraryCounts | null;
  /** No machine has answered yet. */
  readonly loading: boolean;
  /** Something is on its way: a machine's first page or the next one. */
  readonly reading: boolean;
  /** More follow the rows. */
  readonly hasMore: boolean;
  /** Machines whose artifacts are missing from the rows, or stop early. */
  readonly trouble: readonly LibraryTrouble[];
  /** Machines too old for the library: only their newest 2,000 can be browsed. */
  readonly limited: readonly (MachineRef | null)[];
  readonly loadMore: () => void;
  readonly retry: () => void;
}

export function useArtifactLibrary(
  client: HostClient,
  feed: ArtifactsFeed,
  machines: readonly (MachineRef | null)[],
  choice: LibraryChoice,
  projectTitle: (machine: MachineRef | null, projectId: string) => string | null,
): ArtifactLibrary {
  const served = machines.filter((machine) => servesArtifactLibrary(feed, machine));
  const facets = useArtifactFacets(client, served.map((machine) => ({ machine, filter: machineCountFilter(choice, machine) })));
  const limit = served.length > FEW_MACHINES ? SMALL_PAGE : PAGE;
  const asked = served.flatMap((machine) => {
    const filter = machineFilter(choice, machine);
    return filter === null ? [] : [{ machine, source: librarySource(filter, choice.sort, limit) }];
  });
  const windows = useArtifactWindows(client, asked);

  const outdated = new Set<string>();
  served.forEach((machine, i) => { if (facets[i] && isArtifactLibraryOutdated(facets[i])) outdated.add(machineKey(machine)); });
  asked.forEach(({ machine }, i) => { if (windows[i] && isArtifactLibraryOutdated(windows[i])) outdated.add(machineKey(machine)); });
  const limited = machines.filter((machine) => outdated.has(machineKey(machine)) || !served.includes(machine));
  const lists = useArtifactScopes(client, limited).scopes;

  const parts: LibraryPart[] = [];
  const counted: Parameters<typeof mergeCounts>[0][number][] = [];
  const trouble: LibraryTrouble[] = [];
  let waiting = 0;
  let answered = 0;
  const heard = (status: "loading" | "ready" | "unavailable", machine: MachineRef | null, message: string | null) => {
    if (status === "loading") waiting += 1;
    else answered += 1;
    if (message !== null || status === "unavailable") trouble.push({ machine, message });
  };
  asked.forEach(({ machine }, i) => {
    const view = windows[i];
    if (!view || outdated.has(machineKey(machine))) return;
    heard(view.status, machine, view.reading ? null : view.message);
    if (view.reading && view.status !== "loading") waiting += 1;
    parts.push({ machine, artifacts: view.artifacts, hasMore: view.hasMore && view.message === null });
  });
  served.forEach((machine, i) => {
    const counts = facets[i]?.facets;
    if (counts && !outdated.has(machineKey(machine))) counted.push({ machine, facets: counts });
  });
  for (const machine of limited) {
    const list = lists[artifactsScopeKey(machine)];
    const filter = machineFilter(choice, machine);
    if (filter !== null) heard(list?.status ?? "loading", machine, list?.message ?? null);
    if (!list) continue;
    if (filter !== null) parts.push({ machine, artifacts: browseArtifacts(list.artifacts, filter, choice.sort).artifacts, hasMore: false });
    if (list.status === "ready") counted.push({ machine, facets: browseArtifacts(list.artifacts, machineCountFilter(choice, machine), choice.sort).facets });
  }
  const { rows, next } = mergeLibrary(parts, libraryOrder(choice.view, choice.sort));
  const sourceOf = new Map(asked.map(({ machine, source }) => [machineKey(machine), source]));
  const readOn = (from: readonly (MachineRef | null)[]) => {
    for (const machine of from) {
      const source = sourceOf.get(machineKey(machine));
      if (source && !outdated.has(machineKey(machine))) client.loadMoreArtifacts(machine, source);
      else client.retryArtifacts(machine);
    }
  };
  return {
    rows,
    counts: counted.length === 0 ? null : mergeCounts(counted, choice, projectTitle),
    loading: answered === 0 && waiting > 0,
    reading: waiting > 0,
    hasMore: next.length > 0,
    trouble,
    limited: limited.filter((machine) => machineFilter(choice, machine) !== null),
    loadMore: () => readOn(next),
    retry: () => readOn(trouble.map((one) => one.machine)),
  };
}
