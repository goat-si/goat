// The artifact library as the page shows it: every machine's pages and counts for one choice, as one list. A machine
// without the library is listed as before (its newest 2,000) and browsed here by the same rules.
import type { MachineRef } from "@goat2/contracts-rs";
import { artifactsScopeKey, browseArtifacts, libraryOrder, librarySource, servesArtifactLibrary, type ArtifactLibraryFilter, type ArtifactsFeed } from "../../host/artifacts.ts";
import type { HostClient } from "../../host/client.ts";
import { useArtifactFacets, useArtifactScopes, useArtifactWindows } from "../useArtifacts.ts";
import { libraryProjects, otherProjects, machineCountFilter, machineFilter, machineKey, mergeCounts, mergeLibrary, type LibraryChoice, type LibraryCounts, type LibraryPart, type LibraryRow, wholeProject } from "./libraryModel.ts";

/** Artifacts of one page: fewer from other machines, of which there may be many. */
const PAGE = 40;
const REMOTE_PAGE = 20;
const NO_FILTER: ArtifactLibraryFilter = {};
const ARCHIVED: ArtifactLibraryFilter = { view: "archived" };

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
  /** Machines too old to search contents, while that is asked. */
  readonly unsearched: readonly (MachineRef | null)[];
  /** Machines whose content index still misses older artifacts, while contents are searched. */
  readonly indexing: readonly (MachineRef | null)[];
  readonly loadMore: () => void;
  readonly retry: () => void;
  /** Reads the machines that were still indexing again. */
  readonly searchAgain: () => void;
}

export function useArtifactLibrary(
  client: HostClient,
  feed: ArtifactsFeed,
  machines: readonly (MachineRef | null)[],
  chosen: LibraryChoice,
  projectTitle: (machine: MachineRef | null, projectId: string) => string | null,
): ArtifactLibrary {
  const served = machines.filter((machine) => servesArtifactLibrary(feed, machine));
  const limited = machines.filter((machine) => !served.includes(machine));
  const lists = useArtifactScopes(client, limited).scopes;
  // Which projects there are does not depend on the filters.
  const all = useArtifactFacets(client, served.map((machine) => ({ machine, filter: NO_FILTER })));
  const archiving = served.filter((_, i) => all[i]?.facets?.byView.some((one) => one.value === "archived" && one.count > 0));
  const archived = useArtifactFacets(client, archiving.map((machine) => ({ machine, filter: ARCHIVED })));
  const unfiltered = [
    ...served.flatMap((machine, i) => {
      const facets = all[i]?.facets;
      const put = archived[archiving.indexOf(machine)];
      return facets && put?.status !== "loading" ? [{ machine, facets: { ...facets, byProject: [...facets.byProject, ...put?.facets?.byProject ?? []] } }] : [];
    }),
    ...limited.flatMap((machine) => { const list = lists[artifactsScopeKey(machine)]; return list ? [{ machine, facets: browseArtifacts(list.artifacts, NO_FILTER, "updated").facets }] : []; }),
  ];
  const projects = [...libraryProjects(unfiltered, projectTitle).values()];
  const choice: LibraryChoice = { ...chosen, project: chosen.project && wholeProject(chosen.project, projects) };
  const facets = useArtifactFacets(client, served.map((machine) => ({ machine, filter: machineCountFilter(choice, machine) })));
  const asked = served.flatMap((machine) => {
    const filter = machineFilter(choice, machine);
    return filter === null ? [] : [{ machine, source: librarySource(filter, choice.sort, machine === null ? PAGE : REMOTE_PAGE) }];
  });
  const windows = useArtifactWindows(client, asked);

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
    if (!view) return;
    heard(view.status, machine, view.reading ? null : view.message);
    if (view.reading && view.status !== "loading") waiting += 1;
    parts.push({ machine, artifacts: view.artifacts, hasMore: view.hasMore && view.message === null, end: view.end });
  });
  served.forEach((machine, i) => {
    const counts = facets[i]?.facets;
    if (counts) counted.push({ machine, facets: counts });
  });
  const searchesContent = choice.in === "content" && choice.query !== "";
  const shows = (machine: MachineRef | null) => machineFilter(choice, machine) !== null;
  for (const machine of limited) {
    // Its list has titles only: title matches would pass for content matches.
    if (searchesContent) { if (shows(machine)) answered += 1; continue; }
    const list = lists[artifactsScopeKey(machine)];
    const filter = machineFilter(choice, machine);
    if (filter !== null) heard(list?.status ?? "loading", machine, list?.message ?? null);
    if (!list) continue;
    if (filter !== null) parts.push({ machine, artifacts: browseArtifacts(list.artifacts, filter, choice.sort).artifacts, hasMore: false, end: null });
    if (list.status === "ready") counted.push({ machine, facets: browseArtifacts(list.artifacts, machineCountFilter(choice, machine), choice.sort).facets });
  }
  const others = otherProjects(counted.filter(({ machine }) => unfiltered.some((one) => one.machine === machine)), projects, projectTitle);
  const { rows, next } = mergeLibrary(parts, libraryOrder(choice.view, choice.sort));
  const sourceOf = new Map(asked.map(({ machine, source }) => [machineKey(machine), source]));
  const readOn = (from: readonly (MachineRef | null)[]) => {
    for (const machine of from) {
      const source = sourceOf.get(machineKey(machine));
      if (source) client.loadMoreArtifacts(machine, source);
      else client.retryArtifacts(machine);
    }
  };
  return {
    rows,
    counts: counted.length === 0 ? null : mergeCounts(counted, choice, [...projects, ...others]),
    loading: answered === 0 && waiting > 0,
    reading: waiting > 0,
    hasMore: next.length > 0,
    trouble,
    limited: searchesContent ? [] : limited.filter(shows),
    unsearched: searchesContent ? limited.filter(shows) : [],
    indexing: counted.filter(({ machine, facets: counts }) => counts.indexing === true && shows(machine)).map(({ machine }) => machine),
    loadMore: () => readOn(next),
    retry: () => readOn(trouble.map((one) => one.machine)),
    searchAgain: () => { for (const { machine, facets: counts } of counted) if (counts.indexing === true) client.retryArtifacts(machine); },
  };
}
