// Cross-repository pull request search for GitHub (lane L5, docs/design/forge-cross-repo-search.md).
//
// Portions adapted from T3 Code (https://github.com/pingdotgg/t3code @ 1516df5c74d), MIT License,
// Copyright (c) 2026 T3 Tools Inc.: the search query builder and its cursor
// (packages/source-control-github/src/server/GitHubPullRequestApi.ts:1007-1036, 2134-2185), the search
// coverage probe (GitHubPullRequestProvider.ts:246-336) and the failure classification
// (GitHubPullRequestProvider.ts gitHubProviderFailure). GOAT 1 carries the same code at 25cd07b7.
import * as Effect from "effect/Effect";
import { GraphQLClient, GraphQLGroup } from "effect/graphql";
import type { PullRequestSearchResult, PullRequestSummary } from "@goat2/contracts-rs";

import * as SourceControlRateLimit from "../../v1/packages/source-control-core/src/server/SourceControlRateLimit.ts";
import * as GitHubGraphQlClient from "../../v1/packages/source-control-github/src/server/gitHubGraphQlClient.ts";
import { collectGitHubPages } from "../../v1/packages/source-control-github/src/server/gitHubPullRequestPageCollector.ts";
import {
  LenientPullRequestSearch, PULL_REQUEST_SEARCH_MAX_ROWS, pageRows, toPullRequestRows, type GitHubPullRequestListItem,
} from "../../v1/packages/source-control-github/src/server/gitHubPullRequestJson.ts";
import { normalizeDestination } from "../host/index.ts";
import { ForgeError, type CredentialSnapshot, type PullRequestKey } from "../protocol.ts";
import { SEARCH_REPOSITORY, crossRepositorySearchQuery, searchCursorAt, type PullRequestSearchKey } from "../search-request.ts";

export * from "../search-request.ts";
import { toSummary } from "./mapping.ts";

/**
 * T3 / GOAT 1 gitHubProviderFailure, mapped to the helper's fixed codes. Authentication and permission
 * failures stay distinct, as the repository list reports them (github.ts listPullRequests).
 */
export function searchFailure(error: unknown): ForgeError {
  if (error instanceof ForgeError) return error;
  const failure: Record<string, unknown> = typeof error === "object" && error !== null ? error as Record<string, unknown> : {};
  switch (failure._tag) {
    case "GitHubCliMissingError":
    case "GitHubNotSignedInError":
    case "GitHubHostDisabledError":
    case "GitHubApiAuthenticationError": return new ForgeError("unauthenticated");
    case "GitHubApiRateLimitError":
    case "SourceControlRateLimitPausedError":
      return new ForgeError("rate_limited", typeof failure.retryAt === "number" ? failure.retryAt : undefined);
    case "GitHubApiResponseError": {
      const types = Array.isArray(failure.githubErrorTypes) ? failure.githubErrorTypes : [];
      return failure.status === 403 || (types.includes("FORBIDDEN") && types.every((type: unknown) => type === "FORBIDDEN" || type === "NOT_FOUND"))
        ? new ForgeError("forbidden") : new ForgeError("transport");
    }
    case "GitHubApiNotFoundError": return new ForgeError("not_found");
    default: return new ForgeError("transport");
  }
}

// ---- GitHub transport ---------------------------------------------------------------------

const SearchGroup = GraphQLGroup.make(LenientPullRequestSearch).middleware(GitHubGraphQlClient.GitHubGraphQlAuth);
/** The search client, built once per adapter in the driver's own services (see github.ts). */
export const makeSearchClient = GraphQLClient.make(SearchGroup).pipe(Effect.provide(GitHubGraphQlClient.layer));
export type SearchClient = Effect.Success<typeof makeSearchClient>;

/** One page of rows, already decoded; the fake transport in tests answers the same GraphQL query. */
export interface SearchRow { readonly item: GitHubPullRequestListItem; readonly repository: string }

const SEARCH_COVERAGE_TTL_MS = 60 * 60_000;
const SEARCH_COVERAGE_CAPACITY = 4_096;
const SEARCH_COVERAGE_CONCURRENCY = 4;

