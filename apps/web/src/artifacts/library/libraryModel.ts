// The Artifacts page over several machines: one ordered list out of each machine's pages, one set of counts, and which
// request each machine gets for what the person chose. No React here.
import type { ArtifactFacetCount, ArtifactFacetsValue, ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { ArtifactLibraryFilter, ArtifactLibrarySearchIn, ArtifactLibrarySort, ArtifactLibraryView } from "../../host/artifacts.ts";

/** A project as the page names it: the same title on several machines is one choice. */
export interface LibraryProject {
  readonly key: string;
  readonly title: string;
  /** Its id on each machine that has it, by machineKey. */
  readonly ids: Readonly<Record<string, string>>;
}

export interface LibraryChoice {
  readonly view: ArtifactLibraryView;
  readonly query: string;
  /** Where the query looks: titles, or the text of the latest versions. */
  readonly in: ArtifactLibrarySearchIn;
  readonly kind: string;
  readonly purpose: string;
  readonly project: LibraryProject | null;
  /** machineKey of the only machine to show; empty for all. */
  readonly machine: string;
  readonly sort: ArtifactLibrarySort;
}

export interface LibraryRow {
  readonly key: string;
  readonly machine: MachineRef | null;
  readonly artifact: ArtifactRecord;
}

export function machineKey(machine: MachineRef | null): string {
  return machine?.nodeId ?? "local";
}

export function rowKey(machine: MachineRef | null, artifactId: string): string {
  return machineKey(machine) + "\u0000" + artifactId;
}

/** What the machine is asked for; null when the choice leaves it out. */
export function machineFilter(choice: LibraryChoice, machine: MachineRef | null): ArtifactLibraryFilter | null {
  const key = machineKey(machine);
  if (choice.machine !== "" && choice.machine !== key) return null;
  const projectId = choice.project?.ids[key];
  if (choice.project !== null && projectId === undefined) return null;
  return { view: choice.view, query: choice.query, in: choice.in, kind: choice.kind, purpose: choice.purpose, ...(projectId !== undefined ? { projectId } : {}) };
}

/** The filter the machine's counts are read with: a machine the choice leaves out still counts its projects. */
export function machineCountFilter(choice: LibraryChoice, machine: MachineRef | null): ArtifactLibraryFilter {
  return machineFilter({ ...choice, machine: "" }, machine) ?? { view: choice.view, query: choice.query, in: choice.in, kind: choice.kind, purpose: choice.purpose };
}

export interface LibraryPart {
  readonly machine: MachineRef | null;
  /** In the list's order. */
  readonly artifacts: readonly ArtifactRecord[];
  readonly hasMore: boolean;
}

export interface MergedLibrary {
  readonly rows: readonly LibraryRow[];
  /** The machines to read on from before anything further can be shown in order. */
  readonly next: readonly (MachineRef | null)[];
}

/**
 * One list in order. A machine with more pages may still hold artifacts right after its last loaded one, so nothing that
 * sorts after the earliest such end is shown yet.
 */
export function mergeLibrary(parts: readonly LibraryPart[], compare: (a: ArtifactRecord, b: ArtifactRecord) => number): MergedLibrary {
  const order = (a: LibraryRow, b: LibraryRow) => compare(a.artifact, b.artifact) || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0);
  const rows = parts.flatMap(({ machine, artifacts }) => artifacts.map((artifact): LibraryRow => ({ key: rowKey(machine, artifact.artifactId), machine, artifact })));
  if (parts.length > 1) rows.sort(order);
  const open = parts.filter((part) => part.hasMore);
  let end: LibraryRow | null = null;
  const ends = open.map((part) => {
    const last = part.artifacts.at(-1);
    const row = last ? { key: rowKey(part.machine, last.artifactId), machine: part.machine, artifact: last } : null;
    if (row && (end === null || order(row, end) < 0)) end = row;
    return { machine: part.machine, row };
  });
  if (end === null) return { rows, next: open.map((part) => part.machine) };
  const limit: LibraryRow = end;
  return {
    rows: parts.length > 1 ? rows.filter((row) => order(row, limit) <= 0) : rows,
    next: ends.filter(({ row }) => row === null || order(row, limit) <= 0).map(({ machine }) => machine),
  };
}

export interface LibraryCounts {
  readonly total: number;
  readonly byView: ReadonlyMap<string, number>;
  readonly byKind: readonly ArtifactFacetCount[];
  readonly byPurpose: readonly ArtifactFacetCount[];
  readonly projects: readonly (LibraryProject & { readonly count: number })[];
  /** By machineKey, for the machines that answered. */
  readonly byMachine: ReadonlyMap<string, number>;
}

function largestFirst<T extends { readonly count: number }>(items: Iterable<T>, name: (item: T) => string): T[] {
  return [...items].sort((a, b) => b.count - a.count || name(a).localeCompare(name(b)));
}

/** The counts of every machine as one. */
export function mergeCounts(
  parts: readonly { readonly machine: MachineRef | null; readonly facets: ArtifactFacetsValue }[],
  choice: LibraryChoice,
  projectTitle: (machine: MachineRef | null, projectId: string) => string | null,
): LibraryCounts {
  let total = 0;
  const sums = { view: new Map<string, number>(), kind: new Map<string, number>(), purpose: new Map<string, number>() };
  const projects = new Map<string, { key: string; title: string; ids: Record<string, string>; count: number }>();
  const byMachine = new Map<string, number>();
  const add = (into: Map<string, number>, counts: readonly ArtifactFacetCount[]) => { for (const { value, count } of counts) into.set(value, (into.get(value) ?? 0) + count); };
  for (const { machine, facets } of parts) {
    const key = machineKey(machine);
    const inProject = choice.project === null || choice.project.ids[key] !== undefined;
    byMachine.set(key, inProject ? facets.total : 0);
    const chosen = choice.machine === "" || choice.machine === key;
    if (chosen && inProject) {
      total += facets.total;
      add(sums.view, facets.byView);
      add(sums.kind, facets.byKind);
      add(sums.purpose, facets.byPurpose);
    }
    if (!chosen) continue;
    for (const { value, count } of facets.byProject) {
      // A project the page cannot name is no choice a person could make.
      const title = projectTitle(machine, value);
      if (title === null) continue;
      // Two projects of one machine with the same title stay apart.
      const taken = (one: string) => projects.get(one)?.ids[key] !== undefined;
      const projectKey = taken(title) ? title + "\u0000" + value : title;
      const project = projects.get(projectKey) ?? { key: projectKey, title, ids: {}, count: 0 };
      project.ids[key] = value;
      project.count += count;
      projects.set(projectKey, project);
    }
  }
  const list = (sum: Map<string, number>) => largestFirst([...sum].map(([value, count]) => ({ value, count })), (one) => one.value);
  return { total, byView: sums.view, byKind: list(sums.kind), byPurpose: list(sums.purpose), projects: largestFirst(projects.values(), (one) => one.title), byMachine };
}
