// REST implementation of the AzureDevOpsPullRequestCli service from T3 Code
// packages/source-control-azure-devops/src/server/AzureDevOpsPullRequestCli.ts @ 1516df5c74da
// (github.com/pingdotgg/t3code, MIT, Copyright (c) 2026 T3 Tools Inc.; pinned GOAT 1 copy at
// packages/v1/source-control-azure-devops). T3 reaches each route through
// 'az repos pr ...' or 'az devops invoke --area git --resource <name>' with the checkout's ambient
// login; here every route is the same REST resource, called with the request's admitted snapshot
// through azure-devops-rest.ts, so the pinned decoders and provider run unchanged on its answers.
// Paging limits, the policy-evaluation loop and blob batching keep T3's values (:118-140, :560-600,
// :640-760). Writes are not offered in this slice.
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";

import { sortChecks } from "../../../../packages/v1/source-control-core/src/server/pullRequestChecks.ts";
import {
  AzureDevOpsCliAuthenticationError, AzureDevOpsCliRateLimitError, AzureDevOpsCommandFailedError,
  AzureDevOpsPullRequestNotFoundError,
} from "../../../../packages/v1/source-control-azure-devops/src/server/AzureDevOpsCli.ts";
import {
  AzureDevOpsPullRequestCli, AzureDevOpsPullRequestIncompleteError, AzureDevOpsPullRequestReadError,
  type AzureDevOpsIterationChanges, type AzureDevOpsPullRequestCliError,
} from "../../../../packages/v1/source-control-azure-devops/src/server/AzureDevOpsPullRequestCli.ts";
import { blobContent, readBlobZip } from "../../../../packages/v1/source-control-azure-devops/src/server/azureDevOpsBlobZip.ts";
import {
  decodeItemContentJson, decodeIterationChangesJson, decodeIterationsJson, decodeLabelsJson, decodePolicyChecksJson,
  decodePullRequestJson, decodePullRequestListJson, decodeThreadsJson,
  type AzureDevOpsChangeEntry, type AzureDevOpsItemContent, type AzureDevOpsPullRequest, type AzureDevOpsRepositoryLocation,
} from "../../../../packages/v1/source-control-azure-devops/src/server/azureDevOpsPullRequestJson.ts";
import type { AzureDevOpsRepoRef } from "./azure-devops-ref.ts";
import { AzureRestError, azureRequest, type AzureCredential, type AzureRequestOptions, type AzureRoute } from "./azure-devops-rest.ts";

const POLICY_EVALUATIONS_PER_PAGE = 100;
const MAX_POLICY_EVALUATIONS = 1000;
const CHANGE_ENTRIES_PER_PAGE = 2000;
const MAX_CHANGE_ENTRIES = 10_000;
const MAX_LIST_PAGES = 20;
const BLOB_ID = /^[0-9a-f]{40}$/i;
/** Matches what a per-file read could carry (T3 BLOB_MAX_BYTES). */
const BLOB_MAX_BYTES = 4 * 1024 * 1024;
const BLOB_BATCH_MAX_BYTES = 16 * 1024 * 1024;
const GUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** The identity behind one admitted snapshot, as Azure's connectionData states it. */
export interface AzureViewer { readonly id: string; readonly login: string }

/** Everything one admitted read needs; provided per run, never kept by the provider. */
export interface AzureRequestScope {
  readonly ref: AzureDevOpsRepoRef;
  readonly credential: AzureCredential;
  readonly fetcher?: typeof fetch;
  /** Filled by the run: the rate-limit time of the last refusal, ids learned on the way. */
  readonly state: { retryAt?: number; projectId?: string; viewer?: AzureViewer };
}
export class AzureRequest extends Context.Service<AzureRequest, AzureRequestScope>()("goat2/forge/AzureDevOpsRequest") {}

const fields = { operation: "execute" as const, command: "az" as const, cwd: "", argumentCount: 0, cause: null };
const failed = () => new AzureDevOpsCommandFailedError(fields);
const unreadable = (operation: string, cause: unknown) => new AzureDevOpsPullRequestReadError({ command: "az", cwd: "", operation, cause });

function restFailure(error: unknown, scope: AzureRequestScope): AzureDevOpsPullRequestCliError {
  if (!(error instanceof AzureRestError)) return failed();
  switch (error.code) {
    case "unauthenticated": return new AzureDevOpsCliAuthenticationError(fields);
    case "not_found": return new AzureDevOpsPullRequestNotFoundError(fields);
    case "rate_limited":
      if (error.retryAt !== undefined) scope.state.retryAt = error.retryAt;
      return new AzureDevOpsCliRateLimitError(fields);
    default: return new AzureDevOpsCommandFailedError({ ...fields, cause: error.code });
  }
}

