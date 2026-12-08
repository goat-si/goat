import { SourceControlProviderKind } from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";
import * as SourceControlRateLimit from "@goat/source-control-core/server/SourceControlRateLimit";

import * as GitHubCredentials from "./GitHubCredentials.ts";
import * as GitHubQuota from "./GitHubQuota.ts";

const DEFAULT_TIMEOUT = Duration.seconds(30);
/** GitHub's secondary limits penalize concurrent bursts. */
const CONCURRENCY = 8;
const REQUEST_HEADERS = { "x-github-api-version": "2022-11-28", "user-agent": "goat" };

/** Pin requests to this host's credential across account switches. Keep it out of RPCs/cache keys. */
export const PinnedGitHubCredential = Context.Reference<{
  readonly host: string;
  readonly token: Redacted.Redacted<string>;
  readonly credentialFingerprint: string;
} | null>("@goat/source-control-github/server/GitHubRequestPolicy/PinnedGitHubCredential", {
  defaultValue: () => null,
});

export class GitHubApiRequestError extends Schema.TaggedError<GitHubApiRequestError>()(
  "GitHubApiRequestError",
  { host: Schema.String, operation: Schema.String, cause: Schema.Defect() },
) {
  override get message(): string {
    return `Could not reach GitHub at ${this.host}.`;
  }
}

export class GitHubApiAuthenticationError extends Schema.TaggedError<GitHubApiAuthenticationError>()(
  "GitHubApiAuthenticationError",
  { host: Schema.String, operation: Schema.String },
) {
  override get message(): string {
    return `GitHub refused the credential for ${this.host}. Run \`gh auth login --hostname ${this.host}\` and retry.`;
  }
}

export class GitHubApiRateLimitError extends Schema.TaggedError<GitHubApiRateLimitError>()(
  "GitHubApiRateLimitError",
  {
    host: Schema.String,
    operation: Schema.String,
    retryAt: Schema.optionalKey(Schema.Finite),
  },
) {
  override get message(): string {
    return "GitHub API rate limit exceeded.";
  }
}

export class GitHubApiNotFoundError extends Schema.TaggedError<GitHubApiNotFoundError>()(
  "GitHubApiNotFoundError",
  {
    host: Schema.String,
    operation: Schema.String,
    githubErrors: Schema.optionalKey(Schema.Array(Schema.String)),
  },
) {
  override get message(): string {
    const missing =
      "GitHub could not find the requested resource, or the credential cannot see it.";
    return this.githubErrors !== undefined && this.githubErrors.length > 0
      ? `${missing} GitHub said: ${this.githubErrors.join("; ")}`
      : missing;
  }
}

export class GitHubApiResponseError extends Schema.TaggedError<GitHubApiResponseError>()(
  "GitHubApiResponseError",
  {
    host: Schema.String,
    operation: Schema.String,
    status: Schema.Int,
    githubErrors: Schema.optionalKey(Schema.Array(Schema.String)),
    githubErrorTypes: Schema.optionalKey(Schema.Array(Schema.NullOr(Schema.String))),
  },
) {
  override get message(): string {
    return this.githubErrors !== undefined && this.githubErrors.length > 0
      ? `GitHub returned an error: ${this.githubErrors.join("; ")}`
      : `GitHub returned HTTP ${this.status}.`;
  }
}

export type GitHubApiError =
  | GitHubCredentials.GitHubCredentialUnavailableError
  | GitHubApiRequestError
  | GitHubApiAuthenticationError
  | GitHubApiRateLimitError
  | GitHubApiNotFoundError
  | GitHubApiResponseError
  | SourceControlRateLimit.SourceControlRateLimitPausedError;

export function normalizeHost(host: string): string {
  return host.trim().toLowerCase();
}

export function gitHubApiUrls(host: string): { readonly rest: string; readonly graphql: string } {
  const normalized = normalizeHost(host);
  if (normalized === "github.com") {
    return { rest: "https://api.github.com", graphql: "https://api.github.com/graphql" };
  }
  if (normalized.endsWith(".ghe.com")) {
    return {
      rest: `https://api.${normalized}`,
      graphql: `https://api.${normalized}/graphql`,
    };
  }
  return { rest: `https://${normalized}/api/v3`, graphql: `https://${normalized}/api/graphql` };
}

