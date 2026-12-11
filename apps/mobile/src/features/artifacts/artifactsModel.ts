import * as Effect from "effect/Effect";

import type { AppSymbolName } from "../../components/ui/AppSymbol";

export type ArtifactKind = "html" | "markdown" | "svg" | "mermaid" | "chart_json" | "code" | (string & {});

export interface ArtifactRecord {
  readonly artifactId: string;
  readonly title: string;
  readonly kind: ArtifactKind;
  readonly latestVersion: number;
  readonly latestVersionId: string;
  readonly updatedAtMs: number;
  readonly createdAtMs: number;
  readonly starred?: boolean;
  readonly versionCount?: number;
  readonly pinnedCount?: number;
}

export interface ArtifactVersionRecord {
  readonly artifactId: string;
  readonly version: number;
  readonly versionId: string;
  readonly contentSha256: string;
  readonly rawBytes: number;
  readonly pinned: boolean;
  readonly change: string;
  readonly createdAtMs: number;
}

export interface ArtifactDetail {
  readonly artifact: ArtifactRecord;
  /** Newest first. */
  readonly versions: ReadonlyArray<ArtifactVersionRecord>;
}

export interface ArtifactText {
  readonly artifact: ArtifactRecord;
  readonly version: ArtifactVersionRecord;
  readonly text: string;
}

export interface ArtifactWrite {
  readonly artifact: ArtifactRecord;
  readonly version: ArtifactVersionRecord;
  readonly replayed: boolean;
}

export interface ArtifactDeleted {
  readonly artifact: ArtifactRecord;
  readonly replayed: boolean;
}

// The pin rule (the host's cap and which control a version offers) is @goat2/client's, shared with the web viewer.
export { ARTIFACT_MAX_PINNED_VERSIONS, artifactPinToggle as pinToggle, type ArtifactPinToggle as PinToggle } from "@goat2/client";

export interface ArtifactListGroups {
  /** Artifacts with a pinned version, as far as this phone has read their versions. */
  readonly pinned: ReadonlyArray<ArtifactRecord>;
  /** Everything else, most recently changed first. */
  readonly recent: ReadonlyArray<ArtifactRecord>;
}

/**
 * Splits the list into Pinned and Recent. The list frame carries no pin state, so an artifact counts
 * as pinned when this phone has read its versions (live or from the cache) and one of them is pinned.
 */
export function groupArtifacts(
  records: ReadonlyArray<ArtifactRecord>,
  pinnedIds: ReadonlySet<string>,
  query: string,
  kind: ArtifactKind | "all" = "all",
): ArtifactListGroups {
  const needle = query.trim().toLowerCase();
  const matching = records
    .filter((r) => needle.length === 0 || r.title.toLowerCase().includes(needle))
    .filter((r) => kind === "all" || r.kind === kind)
    .slice()
    .sort((a, b) => b.updatedAtMs - a.updatedAtMs || a.title.localeCompare(b.title));
  return {
    pinned: matching.filter((r) => (r.pinnedCount ?? 0) > 0 || (r.pinnedCount === undefined && pinnedIds.has(r.artifactId))),
    recent: matching.filter((r) => !((r.pinnedCount ?? 0) > 0 || (r.pinnedCount === undefined && pinnedIds.has(r.artifactId)))),
  };
}

export function hasPinnedVersion(detail: ArtifactDetail): boolean {
  return detail.versions.some((v) => v.pinned);
}

/** The version a viewer opens: the asked one when it still exists, else the newest. */
export function selectVersion(
  versions: ReadonlyArray<ArtifactVersionRecord>,
  wanted: number | null,
): ArtifactVersionRecord | null {
  if (wanted !== null) {
    const hit = versions.find((v) => v.version === wanted);
    if (hit) return hit;
  }
  return versions.reduce<ArtifactVersionRecord | null>(
    (best, v) => (best === null || v.version > best.version ? v : best),
    null,
  );
}

/** Where shown text came from. Cached text is never presented as live. */
export type ArtifactSource =
  | { readonly kind: "live" }
  | { readonly kind: "cached"; readonly savedAtMs: number }
  | { readonly kind: "unavailable" };

export function artifactSource(
  connected: boolean,
  liveLoaded: boolean,
  cached: { readonly savedAtMs: number } | null,
): ArtifactSource {
  if (connected && liveLoaded) return { kind: "live" };
  if (cached !== null) return { kind: "cached", savedAtMs: cached.savedAtMs };
  return { kind: "unavailable" };
}

