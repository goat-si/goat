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
  /** Where its loaded range ends while it has more: a loaded artifact may have moved past it. */
  readonly end: ArtifactRecord | null;
}

export interface MergedLibrary {
  readonly rows: readonly LibraryRow[];
  /** The machines to read on from before anything further can be shown in order. */
  readonly next: readonly (MachineRef | null)[];
}

/**
 * One list in order. A machine with more pages may still hold artifacts right after the end of its loaded range, so
 * nothing that sorts after the earliest such end is shown yet.
 */
export function mergeLibrary(parts: readonly LibraryPart[], compare: (a: ArtifactRecord, b: ArtifactRecord) => number): MergedLibrary {
  const order = (a: LibraryRow, b: LibraryRow) => compare(a.artifact, b.artifact) || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0);
  const rows = parts.flatMap(({ machine, artifacts }) => artifacts.map((artifact): LibraryRow => ({ key: rowKey(machine, artifact.artifactId), machine, artifact })));
  if (parts.length > 1) rows.sort(order);
  const open = parts.filter((part) => part.hasMore);
  let end: LibraryRow | null = null;
  const ends = open.map((part) => {
    const row = part.end ? { key: rowKey(part.machine, part.end.artifactId), machine: part.machine, artifact: part.end } : null;
    if (row && (end === null || order(row, end) < 0)) end = row;
    return { machine: part.machine, row };
  });
  if (end === null) return { rows, next: open.map((part) => part.machine) };
  const limit: LibraryRow = end;
  return {
    rows: rows.filter((row) => order(row, limit) <= 0),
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

type ProjectTitle = (machine: MachineRef | null, projectId: string) => string | null;
type CountedPart = { readonly machine: MachineRef | null; readonly facets: ArtifactFacetsValue };

/**
 * The projects of the machines, by key, each with its id on every machine that has it. The parts are counts without a
 * filter, archived artifacts included: under a filter one of two projects with the same title may be missing, and the other would take its key.
 */
export function libraryProjects(parts: readonly CountedPart[], projectTitle: ProjectTitle): ReadonlyMap<string, LibraryProject> {
  const projects = new Map<string, { key: string; title: string; ids: Record<string, string> }>();
  for (const { machine, facets } of parts) {
    const taken = new Set<string>();
    // By id, so a key stays the same project whichever has more artifacts.
    for (const value of [...new Set(facets.byProject.map((one) => one.value))].sort()) {
      // A project the page cannot name is no choice a person could make.
      const title = projectTitle(machine, value);
      if (title === null) continue;
      // Two projects of one machine with the same title stay apart.
      const key = taken.has(title) ? title + "\u0000" + value : title;
      taken.add(title);
      const project = projects.get(key) ?? { key, title, ids: {} };
      project.ids[machineKey(machine)] = value;
      projects.set(key, project);
    }
  }
  return projects;
}

/** The projects that counts under a filter have and the unfiltered ones do not: those outside a machine's largest. */
export function otherProjects(parts: readonly CountedPart[], known: readonly LibraryProject[], projectTitle: ProjectTitle): readonly LibraryProject[] {
  return parts.flatMap(({ machine, facets }) => {
    const key = machineKey(machine);
    return facets.byProject.flatMap(({ value }) => {
      const title = known.some((one) => one.ids[key] === value) ? null : projectTitle(machine, value);
      return title === null ? [] : [{ key: title + "\u0000" + key + "\u0000" + value, title, ids: { [key]: value } }];
    });
  });
}

/** Whether both name one project of some machine. Keys can differ: they depend on the other projects known then. */
export function sameProject(a: LibraryProject, b: LibraryProject): boolean {
  return Object.entries(a.ids).some(([key, id]) => b.ids[key] === id);
}

/** The chosen project with its id on every machine: one chosen before a machine had counted names only some. */
export function wholeProject(chosen: LibraryProject, projects: Iterable<LibraryProject>): LibraryProject {
  for (const project of projects) if (sameProject(chosen, project)) return { ...chosen, ids: { ...project.ids, ...chosen.ids } };
  return chosen;
}

/** The counts of every machine as one. */
export function mergeCounts(
  parts: readonly CountedPart[],
  choice: LibraryChoice,
  known: Iterable<LibraryProject>,
): LibraryCounts {
  let total = 0;
  const sums = { view: new Map<string, number>(), kind: new Map<string, number>(), purpose: new Map<string, number>() };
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
  }
  const projects: (LibraryProject & { readonly count: number })[] = [];
  for (const project of known) {
    let count = 0;
    for (const { machine, facets } of parts) {
      const key = machineKey(machine);
      if (choice.machine === "" || choice.machine === key) count += facets.byProject.find((one) => one.value === project.ids[key])?.count ?? 0;
    }
    if (count > 0) projects.push({ ...project, count });
  }
  const list = (sum: Map<string, number>) => largestFirst([...sum].map(([value, count]) => ({ value, count })), (one) => one.value);
  return { total, byView: sums.view, byKind: list(sums.kind), byPurpose: list(sums.purpose), projects: largestFirst(projects, (one) => one.title), byMachine };
}