function rateLimitAttributes(
  headers: Readonly<Record<string, string | undefined>>,
): Record<string, number | string> {
  const attributes: Record<string, number | string> = {};
  for (const [header, name] of [
    ["x-ratelimit-limit", "github.ratelimit.limit"],
    ["x-ratelimit-remaining", "github.ratelimit.remaining"],
    ["x-ratelimit-used", "github.ratelimit.used"],
    ["x-ratelimit-reset", "github.ratelimit.reset"],
  ] as const) {
    const value = Number(headers[header]);
    if (headers[header] !== undefined && Number.isFinite(value)) attributes[name] = value;
  }
  const resource = headers["x-ratelimit-resource"];
  if (resource !== undefined) attributes["github.ratelimit.resource"] = ["core", "graphql", "search", "code_search"].includes(resource) ? resource : "unknown";
  return attributes;
}

function retryAtFrom(
  headers: Readonly<Record<string, string | undefined>>,
  now: number,
): number | undefined {
  const fromRetryAfter = SourceControlRateLimit.retryAtFromHeader(headers["retry-after"], now);
  if (fromRetryAfter !== undefined) return fromRetryAfter;
  const reset = Number(headers["x-ratelimit-reset"]) * 1_000;
  return Number.isFinite(reset) && reset > now ? reset : undefined;
}

/**
 * HTTP 200 GraphQL rate limits use RATE_LIMITED or untyped errors with quota headers. A 403 is a
 * limit only when its quota, body or GraphQL errors name one (older hosts say "abuse detection
 * mechanism"): a proxy in front of GitHub Enterprise can refuse with `Retry-After` alone.
 */
export function isRateLimited(input: {
  readonly status: number;
  readonly headers: Readonly<Record<string, string | undefined>>;
  readonly graphqlErrors?: ReadonlyArray<{ readonly type?: unknown; readonly message?: unknown }>;
  readonly body?: string;
}): boolean {
  const { status, headers, graphqlErrors: errors } = input;
  return (
    status === 429 ||
    (errors !== undefined &&
      (headers["x-ratelimit-remaining"] === "0" ||
        errors.some(
          (error) =>
            error.type === "RATE_LIMITED" ||
            (typeof error.message === "string" &&
              /rate limit (already )?exceeded/i.test(error.message)),
        ))) ||
    (status === 403 &&
      (headers["x-ratelimit-remaining"] === "0" ||
        namesLimit(input.body) ||
        (errors ?? []).some((error) => namesLimit(error.message))))
  );
}

export function rateLimitKind(input: { headers: Readonly<Record<string, string | undefined>>; body?: string; graphqlErrors?: ReadonlyArray<{ readonly type?: unknown; readonly message?: unknown }> }): "primary" | "secondary" {
  const explicitSecondary = /secondary rate limit|abuse detection mechanism/i;
  if (explicitSecondary.test(input.body ?? "") || (input.graphqlErrors ?? []).some((error) => typeof error.message === "string" && explicitSecondary.test(error.message))) return "secondary";
  if (input.headers["x-ratelimit-remaining"] === "0" || (input.graphqlErrors ?? []).some((error) => error.type === "RATE_LIMITED" || (typeof error.message === "string" && /\b(?:api )?rate limit (?:already )?exceeded\b/i.test(error.message)))) return "primary";
  // Without primary evidence, a named 403/429 refusal is treated conservatively as secondary.
  return "secondary";
}

function namesLimit(text: unknown): boolean {
  return typeof text === "string" && /rate limit|abuse detection mechanism/i.test(text);
}

export type GitHubAnswer<A> = {
  readonly status: number | undefined;
  readonly headers: Readonly<Record<string, string | undefined>>;
  /** GitHub's own `rateLimit.cost` for a GraphQL answer that selected it. */
  readonly graphqlCost?: number | undefined;
} & (
  | { readonly _tag: "Ok"; readonly value: A }
  | { readonly _tag: "RateLimited"; readonly limitKind?: "primary" | "secondary" }
  | { readonly _tag: "Unauthorized" | "NotFound" }
  | { readonly _tag: "Failed"; readonly messages?: ReadonlyArray<string> | undefined }
);

export interface GitHubRequest {
  readonly host: string;
  readonly operation: string;
  /** The quota the request spends: `core` for REST, `graphql` for GraphQL. */
  readonly resource: string;
  readonly allowReserve: boolean;
  /** Covers sending and reading the answer. Defaults to 30 seconds. */
  readonly timeout?: Duration.Input | undefined;
  /** REST only: the method and route template from {@link restRouteTemplate}, never a raw path. */
  readonly route?: string | undefined;
}