/** How the viewer shows a kind: a sandboxed web view, a native chart, markdown text or source text. */
export type ArtifactViewer = "sandboxed_html" | "chart" | "markdown" | "source";

export function viewerFor(kind: ArtifactKind): ArtifactViewer {
  switch (kind) {
    case "html":
    case "svg":
      return "sandboxed_html";
    case "chart_json":
      return "chart";
    case "markdown":
      return "markdown";
    default:
      // mermaid and code show their source: the sandbox has no network, so no diagram runtime.
      return "source";
  }
}

/** The document the sandbox renders: an SVG is wrapped in a page, HTML runs as written. */
export function sandboxDocument(kind: ArtifactKind, text: string): string {
  if (kind === "svg") {
    return '<!doctype html><html><body style="margin:0;display:flex;justify-content:center">' + text + "</body></html>";
  }
  return text;
}

export function artifactSymbol(kind: ArtifactKind): AppSymbolName {
  switch (kind) {
    case "html":
      return "globe";
    case "markdown":
      return "doc.text";
    case "svg":
      return "photo";
    case "mermaid":
      return "flowchart";
    case "chart_json":
      return "chart.bar.xaxis";
    default:
      return "chevron.left.forwardslash.chevron.right";
  }
}

const sourceExtensions = new Set(["ts", "tsx", "js", "py", "rs", "go", "json", "swift", "kt", "sh", "md", "css", "html", "yaml", "sql"]);

export function artifactLanguage(kind: ArtifactKind, title: string): string {
  const extension = title.match(/\.([^.\/\\]+)$/)?.[1]?.toLowerCase();
  return kind === "code" && extension && sourceExtensions.has(extension) ? extension : kind;
}

export function artifactLineNumbers(text: string): string {
  return text.split("\n").map((_, index) => String(index + 1)).join("\n");
}


/** The host's largest list page (goat2-host-store LIST_MAX_LIMIT). */
export const ARTIFACT_LIST_PAGE = 100;
/** Most artifacts one host keeps (goat2-contracts ARTIFACT_MAX_ARTIFACTS), so the most pages read. */
export const ARTIFACT_LIST_MAX_PAGES = 20;

export interface ArtifactListPage {
  readonly artifacts: ReadonlyArray<ArtifactRecord>;
  readonly nextCursor: string | null;
}

/** One list page, or null when the host answered something that is not a list page. */
export function asListPage(value: unknown): ArtifactListPage | null {
  const page = value as { readonly artifacts?: unknown; readonly nextCursor?: unknown } | null;
  if (page === null || typeof page !== "object" || !Array.isArray(page.artifacts)) return null;
  return {
    artifacts: page.artifacts as ReadonlyArray<ArtifactRecord>,
    nextCursor: typeof page?.nextCursor === "string" && page.nextCursor.length > 0 ? page.nextCursor : null,
  };
}

/** Every listed artifact, and whether the read reached the host's last page (false when it stopped at the page cap). */
export interface ArtifactListRead {
  readonly records: ReadonlyArray<ArtifactRecord>;
  readonly complete: boolean;
}

/**
 * Reads every list page (at most [ARTIFACT_LIST_MAX_PAGES]) through `fetchPage`. The host pages by creation time and
 * id, so a read that reaches the last page holds every artifact that existed throughout it.
 */
export function readAllArtifactPages<E, R>(
  fetchPage: (cursor: string | null) => Effect.Effect<unknown, E, R>,
): Effect.Effect<ArtifactListRead, E | ArtifactsLocalError, R> {
  return Effect.gen(function* () {
    const records: ArtifactRecord[] = [];
    let cursor: string | null = null;
    for (let page = 0; page < ARTIFACT_LIST_MAX_PAGES; page++) {
      const read = asListPage(yield* fetchPage(cursor));
      // A malformed answer is an error, never an empty live list that would also be cached.
      if (read === null) return yield* Effect.fail(new ArtifactsLocalError("bad_answer"));
      records.push(...read.artifacts);
      cursor = read.nextCursor;
      if (cursor === null) break;
    }
    return { records, complete: cursor === null };
  });
}

export type ArtifactsLocalErrorCode = "not_connected" | "unavailable" | "bad_answer";

export class ArtifactsLocalError extends Error {
  readonly code: ArtifactsLocalErrorCode;

  constructor(code: ArtifactsLocalErrorCode) {
    super(code);
    this.name = "ArtifactsLocalError";
    this.code = code;
  }
}
