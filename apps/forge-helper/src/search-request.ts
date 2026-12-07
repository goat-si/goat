// Pure `pr.search` request, cursor and answer checks (lane L5, docs/design/forge-cross-repo-search.md).
// No v1 imports: the helper server loads this before any provider. The query builder is adapted from
// T3 Code (https://github.com/pingdotgg/t3code @ 1516df5c74d), MIT License, Copyright (c) 2026 T3 Tools Inc.,
// packages/source-control-github/src/server/GitHubPullRequestApi.ts:1007-1036.
import { createHash } from "node:crypto";
import type { PullRequestListState, PullRequestSearchCursor, PullRequestSearchRelation, PullRequestSummary } from "@goat2/contracts-rs";

import { ForgeError, type ForgeRequestContext } from "./protocol.ts";
import { parseCredential, parsePauses } from "./validation.ts";

export const SEARCH_MAX_REPOSITORIES = 25;
export const SEARCH_MAX_ORGANIZATIONS = 10;
export const SEARCH_MAX_SEEN = 128;
export const SEARCH_REPOSITORY = /^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+$/u;
const SEARCH_ORGANIZATION = /^[A-Za-z0-9][A-Za-z0-9-]{0,38}$/u;
const VIEWER_LOGIN = /^[A-Za-z0-9][A-Za-z0-9-]{0,38}(?:\[bot\])?$/u;
const RELATIONS: ReadonlyArray<PullRequestSearchRelation> = ["all", "involved", "authored", "review-requested", "assigned"];
const STATES: ReadonlyArray<PullRequestListState> = ["all", "open", "closed", "merged"];

export interface PullRequestSearchKey {
  readonly cwd: string;
  readonly host: string;
  readonly scopeId: string;
  readonly relation: PullRequestSearchRelation;
  readonly state: PullRequestListState;
  readonly repositories?: ReadonlyArray<string>;
  readonly organizations?: ReadonlyArray<string>;
  readonly query?: string;
  readonly limit: number;
  readonly cursor?: PullRequestSearchCursor;
}

const lowerSorted = (values: ReadonlyArray<string> | undefined) => [...new Set((values ?? []).map((value) => value.toLowerCase()))].sort();

/** Binds a cursor to its search: scopeId already carries the host and the admitted credential identity. */
export function searchScopeHash(key: Pick<PullRequestSearchKey, "scopeId" | "relation" | "state" | "repositories" | "organizations" | "query">): string {
  return createHash("sha256").update(JSON.stringify([key.scopeId, key.relation, key.state,
    lowerSorted(key.repositories), lowerSorted(key.organizations), key.query?.trim() ?? ""])).digest("hex");
}