const currentScope = Effect.withFiber((fiber) => {
  const scope = Context.getOrUndefined(fiber.context, AzureRequest);
  return scope === undefined ? Effect.fail(failed()) : Effect.succeed(scope);
});

function call(route: AzureRoute, options: AzureRequestOptions & { readonly accept: "zip" }): Effect.Effect<Uint8Array, AzureDevOpsPullRequestCliError>;
function call(route: AzureRoute, options?: AzureRequestOptions): Effect.Effect<string, AzureDevOpsPullRequestCliError>;
function call(route: AzureRoute, options: AzureRequestOptions = {}): Effect.Effect<string | Uint8Array, AzureDevOpsPullRequestCliError> {
  return Effect.flatMap(currentScope, (scope) => Effect.tryPromise({
    try: (signal) => azureRequest(scope.ref, scope.credential, route, options, signal, scope.fetcher) as Promise<string | Uint8Array>,
    catch: (error) => restFailure(error, scope),
  }));
}

const json = (operation: string, text: string): Effect.Effect<unknown, AzureDevOpsPullRequestCliError> => {
  try { return Effect.succeed(JSON.parse(text) as unknown); } catch (cause) { return Effect.fail(unreadable(operation, cause)); }
};

/** REST list answers wrap rows in {value: [...]}; T3's decoders take the bare array 'az' prints. */
const valueArray = (operation: string, raw: unknown): Effect.Effect<ReadonlyArray<unknown>, AzureDevOpsPullRequestCliError> =>
  raw !== null && typeof raw === "object" && Array.isArray((raw as { value?: unknown }).value)
    ? Effect.succeed((raw as { value: unknown[] }).value)
    : Effect.fail(unreadable(operation, "missing value array"));

const decoded = <A>(operation: string, result: Result.Result<A, unknown>): Effect.Effect<A, AzureDevOpsPullRequestCliError> =>
  Result.isSuccess(result) ? Effect.succeed(result.success) : Effect.fail(unreadable(operation, result.failure));

const segment = encodeURIComponent;
const repositoryPath = (ref: AzureDevOpsRepoRef) => `/_apis/git/repositories/${segment(ref.repository)}`;
const pullRequestPath = (ref: AzureDevOpsRepoRef, number: number) => `${repositoryPath(ref)}/pullRequests/${number}`;

const sameName = (left: string, right: string) => left.localeCompare(right, undefined, { sensitivity: "accent" }) === 0;

/** A location the provider recorded must still be this request's repository. */
const checkedLocation = (location: AzureDevOpsRepositoryLocation) => Effect.flatMap(currentScope, (scope) =>
  sameName(location.project, scope.ref.project) && sameName(location.repository, scope.ref.repository)
    ? Effect.succeed(scope.ref)
    : Effect.fail(failed()));

/** connectionData names the identity behind the token; the anonymous/public identity is no identity. */
export function parseConnectionData(raw: unknown): AzureViewer | null {
  if (raw === null || typeof raw !== "object") return null;
  const user = (raw as { authenticatedUser?: unknown }).authenticatedUser;
  if (user === null || typeof user !== "object") return null;
  const { id, descriptor, providerDisplayName, properties } = user as {
    id?: unknown; descriptor?: unknown; providerDisplayName?: unknown; properties?: { Account?: { $value?: unknown } } | null;
  };
  if (typeof id !== "string" || !GUID.test(id) || /^a{8}-a{4}-a{4}-a{4}-a{12}$/i.test(id)) return null;
  if (typeof descriptor === "string" && /^System:(PublicAccess|AnonymousRequest)/i.test(descriptor)) return null;
  const clean = (value: unknown) => typeof value === "string" && value.trim() && value.length <= 256 && !/[\p{Cc}]/u.test(value) ? value.trim() : null;
  const login = clean(properties?.Account?.$value) ?? clean(providerDisplayName) ?? id;
  return { id: id.toLowerCase(), login };
}

const viewerOf = Effect.flatMap(currentScope, (scope) => {
  const known = scope.state.viewer;
  if (known) return Effect.succeed(known);
  return call({ kind: "connectionData" }).pipe(
    Effect.flatMap((text) => json("getViewer", text)),
    Effect.flatMap((raw) => {
      const viewer = parseConnectionData(raw);
      if (viewer === null) return Effect.fail<AzureDevOpsPullRequestCliError>(new AzureDevOpsCliAuthenticationError(fields));
      scope.state.viewer = viewer;
      return Effect.succeed(viewer);
    }),
  );
});