/** T3 SearchCoverage: whether GitHub search indexes a repository, per credential scope. Failures are never kept. */
export class SearchCoverageCache {
  readonly #entries = new Map<string, number>();
  readonly #now: () => number;
  constructor(now: () => number = Date.now) { this.#now = now; }
  has(scope: string, host: string, repository: string): boolean {
    const key = JSON.stringify([scope, host.toLowerCase(), repository.toLowerCase()]);
    const at = this.#entries.get(key);
    if (at === undefined) return false;
    if (this.#now() - at >= SEARCH_COVERAGE_TTL_MS) { this.#entries.delete(key); return false; }
    return true;
  }
  set(scope: string, host: string, repository: string): void {
    const key = JSON.stringify([scope, host.toLowerCase(), repository.toLowerCase()]);
    this.#entries.delete(key);
    this.#entries.set(key, this.#now());
    while (this.#entries.size > SEARCH_COVERAGE_CAPACITY) this.#entries.delete(this.#entries.keys().next().value!);
  }
  get size(): number { return this.#entries.size; }
}

/**
 * Port of T3 GitHubPullRequestApi.searchPullRequests (2134-2185): read limit + 1 rows past the rows
 * already delivered at the boundary, in pages of up to 100, and stop at a short page.
 */
export const searchRows = (client: SearchClient, input: { readonly host: string; readonly q: string; readonly limit: number; readonly seen: ReadonlySet<string>; readonly updatedBefore?: string | undefined }) =>
  Effect.gen(function* () {
    let endedShort = false;
    const { items: rawItems, rawCount, truncated } = yield* collectGitHubPages(
      Math.min(input.limit + 1, PULL_REQUEST_SEARCH_MAX_ROWS) + input.seen.size,
      (after, rows) => client.PullRequestSearch({ q: input.q, first: pageRows(rows), after, stacks: false, stats: true }).pipe(
        GitHubGraphQlClient.call({ host: input.host, operation: "searchPullRequestsAcross" }),
        Effect.map(({ search }) => {
          const page = toPullRequestRows(search);
          // A short page that says it has more is where this read stops, not a gap to read past.
          const short = page.endCursor !== null && page.rawCount < pageRows(rows);
          if (short) endedShort = true;
          return {
            items: page.rows.flatMap(({ item, repository }): SearchRow[] => repository === null ? [] : [{ item, repository }]),
            rawCount: page.rawCount,
            endCursor: short ? null : page.endCursor,
          };
        }),
      ),
    );
    const rows = rawItems.filter(({ item, repository }) => item.updatedAt !== input.updatedBefore ||
      !input.seen.has(`${repository.trim().toLowerCase()}#${item.number}`));
    return { rows: rows.slice(0, input.limit), truncated: truncated || endedShort || rawCount - (rawItems.length - rows.length) > input.limit };
  });

/** T3 unresolvedBySearch: requested repositories a page is silent about and search does not cover. */
export const unresolvedRepositories = (client: SearchClient, coverage: SearchCoverageCache, input: {
  readonly host: string; readonly repositories: ReadonlyArray<string>; readonly rows: ReadonlyArray<SearchRow>;
  readonly firstPage: boolean; readonly truncated: boolean;
}) => Effect.gen(function* () {
  const scope = yield* SourceControlRateLimit.CredentialScope;
  for (const row of input.rows) coverage.set(scope, input.host, row.repository);
  const answered = new Set(input.rows.map((row) => row.repository.trim().toLowerCase()));
  const silent = input.repositories.filter((repository) => !answered.has(repository.trim().toLowerCase()));
  // A truncated first slice can be silent about a covered repository whose rows are just older than the cut.
  if (input.firstPage && input.truncated) return silent;
  const unresolved = yield* Effect.forEach(silent, (repository) => coverage.has(scope, input.host, repository)
    ? Effect.succeed(null)
    : client.PullRequestSearch({ q: `is:pr sort:updated-desc repo:${repository}`, first: 1, after: null, stacks: false, stats: false }).pipe(
        GitHubGraphQlClient.call({ host: input.host, operation: "searchPullRequestsCoverage" }),
        Effect.map(({ search }) => {
          const covered = toPullRequestRows(search).rawCount > 0;
          if (covered) coverage.set(scope, input.host, repository);
          return covered ? null : repository;
        }),
        Effect.orElseSucceed(() => repository),
      ), { concurrency: SEARCH_COVERAGE_CONCURRENCY });
  return unresolved.flatMap((repository) => repository === null ? [] : [repository]);
});

/** GitHub answers identify their pull request by canonical URL; the row's repository must match it. */
function verifyRowUrl(host: string, repository: string, number: number, url: string): void {
  try {
    const parsed = new URL(url);
    const parts = parsed.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    const [owner, name] = repository.split("/");
    if (parsed.protocol === "https:" && !parsed.username && !parsed.password && parsed.host.toLowerCase() === normalizeDestination(host) &&
        parts.length === 4 && parts[0]!.toLowerCase() === owner!.toLowerCase() && parts[1]!.toLowerCase() === name!.toLowerCase() &&
        parts[2] === "pull" && parts[3] === String(number)) return;
  } catch { /* fixed error below */ }
  throw new ForgeError("transport");
}

export interface SearchDriver {
  readonly client: SearchClient;
  readonly coverage: SearchCoverageCache;
  /** Runs an effect under the admitted credential; failures are already ForgeErrors. */
  readonly run: <A, E>(effect: Effect.Effect<A, E, never>, credential: CredentialSnapshot, signal: AbortSignal) => Promise<A>;
  /** The admitted credential's login, cached per credential by the v1 routing identity. */
  readonly viewer: (key: Pick<PullRequestKey, "cwd" | "host">) => Effect.Effect<string, unknown, never>;
}

export async function searchPullRequestsAcross(driver: SearchDriver, key: PullRequestSearchKey, credential: CredentialSnapshot, signal: AbortSignal): Promise<PullRequestSearchResult> {
  const host = normalizeDestination(key.host);
  if (!host || host !== key.host.toLowerCase()) throw new ForgeError("bad_request");
  const seen = new Set((key.cursor?.seenAt ?? []).map(({ repository, number }) => `${repository.trim().toLowerCase()}#${number}`));
  const { q, rows, truncated, unresolved } = await driver.run(Effect.gen(function* () {
    const viewer = key.relation === "all" ? "" : yield* driver.viewer({ cwd: key.cwd, host: key.host });
    const q = yield* Effect.try({ try: () => crossRepositorySearchQuery({ relation: key.relation, state: key.state, viewer,
      repositories: key.repositories, organizations: key.organizations, query: key.query, updatedBefore: key.cursor?.updatedBefore }),
      catch: (error) => error });
    const page = yield* searchRows(driver.client, { host: key.host, q, limit: key.limit, seen, updatedBefore: key.cursor?.updatedBefore });
    const unresolved = key.repositories === undefined ? [] : yield* unresolvedRepositories(driver.client, driver.coverage,
      { host: key.host, repositories: key.repositories, rows: page.rows, firstPage: key.cursor === undefined, truncated: page.truncated });
    return { q, ...page, unresolved };
  }), credential, signal);
  const syncedAt = new Date().toISOString();
  const delivered = new Set<string>();
  const items: PullRequestSummary[] = [];
  for (const { item, repository } of rows) {
    if (!SEARCH_REPOSITORY.test(repository)) throw new ForgeError("transport");
    verifyRowUrl(key.host, repository, item.number, item.url);
    const identity = `${repository.toLowerCase()}#${item.number}`;
    if (delivered.has(identity)) continue;
    delivered.add(identity);
    items.push(toSummary({ cwd: key.cwd, host: key.host, repository, number: item.number }, item as never, syncedAt));
  }
  return {
    scopeId: key.scopeId, host: key.host, query: q, items, truncated,
    ...(unresolved.length === 0 ? {} : { unresolved }),
    ...(truncated && items.length > 0 ? { nextCursor: searchCursorAt(key, items) } : {}),
  };
}