/** Quote user text so GitHub cannot read it as qualifiers that widen the search (T3 searchPhrase). */
function searchPhrase(query: string): string {
  return `"${query.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
}

const RELATION_QUALIFIER: Record<Exclude<PullRequestSearchRelation, "all">, string> = {
  involved: "involves", authored: "author", "review-requested": "review-requested", assigned: "assignee",
};

/**
 * Adapted from T3 searchQuery: same state, phrase, cursor and sort qualifiers; the viewer relation widens
 * from author/review-requested to involves/assignee, and org: joins repo:. Repeated repo:/org: qualifiers
 * are a union on GitHub. Values are validated, never quoted into qualifiers, so none can add one.
 */
export function crossRepositorySearchQuery(input: {
  readonly relation: PullRequestSearchRelation;
  readonly state: PullRequestListState;
  readonly viewer: string;
  readonly repositories?: ReadonlyArray<string> | undefined;
  readonly organizations?: ReadonlyArray<string> | undefined;
  readonly query?: string | undefined;
  readonly updatedBefore?: string | undefined;
}): string {
  const repositories = input.repositories ?? [];
  const organizations = input.organizations ?? [];
  if (!repositories.every((repository) => SEARCH_REPOSITORY.test(repository)) ||
      !organizations.every((organization) => SEARCH_ORGANIZATION.test(organization)) ||
      (input.relation !== "all" && !VIEWER_LOGIN.test(input.viewer)) ||
      (input.relation === "all" && repositories.length === 0 && organizations.length === 0)) throw new ForgeError("bad_request");
  const query = input.query?.trim() ?? "";
  return [
    "is:pr",
    ...(input.state === "open" ? ["is:open"] : []),
    ...(input.state === "closed" ? ["is:closed", "is:unmerged"] : []),
    ...(input.state === "merged" ? ["is:merged"] : []),
    ...(input.relation === "all" ? [] : [`${RELATION_QUALIFIER[input.relation]}:${input.viewer}`]),
    ...(query.length === 0 ? [] : [searchPhrase(query)]),
    ...(input.updatedBefore === undefined ? [] : [`updated:<=${input.updatedBefore}`]),
    "sort:updated-desc",
    ...repositories.map((repository) => `repo:${repository}`),
    ...organizations.map((organization) => `org:${organization}`),
  ].join(" ");
}

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const hasOnlyKeys = (value: Record<string, unknown>, keys: ReadonlyArray<string>) => Object.keys(value).every((key) => keys.includes(key));
const RFC3339 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})$/u;
const metadata = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= 512 &&
  value === value.trim() && !/[\u0000-\u001f\u007f]/u.test(value);
const list = (value: unknown, max: number, pattern: RegExp): value is string[] =>
  Array.isArray(value) && value.length >= 1 && value.length <= max && value.every((item) => typeof item === "string" && pattern.test(item));

export function isSearchCursor(value: unknown): value is PullRequestSearchCursor {
  return isObject(value) && hasOnlyKeys(value, ["updatedBefore", "seenAt", "scopeHash"]) &&
    typeof value.updatedBefore === "string" && RFC3339.test(value.updatedBefore) &&
    typeof value.scopeHash === "string" && /^[0-9a-f]{64}$/u.test(value.scopeHash) &&
    Array.isArray(value.seenAt) && value.seenAt.length <= SEARCH_MAX_SEEN && value.seenAt.every((seen) =>
      isObject(seen) && hasOnlyKeys(seen, ["repository", "number"]) && typeof seen.repository === "string" &&
      SEARCH_REPOSITORY.test(seen.repository) && Number.isSafeInteger(seen.number) && (seen.number as number) > 0 && (seen.number as number) <= 0xffff_ffff);
}

/** Closed parse of `pr.search` params (the Rust host sends exactly these). */
export function parsePullRequestSearchRequest(value: unknown): { key: PullRequestSearchKey; context: ForgeRequestContext } {
  if (!isObject(value) || !hasOnlyKeys(value, ["cwd", "host", "scopeId", "relation", "state", "repositories", "organizations", "query", "limit", "cursor", "credential", "pauses"]) ||
      typeof value.cwd !== "string" || value.cwd.length === 0 || !metadata(value.host) || !metadata(value.scopeId) ||
      !RELATIONS.includes(value.relation as PullRequestSearchRelation) || !STATES.includes(value.state as PullRequestListState) ||
      (Object.hasOwn(value, "repositories") && !list(value.repositories, SEARCH_MAX_REPOSITORIES, SEARCH_REPOSITORY)) ||
      (Object.hasOwn(value, "organizations") && !list(value.organizations, SEARCH_MAX_ORGANIZATIONS, SEARCH_ORGANIZATION)) ||
      (Object.hasOwn(value, "query") && (typeof value.query !== "string" || value.query !== value.query.trim() || value.query.length === 0 || value.query.length > 200)) ||
      !Number.isSafeInteger(value.limit) || (value.limit as number) < 1 || (value.limit as number) > 50 ||
      (value.relation === "all" && !Object.hasOwn(value, "repositories") && !Object.hasOwn(value, "organizations")) ||
      (Object.hasOwn(value, "cursor") && !isSearchCursor(value.cursor)) ||
      (Object.hasOwn(value, "pauses") && !Object.hasOwn(value, "credential"))) throw new ForgeError("bad_request");
  if (Object.hasOwn(value, "pauses")) parsePauses(value.pauses);
  const key: PullRequestSearchKey = {
    cwd: value.cwd, host: value.host, scopeId: value.scopeId,
    relation: value.relation as PullRequestSearchRelation, state: value.state as PullRequestListState,
    ...(value.repositories === undefined ? {} : { repositories: value.repositories as string[] }),
    ...(value.organizations === undefined ? {} : { organizations: value.organizations as string[] }),
    ...(value.query === undefined ? {} : { query: value.query as string }),
    limit: value.limit as number,
    ...(value.cursor === undefined ? {} : { cursor: value.cursor as PullRequestSearchCursor }),
  };
  if (key.cursor !== undefined && key.cursor.scopeHash !== searchScopeHash(key)) throw new ForgeError("bad_request");
  if (!Object.hasOwn(value, "credential")) return { key, context: {} };
  const credential = parseCredential(value.credential);
  if (new URL(credential.origin).host !== key.host.toLowerCase()) throw new ForgeError("bad_request");
  return { key, context: { credential } };
}

/** The server's check of an answer before it leaves the helper. */
export function isSearchResultFor(key: PullRequestSearchKey, result: unknown): boolean {
  if (!isObject(result) || !hasOnlyKeys(result, ["scopeId", "host", "query", "items", "truncated", "unresolved", "nextCursor"]) ||
      result.scopeId !== key.scopeId || result.host !== key.host || typeof result.query !== "string" ||
      !Array.isArray(result.items) || result.items.length > key.limit || typeof result.truncated !== "boolean") return false;
  const requested = new Set(lowerSorted(key.repositories));
  if (Object.hasOwn(result, "unresolved") && !(Array.isArray(result.unresolved) &&
      result.unresolved.every((repository) => typeof repository === "string" && requested.has(repository.toLowerCase())))) return false;
  if (Object.hasOwn(result, "nextCursor") && !(isSearchCursor(result.nextCursor) && result.nextCursor.scopeHash === searchScopeHash(key))) return false;
  return result.items.every((item) => isObject(item) && item.host === key.host &&
    typeof item.repository === "string" && SEARCH_REPOSITORY.test(item.repository));
}

// Continuation at the oldest row of this page, keeping every row delivered at that instant
// (T3 listCursorAt semantics with repository-qualified identities).
export function searchCursorAt(key: PullRequestSearchKey, items: ReadonlyArray<PullRequestSummary>): PullRequestSearchCursor {
  let boundary: string | null = null;
  for (const item of items) {
    if (item.updatedAt === null) throw new ForgeError("transport");
    if (boundary === null || item.updatedAt < boundary) boundary = item.updatedAt;
  }
  if (boundary === null) throw new ForgeError("transport");
  const identity = (repository: string, number: number) => `${repository.toLowerCase()}#${number}`;
  const seen = new Map<string, { repository: string; number: number }>();
  if (key.cursor?.updatedBefore === boundary) for (const entry of key.cursor.seenAt) seen.set(identity(entry.repository, entry.number), entry);
  for (const item of items) if (item.updatedAt === boundary) seen.set(identity(item.repository, item.number), { repository: item.repository, number: item.number });
  // More rows at one instant than a cursor can carry: refuse instead of skipping or repeating rows.
  if (seen.size > SEARCH_MAX_SEEN) throw new ForgeError("payload_too_large");
  return { updatedBefore: boundary, seenAt: [...seen.values()], scopeHash: searchScopeHash(key) };
}