export interface GitHubRefusal {
  readonly sequence: number;
  readonly operation: string;
  readonly status: number;
  readonly resource: "core" | "graphql" | "search" | "code_search" | "unknown";
  readonly hasRetryAfter: boolean;
  readonly hasReset: boolean;
  readonly kind: "primary" | "secondary";
  readonly attempt: number;
  readonly until: number;
}

/** What one operation spent on one credential in one clock hour. Counts, never ids or paths. */
export interface GitHubSpendOperation {
  readonly operation: string;
  /** Every request the policy was asked to make, sent or held. */
  readonly calls: number;
  /** GraphQL answers that carried GitHub's `rateLimit.cost`, and the points it named. */
  readonly graphqlCalls: number;
  readonly graphqlPoints: number;
  /** GraphQL answers without a cost (mutations, errors, servers without `rateLimit`): one point each, GitHub's minimum. */
  readonly estimatedCalls: number;
  readonly estimatedPoints: number;
  /** REST answers that spend the REST bucket; a 304 revalidation costs nothing and is counted apart. */
  readonly restCalls: number;
  readonly notModified: number;
  /** GitHub refused the request for a rate limit. */
  readonly refused: number;
  /** The helper's own pause or reserve refused it before anything was sent. */
  readonly held: number;
  /** Sent without an answer (timeout, transport error): its cost is unknown. */
  readonly unanswered: number;
  readonly routes: ReadonlyArray<{ readonly route: string; readonly calls: number; readonly notModified: number }>;
}
export interface GitHubSpendWindow {
  /** Start of the clock hour (ms since the epoch); the window ends one hour later. */
  readonly startMs: number;
  readonly operations: ReadonlyArray<GitHubSpendOperation>;
}

const SPEND_HOUR_MS = 3_600_000;
/** Per credential and hour: operations beyond this share the `other` bucket. */
export const SPEND_MAX_OPERATIONS = 64;
/** Per operation: routes beyond this share the `other` route. */
export const SPEND_MAX_ROUTES = 16;
const SPEND_MAX_IDENTITIES = 64;
type MutableSpend = { -readonly [K in keyof Omit<GitHubSpendOperation, "routes">]: GitHubSpendOperation[K] } & { routes: Map<string, { calls: number; notModified: number }> };
type SpendWindowState = { startMs: number; operations: Map<string, MutableSpend> };
type SpendEvent =
  | { readonly kind: "held" }
  | { readonly kind: "unanswered" }
  | { readonly kind: "refused" }
  | { readonly kind: "graphql"; readonly cost: number | undefined }
  | { readonly kind: "rest"; readonly notModified: boolean; readonly route: string | undefined };

function emptySpend(operation: string): MutableSpend {
  return { operation, calls: 0, graphqlCalls: 0, graphqlPoints: 0, estimatedCalls: 0, estimatedPoints: 0, restCalls: 0, notModified: 0, refused: 0, held: 0, unanswered: 0, routes: new Map() };
}

function applySpend(entry: MutableSpend, event: SpendEvent): void {
  entry.calls++;
  switch (event.kind) {
    case "held": entry.held++; return;
    case "unanswered": entry.unanswered++; return;
    case "refused": entry.refused++; return;
    case "graphql":
      if (event.cost === undefined) { entry.estimatedCalls++; entry.estimatedPoints++; }
      else { entry.graphqlCalls++; entry.graphqlPoints += event.cost; }
      return;
    case "rest": {
      if (event.notModified) entry.notModified++; else entry.restCalls++;
      if (event.route === undefined) return;
      const key = entry.routes.has(event.route) || entry.routes.size < SPEND_MAX_ROUTES ? event.route : "other";
      const route = entry.routes.get(key) ?? { calls: 0, notModified: 0 };
      if (event.notModified) route.notModified++; else route.calls++;
      entry.routes.set(key, route);
    }
  }
}

function freezeWindow(window: SpendWindowState): GitHubSpendWindow {
  return {
    startMs: window.startMs,
    operations: [...window.operations.values()].map(({ routes, ...counts }) => ({
      ...counts,
      routes: [...routes].map(([route, count]) => ({ route, ...count })),
    })),
  };
}

