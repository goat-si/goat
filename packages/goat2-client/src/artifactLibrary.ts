// The artifact library (docs/design/artifacts-library.md): what a view of it asks for, and the host's rules for which
// artifacts belong to it and in which order. A window (artifactWindow.ts) reads its pages with artifact_query; the live
// changes between pages follow the same rules here. For a machine without the library, browseArtifacts applies them to
// the artifacts artifact_list gave.
import type { ArtifactFacetCount, ArtifactFacetsValue, ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { ArtifactPage, ArtifactPageSource } from "./artifactWindow.ts";
import type { CommandResult } from "./wire.ts";

export type ArtifactLibraryView = "all" | "opened" | "starred" | "archived";
export type ArtifactLibrarySort = "updated" | "created" | "title";
export type ArtifactLibrarySearchIn = "title" | "content";
export const ARTIFACT_LIBRARY_VIEWS: readonly ArtifactLibraryView[] = ["all", "opened", "starred", "archived"];

export interface ArtifactLibraryFilter {
  readonly view?: ArtifactLibraryView;
  /** Every word must occur in the title, in any order; with in: "content", start a word of the latest version's text. */
  readonly query?: string;
  readonly in?: ArtifactLibrarySearchIn;
  readonly kind?: string;
  readonly purpose?: string;
  readonly projectId?: string;
  readonly threadId?: string;
}

/** The filter as artifact_query and artifact_facets take it: what is not set is left out. */
type FilterFields = ArtifactLibraryFilter;

export interface ArtifactQueryRequest extends FilterFields {
  readonly type: "artifact_query";
  readonly sort: ArtifactLibrarySort;
  readonly limit: number;
  readonly cursor?: string;
  readonly machine?: MachineRef;
}

export interface ArtifactFacetsRequest extends FilterFields {
  readonly type: "artifact_facets";
  readonly machine?: MachineRef;
}

/** Artifacts one page of the library asks for. */
export const ARTIFACT_LIBRARY_PAGE = 40;
/** The longest search the host takes, in characters. */
export const ARTIFACT_LIBRARY_MAX_QUERY = 200;

export function libraryFilterFields(filter: ArtifactLibraryFilter): FilterFields {
  const query = [...(filter.query ?? "").trim()].slice(0, ARTIFACT_LIBRARY_MAX_QUERY).join("");
  return {
    ...(filter.view && filter.view !== "all" ? { view: filter.view } : {}),
    ...(query ? { query, ...(filter.in === "content" ? { in: filter.in } : {}) } : {}),
    ...(filter.kind ? { kind: filter.kind } : {}),
    ...(filter.purpose ? { purpose: filter.purpose } : {}),
    ...(filter.projectId ? { projectId: filter.projectId } : {}),
    ...(filter.threadId ? { threadId: filter.threadId } : {}),
  };
}

/** The same text for filters that ask for the same artifacts. */
export function libraryFilterKey(filter: ArtifactLibraryFilter): string {
  const { view, query, in: within, kind, purpose, projectId, threadId } = libraryFilterFields(filter);
  return JSON.stringify([view ?? "all", searchWords(query), within ?? "title", kind ?? null, purpose ?? null, projectId ?? null, threadId ?? null]);
}

/** The form titles are searched and sorted in: NFKC, lower case, NFKC again, as the host stores it. */
function titleKey(title: string): string {
  return title.normalize("NFKC").toLowerCase().normalize("NFKC");
}

const titleKeys = new WeakMap<ArtifactRecord, string>();
function titleKeyOf(artifact: ArtifactRecord): string {
  let key = titleKeys.get(artifact);
  if (key === undefined) titleKeys.set(artifact, (key = titleKey(artifact.title)));
  return key;
}

function searchWords(query: string | undefined): readonly string[] {
  return [...new Set(titleKey(query ?? "").split(/\s+/u).filter((word) => word !== ""))].sort();
}

/** The host compares UTF-8 bytes, which is the order of code points; JavaScript compares UTF-16 units. */
function byCodePoint(a: string, b: string): number {
  if (a === b) return 0;
  const left = a[Symbol.iterator]();
  const right = b[Symbol.iterator]();
  for (;;) {
    const x = left.next();
    const y = right.next();
    if (x.done || y.done) return x.done ? (y.done ? 0 : -1) : 1;
    if (x.value !== y.value) return (x.value.codePointAt(0) ?? 0) - (y.value.codePointAt(0) ?? 0);
  }
}

function inView(view: ArtifactLibraryView, artifact: ArtifactRecord): boolean {
  const archived = artifact.archivedAtMs !== undefined;
  if (view === "archived") return archived;
  if (archived) return false;
  return view === "starred" ? artifact.starred === true : view === "opened" ? artifact.lastOpenedAtMs !== undefined : true;
}

/** The filter apart from its view, kind, purpose and project, which every facet list leaves one of out. */
function sharedMatch(filter: ArtifactLibraryFilter): (artifact: ArtifactRecord) => boolean {
  const { query, threadId } = libraryFilterFields(filter);
  const words = searchWords(query);
  return (artifact) => (threadId === undefined || artifact.threadId === threadId) && words.every((word) => titleKeyOf(artifact).includes(word));
}

export function libraryMatch(filter: ArtifactLibraryFilter): (artifact: ArtifactRecord) => boolean {
  const { view = "all", kind, purpose, projectId } = libraryFilterFields(filter);
  const shared = sharedMatch(filter);
  return (artifact) => inView(view, artifact) && (kind === undefined || artifact.kind === kind) && (purpose === undefined || artifact.purpose === purpose)
    && (projectId === undefined || artifact.projectId === projectId) && shared(artifact);
}

/** When the view last had news of the artifact: opened or archived in those views, changed in the others. */
export function libraryTime(view: ArtifactLibraryView, artifact: ArtifactRecord): number {
  return (view === "opened" ? artifact.lastOpenedAtMs : view === "archived" ? artifact.archivedAtMs : undefined) ?? artifact.updatedAtMs;
}

export function libraryOrder(view: ArtifactLibraryView, sort: ArtifactLibrarySort): (a: ArtifactRecord, b: ArtifactRecord) => number {
  if (sort === "title") return (a, b) => byCodePoint(titleKeyOf(a), titleKeyOf(b)) || byCodePoint(a.artifactId, b.artifactId);
  const time = (artifact: ArtifactRecord) => (sort === "created" ? artifact.createdAtMs : libraryTime(view, artifact));
  return (a, b) => time(b) - time(a) || byCodePoint(b.artifactId, a.artifactId);
}

function queryPage(result: CommandResult): ArtifactPage {
  const value = result.value as { readonly artifactQuery?: { readonly items?: readonly ArtifactRecord[]; readonly nextCursor?: string } } | undefined;
  return { artifacts: value?.artifactQuery?.items ?? [], nextCursor: value?.artifactQuery?.nextCursor || null };
}

/** The pages of one view of the library, for useWindow. */
export function librarySource(filter: ArtifactLibraryFilter, sort: ArtifactLibrarySort = "updated", limit: number = ARTIFACT_LIBRARY_PAGE): ArtifactPageSource {
  const fields = libraryFilterFields(filter);
  const matches = libraryMatch(filter);
  // Only the host has the texts: what it listed stays while the rest of the filter fits, and nothing else is added.
  const listedMatches = fields.in === "content" ? libraryMatch({ ...filter, query: "" }) : null;
  return {
    key: "library:" + sort + ":" + String(limit) + ":" + libraryFilterKey(filter),
    request: (machine, cursor): ArtifactQueryRequest => ({ type: "artifact_query", ...fields, sort, limit, ...(cursor !== null ? { cursor } : {}), ...(machine ? { machine } : {}) }),
    page: queryPage,
    matches: (artifact, listed) => (listedMatches ? listed && listedMatches(artifact) : matches(artifact)),
    compare: libraryOrder(fields.view ?? "all", sort),
  };
}

function counted(values: Iterable<string | undefined>): ArtifactFacetCount[] {
  const counts = new Map<string, number>();
  for (const value of values) if (value !== undefined) counts.set(value, (counts.get(value) ?? 0) + 1);
  return [...counts].map(([value, count]) => ({ value, count })).sort((a, b) => b.count - a.count || byCodePoint(a.value, b.value));
}

/** The most projects artifact_facets counts. */
export const ARTIFACT_LIBRARY_PROJECT_FACETS = 50;

/** What the library would answer over these artifacts: all matches in order, and the counts of artifact_facets. */
export function browseArtifacts(artifacts: readonly ArtifactRecord[], filter: ArtifactLibraryFilter, sort: ArtifactLibrarySort): { readonly artifacts: readonly ArtifactRecord[]; readonly facets: ArtifactFacetsValue } {
  const { view = "all" } = libraryFilterFields(filter);
  const shared = artifacts.filter(sharedMatch(filter));
  const without = (left: "view" | "kind" | "purpose" | "projectId") => shared.filter(libraryMatch({ ...filter, query: "", threadId: "", ...(left === "view" ? {} : { [left]: "" }) }));
  const anyView = (one: ArtifactLibraryView) => shared.filter(libraryMatch({ ...filter, query: "", threadId: "", view: one }));
  const shown = without("view").toSorted(libraryOrder(view, sort));
  return {
    artifacts: shown,
    facets: {
      total: shown.length,
      byView: ARTIFACT_LIBRARY_VIEWS.map((one) => ({ value: one, count: anyView(one).length })),
      byKind: counted(without("kind").map((a) => a.kind)),
      byPurpose: counted(without("purpose").map((a) => a.purpose)),
      byProject: counted(without("projectId").map((a) => a.projectId)).slice(0, ARTIFACT_LIBRARY_PROJECT_FACETS),
      revision: 0,
    },
  };
}