/** Policy evaluations are keyed by the project's id, which the PR read usually already learned. */
const projectIdOf = Effect.flatMap(currentScope, (scope) => {
  if (scope.state.projectId) return Effect.succeed(scope.state.projectId);
  return call({ kind: "project", path: repositoryPath(scope.ref) }).pipe(
    Effect.flatMap((text) => json("listPolicyChecks", text)),
    Effect.flatMap((raw) => {
      const id = (raw as { project?: { id?: unknown } } | null)?.project?.id;
      if (typeof id !== "string" || !GUID.test(id)) return Effect.fail<AzureDevOpsPullRequestCliError>(unreadable("listPolicyChecks", "no project id"));
      scope.state.projectId = id.toLowerCase();
      return Effect.succeed(scope.state.projectId);
    }),
  );
});

function listStatus(state: "open" | "closed" | "merged" | "all"): string {
  return state === "open" ? "active" : state === "merged" ? "completed" : state === "closed" ? "abandoned" : "all";
}

export const restPullRequestCli = AzureDevOpsPullRequestCli.of({
  getViewer: () => Effect.map(viewerOf, (viewer) => viewer.login),

  // T3 listPullRequestPage (:400-480): ask one row past the limit, count raw rows so decoding
  // cannot end paging early, and advance the cursor by raw rows consumed.
  listPullRequests: (input) => Effect.gen(function* () {
    const scope = yield* currentScope;
    const viewer = input.involvement === "all" ? null : yield* viewerOf;
    // Azure filters by identity id; another author than the viewer would need an identity search.
    if (input.author !== undefined && (viewer === null || input.author !== viewer.login)) return yield* Effect.fail(failed());
    const items: AzureDevOpsPullRequest[] = [];
    let skip = input.cursor?.delivered ?? 0;
    let cursorAdvance = 0;
    for (let page = 0; page < MAX_LIST_PAGES; page++) {
      const remaining = input.limit - items.length;
      const top = remaining + 1;
      const text = yield* call({ kind: "project", path: `${repositoryPath(scope.ref)}/pullrequests` }, { searchParams: {
        "searchCriteria.status": listStatus(input.state),
        ...(viewer !== null && input.involvement === "authored" ? { "searchCriteria.creatorId": viewer.id } : {}),
        ...(viewer !== null && input.involvement === "reviewing" ? { "searchCriteria.reviewerId": viewer.id } : {}),
        "searchCriteria.includeLinks": "true",
        ...(skip === 0 ? {} : { "$skip": skip }),
        "$top": top,
      } });
      const rows = yield* valueArray("listPullRequests", yield* json("listPullRequests", text));
      const batch = yield* decoded("listPullRequests", decodePullRequestListJson(JSON.stringify(rows)));
      const lastItemIndex = batch.rawIndexes[remaining - 1];
      if (lastItemIndex !== undefined) {
        const consumed = lastItemIndex + 1;
        return { items: [...items, ...batch.items.slice(0, remaining)],
          truncated: consumed < batch.rawCount || batch.rawCount === top, cursorAdvance: cursorAdvance + consumed };
      }
      items.push(...batch.items);
      cursorAdvance += batch.rawCount;
      if (batch.rawCount < top) return { items, truncated: false, cursorAdvance };
      skip += batch.rawCount;
    }
    return { items, truncated: true, cursorAdvance };
  }),

  getPullRequest: (input) => Effect.gen(function* () {
    const scope = yield* currentScope;
    const text = yield* call({ kind: "project", path: pullRequestPath(scope.ref, input.number) });
    const raw = yield* json("getPullRequest", text);
    const pullRequest = yield* decoded("getPullRequest", decodePullRequestJson(text));
    if (pullRequest === null) return yield* Effect.fail(new AzureDevOpsPullRequestIncompleteError({ command: "az", cwd: input.cwd, number: input.number }));
    // The repository-scoped route already binds the answer; a mismatch means a confused proxy.
    if (pullRequest.number !== input.number || pullRequest.location === null) return yield* Effect.fail(failed());
    yield* checkedLocation(pullRequest.location);
    const projectId = (raw as { repository?: { project?: { id?: unknown } } }).repository?.project?.id;
    if (typeof projectId === "string" && GUID.test(projectId)) scope.state.projectId = projectId.toLowerCase();
    return pullRequest;
  }),

  // T3 listPolicyChecks (:560-600): 'az repos pr policy list' is the policy evaluations resource.
  listPolicyChecks: (input) => Effect.gen(function* () {
    const projectId = yield* projectIdOf;
    const checks = [];
    for (let skip = 0; skip < MAX_POLICY_EVALUATIONS; skip += POLICY_EVALUATIONS_PER_PAGE) {
      const text = yield* call({ kind: "project", path: "/_apis/policy/evaluations" }, { preview: true, searchParams: {
        artifactId: `vstfs:///CodeReview/CodeReviewId/${projectId}/${input.number}`,
        "$top": POLICY_EVALUATIONS_PER_PAGE, "$skip": skip,
      } });
      const rows = yield* valueArray("listPolicyChecks", yield* json("listPolicyChecks", text));
      const page = yield* decoded("listPolicyChecks", decodePolicyChecksJson(JSON.stringify(rows), { isDraft: input.isDraft }));
      checks.push(...page.checks);
      if (page.rawCount < POLICY_EVALUATIONS_PER_PAGE) return sortChecks(checks);
    }
    return yield* Effect.fail(unreadable("listPolicyChecks", "Policy evaluations exceeded the read limit"));
  }),

  listThreads: (input) => Effect.flatMap(checkedLocation(input.location), (ref) =>
    call({ kind: "project", path: `${pullRequestPath(ref, input.number)}/threads` }).pipe(Effect.flatMap((text) => decoded("listThreads", decodeThreadsJson(text))))),

  listLabels: (input) => Effect.flatMap(checkedLocation(input.location), (ref) =>
    call({ kind: "project", path: `${pullRequestPath(ref, input.number)}/labels` }).pipe(Effect.flatMap((text) => decoded("listLabels", decodeLabelsJson(text))))),

  listIterations: (input) => Effect.flatMap(checkedLocation(input.location), (ref) =>
    call({ kind: "project", path: `${pullRequestPath(ref, input.number)}/iterations` }).pipe(Effect.flatMap((text) => decoded("listIterations", decodeIterationsJson(text))))),

  listIterationChanges: (input) => Effect.gen(function* () {
    const ref = yield* checkedLocation(input.location);
    const changes: AzureDevOpsChangeEntry[] = [];
    let skip = 0;
    for (;;) {
      const text = yield* call({ kind: "project", path: `${pullRequestPath(ref, input.number)}/iterations/${input.iterationId}/changes` },
        { searchParams: { "$top": CHANGE_ENTRIES_PER_PAGE, "$skip": skip } });
      const page = yield* decoded("listIterationChanges", decodeIterationChangesJson(text));
      changes.push(...page.changes);
      if (page.nextSkip === null) return { changes, truncated: false } satisfies AzureDevOpsIterationChanges;
      if (page.nextSkip <= skip || page.nextSkip >= MAX_CHANGE_ENTRIES) return { changes, truncated: true } satisfies AzureDevOpsIterationChanges;
      skip = page.nextSkip;
    }
  }),

  readItemContent: (input) => Effect.gen(function* () {
    const ref = yield* checkedLocation(input.location);
    if (!/^[0-9a-f]{40,64}$/i.test(input.commit)) return yield* Effect.fail(failed());
    const text = yield* call({ kind: "project", path: `${repositoryPath(ref)}/items` }, { searchParams: {
      path: input.path.startsWith("/") ? input.path : `/${input.path}`,
      "versionDescriptor.versionType": "commit", "versionDescriptor.version": input.commit,
      includeContent: "true", includeContentMetadata: "true", "$format": "json",
    } });
    return yield* decoded("readItemContent", decodeItemContentJson(text));
  }),

  // T3 readBlobs (:640-700): one blobs POST answers a zip; anything unreadable is left to per-file reads.
  readBlobs: (input) => Effect.gen(function* () {
    const ref = yield* checkedLocation(input.location);
    const requested = new Map<string, string>();
    for (const id of input.objectIds) {
      const key = id.toLowerCase();
      if (BLOB_ID.test(id) && !requested.has(key)) requested.set(key, id);
    }
    const contents = new Map<string, AzureDevOpsItemContent>();
    if (requested.size === 0) return contents;
    const zip = yield* call({ kind: "project", path: `${repositoryPath(ref)}/blobs` },
      { method: "POST", accept: "zip", body: JSON.stringify([...requested.values()]) }).pipe(
      // A batch larger than the archive bound is left to per-file reads, as in T3.
      Effect.catchIf((error) => error._tag === "AzureDevOpsCommandFailedError" && error.cause === "too_large", () => Effect.succeed(null)));
    if (zip === null) return contents;
    const entries = readBlobZip(zip, BLOB_MAX_BYTES, BLOB_BATCH_MAX_BYTES);
    if (entries === null) return yield* Effect.fail(unreadable("readBlobs", "Azure returned an unreadable archive."));
    for (const [id, bytes] of entries) {
      const content = requested.has(id) ? blobContent(bytes) : null;
      if (content !== null) contents.set(id, content);
    }
    return contents;
  }),

  runPullRequestAction: () => Effect.fail(failed()),
  updatePullRequest: () => Effect.fail(failed()),
  setPullRequestReviewers: () => Effect.fail(failed()),
});