/** GitHub REST path words kept in a route template; every other segment becomes a placeholder. */
const ROUTE_WORDS = new Set([
  "repos", "pulls", "issues", "comments", "reviews", "requested_reviewers", "commits", "check-runs", "check-suites",
  "status", "statuses", "actions", "runs", "jobs", "logs", "workflows", "dispatches", "rerun", "rerun-failed-jobs", "contents",
  "cancel", "approve", "pending_deployments", "deployments", "environments", "git", "refs", "ref", "compare",
  "branches", "protection", "required_status_checks", "rules", "rulesets", "labels", "assignees", "milestones",
  "merge", "files", "events", "timeline", "reactions", "user", "users", "search", "code", "rate_limit",
  "collaborators", "permission", "approvals", "artifacts", "attempts", "annotations", "update-branch", "readme",
  "orgs", "installation", "installations", "app", "graphql", "dismissals", "replies", "merges", "blobs", "trees",
  "tags", "releases", "hooks", "forks", "pull", "parent", "check-run", "suites", "branch",
]);

/**
 * `METHOD /route/{template}` for a REST path: owner and repository, numbers, SHAs and every word
 * outside a fixed vocabulary become placeholders, and the free-form tail after `contents`,
 * `compare`, `git/ref(s)` or `branches` collapses to one, so no id, path or branch is kept.
 */
export function restRouteTemplate(method: string, pathname: string): string {
  const segments = pathname.split("/").filter(Boolean);
  if (segments[0] === "api" && segments[1] === "v3") segments.splice(0, 2);
  const out: string[] = [];
  for (let index = 0; index < segments.length && out.length < 12; index++) {
    const segment = segments[index]!;
    const previous = out.at(-1);
    if (previous === "repos" && index + 1 < segments.length) { out.push("{owner}", "{repo}"); index++; continue; }
    if (previous === "contents") { out.push("{path}"); break; }
    if (previous === "compare") { out.push("{range}"); break; }
    if (previous === "branches") { out.push("{branch}"); break; }
    if ((previous === "ref" || previous === "refs") && out.at(-2) === "git") { out.push("{ref}"); break; }
    if (/^\d+$/u.test(segment)) out.push("{n}");
    else if (/^[0-9a-f]{40}$/iu.test(segment)) out.push("{sha}");
    else if (ROUTE_WORDS.has(segment)) out.push(segment);
    else out.push("{}");
  }
  const verb = ["GET", "POST", "PUT", "PATCH", "DELETE"].includes(method) ? method : "OTHER";
  return `${verb} /${out.join("/")}`;
}

/** REST/GraphQL share credentials, slots, quota reserves and host-wide pauses. */
export class GitHubRequestPolicy extends Context.Service<
  GitHubRequestPolicy,
  {
    /** send receives auth/version headers; its failures pass through unchanged. */
    readonly request: <A, E, R>(
      input: GitHubRequest,
      send: (headers: Readonly<Record<string, string>>) => Effect.Effect<GitHubAnswer<A>, E, R>,
    ) => Effect.Effect<A, E | GitHubApiError, R>;
    readonly refusals: (host: string) => Effect.Effect<ReadonlyArray<GitHubRefusal>>;
    /** This credential's spend on `host` in the previous and the current clock hour (oldest first). */
    readonly spend: (host: string) => Effect.Effect<ReadonlyArray<GitHubSpendWindow>>;
    readonly credential: (
      host: string,
    ) => Effect.Effect<
      { readonly token: Redacted.Redacted<string>; readonly fingerprint: string },
      GitHubApiError
    >;
  }
>()("@goat/source-control-github/server/GitHubRequestPolicy") {}

/** @public */
export const make = Effect.gen(function* () {
  const credentials = yield* GitHubCredentials.GitHubCredentials;
  const quota = yield* GitHubQuota.GitHubQuota;
  const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
  const slots = yield* Semaphore.make(CONCURRENCY);
  const history = yield* Ref.make<{ next: number; byScope: ReadonlyMap<string, ReadonlyArray<GitHubRefusal>> }>({ next: 1, byScope: new Map() });
  const refusals = Effect.fn("GitHubRequestPolicy.refusals")(function* (host: string) {
    const scope = yield* SourceControlRateLimit.CredentialScope;
    return (yield* Ref.get(history)).byScope.get(`${normalizeHost(host)}\0${scope}`) ?? [];
  });

  // Spend per credential (host and credential scope) in the current and the previous clock hour.
  // Bounded: 64 credentials, 64 operations each (then `other`), 16 routes per operation.
  const spending = new Map<string, { current: SpendWindowState; previous: SpendWindowState | undefined }>();
  const recordSpend = (key: string, operation: string, event: SpendEvent) => Effect.gen(function* () {
    const startMs = Math.floor((yield* Clock.currentTimeMillis) / SPEND_HOUR_MS) * SPEND_HOUR_MS;
    let state = spending.get(key);
    if (state === undefined) {
      if (spending.size >= SPEND_MAX_IDENTITIES) { const oldest = spending.keys().next().value; if (oldest !== undefined) spending.delete(oldest); }
      state = { current: { startMs, operations: new Map() }, previous: undefined };
      spending.set(key, state);
    } else if (state.current.startMs < startMs) {
      state.previous = state.current.startMs === startMs - SPEND_HOUR_MS ? state.current : undefined;
      state.current = { startMs, operations: new Map() };
    } else if (state.current.startMs > startMs) {
      return; // The clock went back across an hour; keep the newer window intact.
    }
    const operations = state.current.operations;
    const label = operations.has(operation) || operations.size < SPEND_MAX_OPERATIONS ? operation : "other";
    const entry = operations.get(label) ?? emptySpend(label);
    operations.set(label, entry);
    applySpend(entry, event);
  });
  const spend = Effect.fn("GitHubRequestPolicy.spend")(function* (host: string) {
    const scope = yield* SourceControlRateLimit.CredentialScope;
    const state = spending.get(`${normalizeHost(host)}\0${scope}`);
    if (state === undefined) return [];
    const startMs = Math.floor((yield* Clock.currentTimeMillis) / SPEND_HOUR_MS) * SPEND_HOUR_MS;
    return [state.previous, state.current]
      .filter((window): window is SpendWindowState => window !== undefined && window.startMs >= startMs - SPEND_HOUR_MS && window.startMs <= startMs)
      .map(freezeWindow);
  });

  const credential: GitHubRequestPolicy["Service"]["credential"] = Effect.fn(
    "GitHubRest.credential",
  )(function* (host) {
    const normalized = normalizeHost(host);
    const pinned = yield* PinnedGitHubCredential;
    if (pinned !== null) {
      if (pinned.host !== normalized) {
        return yield* new GitHubApiAuthenticationError({
          host: normalized,
          operation: "credential",
        });
      }
      return { token: pinned.token, fingerprint: pinned.credentialFingerprint };
    }
    const held = yield* credentials.get(normalized);
    return { token: held.token, fingerprint: held.fingerprint };
  });

  // The REST/GraphQL transport span owns request and quota metadata.
  const request: GitHubRequestPolicy["Service"]["request"] = Effect.fnUntraced(function* <A, E, R>(
    input: GitHubRequest,
    send: (headers: Readonly<Record<string, string>>) => Effect.Effect<GitHubAnswer<A>, E, R>,
  ) {
    const host = normalizeHost(input.host);
    const { token, fingerprint } = yield* credential(host);
    const operation = /^[A-Za-z][A-Za-z0-9_.]{0,63}$/u.test(input.operation) && !input.operation.includes(Redacted.value(token)) ? input.operation : "unknown";
    const context = { host, operation };
    yield* Effect.annotateCurrentSpan({
      "github.host": host,
      "github.operation": operation,
    });
    const scope = yield* SourceControlRateLimit.CredentialScope;
    // Secondary refusals pause the credential on this host; primary refusals use a bucket key.
    const key = { provider: SourceControlProviderKind.make("github"), host };

    // Settlement annotates the request span with status and rate-limit attributes.
    const bucketKey = { ...key, resource: input.resource };
    const spendKey = `${host}\0${scope || fingerprint}`;
    const spent = (event: SpendEvent) => recordSpend(spendKey, operation, event);
    const settle = Effect.fnUntraced(function* (leases: { host: number; bucket: number }, answer: GitHubAnswer<A>) {
      yield* quota.observe(host, answer.headers);
      yield* Effect.annotateCurrentSpan({
        ...(answer.status === undefined ? {} : { "http.response.status_code": answer.status }),
        ...rateLimitAttributes(answer.headers),
      });
      const cost = answer.graphqlCost;
      yield* spent(answer._tag === "RateLimited"
        ? { kind: "refused" }
        : input.resource === "graphql"
          ? { kind: "graphql", cost: answer._tag === "Ok" && typeof cost === "number" && Number.isSafeInteger(cost) && cost >= 0 ? cost : undefined }
          : { kind: "rest", notModified: answer._tag === "Ok" && answer.status === 304, route: input.route });
      switch (answer._tag) {
        case "Ok":
          yield* limits.recordSuccess({ ...key, lease: leases.host });
          yield* limits.recordSuccess({ ...bucketKey, lease: leases.bucket });
          return answer.value;
        case "RateLimited": {
          const now = yield* Clock.currentTimeMillis;
          const primary = answer.limitKind !== "secondary" && (answer.limitKind === "primary" || answer.headers["x-ratelimit-remaining"] === "0");
          const retryAt = primary ? retryAtFrom(answer.headers, now) : SourceControlRateLimit.retryAtFromHeader(answer.headers["retry-after"], now);
          const reported = answer.headers["x-ratelimit-resource"];
          const reportedResource = reported === "core" || reported === "graphql" || reported === "search" || reported === "code_search" ? reported : input.resource;
          const limitKey = primary ? { ...key, resource: reportedResource } : key;
          const lease = !primary ? leases.host : reportedResource === input.resource ? leases.bucket : yield* limits.check(limitKey, { allowPaused: true });
          const recorded = yield* limits.recordRateLimit({ ...limitKey, lease, retryAt, decayIntervalMs: 900_000, ...(primary ? {} : { minimumCooldownMs: 60_000 }) });
          // A routing mismatch must fence both the reported bucket and this request's route.
          // Both keys are included in the helper's persisted pause report.
          const routeRecorded = primary && reportedResource !== input.resource
            ? yield* limits.recordRateLimit({ ...bucketKey, lease: leases.bucket, retryAt: recorded.retryAt, decayIntervalMs: 900_000 })
            : recorded;
          const until = Math.max(recorded.retryAt, routeRecorded.retryAt);
          const headerResource = answer.headers["x-ratelimit-resource"];
          const resource = headerResource === "core" || headerResource === "graphql" || headerResource === "search" || headerResource === "code_search" ? headerResource : "unknown";
          const historyKey = `${host}\0${scope || fingerprint}`;
          yield* Ref.update(history, (state) => {
            const next = new Map(state.byScope);
            if (next.size >= 64 && !next.has(historyKey)) { const oldest = next.keys().next().value; if (oldest !== undefined) next.delete(oldest); }
            const event: GitHubRefusal = { sequence: state.next, operation, status: answer.status ?? 0, resource, hasRetryAfter: answer.headers["retry-after"] !== undefined, hasReset: answer.headers["x-ratelimit-reset"] !== undefined, kind: primary ? "primary" : "secondary", attempt: recorded.attempt, until };
            next.set(historyKey, [...(next.get(historyKey) ?? []), event].slice(-32));
            return { next: state.next + 1, byScope: next };
          });
          yield* Effect.annotateCurrentSpan({ "github.rate_limited": true, "github.retry_at": until });
          return yield* new GitHubApiRateLimitError({
            ...context,
            retryAt: until,
          });
        }
        case "Unauthorized":
          // The source may hold a newer token than the one that was refused.
          // A helper request is pinned: it must not touch ambient account state.
          if ((yield* PinnedGitHubCredential) === null) yield* credentials.invalidate(host);
          return yield* new GitHubApiAuthenticationError(context);
        case "NotFound":
          return yield* new GitHubApiNotFoundError(context);
        case "Failed":
          return yield* new GitHubApiResponseError({
            ...context,
            status: answer.status ?? 200,
            ...(answer.messages === undefined ? {} : { githubErrors: answer.messages }),
          });
      }
    });

    const run = Effect.gen(function* () {
      const leases = yield* Effect.gen(function* () {
        yield* quota.admit(host, input.resource, { allowReserve: input.allowReserve });
        const hostLease = yield* limits.check(key);
        const bucketLease = yield* limits.check(bucketKey);
        return { host: hostLease, bucket: bucketLease };
      }).pipe(Effect.tapError(() => spent({ kind: "held" })));
      // One deadline covers the headers and the body: a host that answers headers and then
      // stalls must not hold a shared slot for undici's own five-minute body timeout.
      const answer = yield* send({
        ...REQUEST_HEADERS,
        authorization: `Bearer ${Redacted.value(token)}`,
      }).pipe(
        Effect.timeoutOrElse({
          duration: input.timeout ?? DEFAULT_TIMEOUT,
          orElse: () =>
            Effect.fail(new GitHubApiRequestError({ ...context, cause: new Cause.TimeoutError() })),
        }),
        Effect.onError(() => spent({ kind: "unanswered" })),
      );
      return yield* settle(leases, answer);
    });
    // The rate-limit scope follows the credential, so a pause on one account never blocks another.
    return yield* slots
      .withPermit(run)
      .pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, scope || fingerprint));
  });

  return GitHubRequestPolicy.of({ request, credential, refusals, spend });
});

export const layer = Layer.effect(GitHubRequestPolicy, make);
