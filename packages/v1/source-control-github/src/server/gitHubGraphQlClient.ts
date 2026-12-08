import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import { dual } from "effect/Function";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { HttpClient, HttpClientError, HttpClientResponse } from "effect/http";
import * as Headers from "effect/http/Headers";
import { GraphQLClientError, GraphQLMiddleware, GraphQLProtocol } from "effect/graphql";
import * as SourceControlRateLimit from "@goat/source-control-core/server/SourceControlRateLimit";
import { collectUint8StreamChunks, decodeUtf8 } from "@goat/shared/collectStreamText";

import * as GitHubRequestPolicy from "./GitHubRequestPolicy.ts";

const DEFAULT_MAX_RESPONSE_BYTES = 8 * 1024 * 1024;

/** One client serves all hosts; each call must supply its target. */
export class GitHubGraphQlTarget extends Context.Service<
  GitHubGraphQlTarget,
  {
    readonly host: string;
    readonly operation: string;
    /** Overrides `SourceControlRateLimit.Interactive` for this one call. */
    readonly allowReserve?: boolean | undefined;
    /** A longer answer fails as a `GitHubApiResponseError`. Defaults to 8 MB. */
    readonly maxResponseBytes?: number | undefined;
  }
>()("@goat/source-control-github/server/gitHubGraphQlClient/GitHubGraphQlTarget") {}

// Group traces by query without exposing query text.
function queryHash(query: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < query.length; index++) {
    hash ^= query.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

/**
 * Whether every error is a NOT_FOUND on a lookup: a root field (with its list items),
 * `repository.pullRequest` or `repository.issueOrPullRequest`. A NOT_FOUND deeper down is one
 * field GitHub could not resolve.
 */
export const isNotFoundOnly = (error: unknown): boolean =>
  GraphQLClientError.isGraphQLClientError(error) &&
  error.reason._tag === "ResponseError" &&
  error.reason.errors.every(
    ({ type, path }) =>
      type === "NOT_FOUND" &&
      (path === undefined ||
        path.slice(1).every((segment) => typeof segment === "number") ||
        (path.length === 2 &&
          path[0] === "repository" &&
          (path[1] === "pullRequest" || path[1] === "issueOrPullRequest"))),
  );

/** GitHub's message for each error in an answer, with the field it names. */
export const describeErrors = (error: GraphQLClientError.GraphQLClientError) =>
  error.reason._tag === "ResponseError"
    ? error.reason.errors.map(({ message, path }) =>
        path === undefined || path.length === 0 ? message : `${message} (at ${path.join(".")})`,
      )
    : [];

/** Share REST's credentials/slots/quota/pause; leave non-rate-limit errors to each lookup. */
const RATE_LIMIT_ALIAS = "goatRateLimit";

type GraphQlToken = { readonly kind: "name" | "punct" | "value"; readonly text: string; readonly end: number };

/**
 * The significant tokens of a GraphQL document (spec section 2.1): whitespace, commas, comments
 * and the byte order mark are skipped, and strings, block strings and numbers are single value
 * tokens, so nothing inside them counts as syntax. `undefined` for text that is not GraphQL.
 */
function graphQlTokens(document: string): GraphQlToken[] | undefined {
  const tokens: GraphQlToken[] = [];
  let index = 0;
  while (index < document.length) {
    const char = document[index]!;
    if (char === " " || char === "\t" || char === "\n" || char === "\r" || char === "," || char === "\uFEFF") {
      index++;
    } else if (char === "#") {
      while (index < document.length && document[index] !== "\n" && document[index] !== "\r") index++;
    } else if (document.startsWith('"""', index)) {
      // A block string ends at the next unescaped """; only \""" is an escape inside it.
      for (index += 3; ; index++) {
        if (index >= document.length) return undefined;
        if (document.startsWith('\\"""', index)) index += 3;
        else if (document.startsWith('"""', index)) break;
      }
      tokens.push({ kind: "value", text: '"""', end: (index += 3) });
    } else if (char === '"') {
      for (index++; ; index++) {
        const next = document[index];
        if (next === undefined || next === "\n" || next === "\r") return undefined;
        if (next === "\\") index++;
        else if (next === '"') break;
      }
      tokens.push({ kind: "value", text: '"', end: ++index });
    } else if (document.startsWith("...", index)) {
      tokens.push({ kind: "punct", text: "...", end: (index += 3) });
    } else if ("!$&()=:@[]{}|".includes(char)) {
      tokens.push({ kind: "punct", text: char, end: ++index });
    } else {
      const word = /[_A-Za-z][_0-9A-Za-z]*|-?[0-9][0-9.eE+-]*/uy;
      word.lastIndex = index;
      const match = word.exec(document);
      if (match === null) return undefined;
      index += match[0].length;
      tokens.push({ kind: /^[_A-Za-z]/u.test(match[0]) ? "name" : "value", text: match[0], end: index });
    }
  }
  return tokens;
}

type GraphQlDefinition = { readonly keyword: "query" | "mutation" | "subscription" | "fragment"; readonly name: string | undefined; readonly open: number };

/**
 * Each executable definition with the offset just after the `{` that opens its selection set.
 * Braces count only outside parentheses and brackets, where object values live.
 */
function graphQlDefinitions(tokens: readonly GraphQlToken[]): GraphQlDefinition[] | undefined {
  const definitions: GraphQlDefinition[] = [];
  let header: { keyword: GraphQlDefinition["keyword"]; name: string | undefined; expectName: boolean } | undefined;
  let nesting = 0;
  let braces = 0;
  for (const token of tokens) {
    if (braces > 0) {
      if (token.text === "{") braces++;
      else if (token.text === "}") braces--;
      continue;
    }
    if (token.kind === "punct" && (token.text === "(" || token.text === "[")) {
      if (header === undefined) return undefined;
      header.expectName = false;
      nesting++;
    } else if (token.kind === "punct" && (token.text === ")" || token.text === "]")) {
      if (--nesting < 0) return undefined;
    } else if (nesting > 0) {
      continue;
    } else if (token.text === "{" && token.kind === "punct") {
      // `{` with no header is the query shorthand.
      definitions.push({ keyword: header?.keyword ?? "query", name: header?.name, open: token.end });
      header = undefined;
      braces = 1;
    } else if (header === undefined) {
      if (token.kind !== "name" || !["query", "mutation", "subscription", "fragment"].includes(token.text)) return undefined;
      header = { keyword: token.text as GraphQlDefinition["keyword"], name: undefined, expectName: true };
    } else if (header.expectName && token.kind === "name") {
      header = { ...header, name: token.text, expectName: false };
    } else {
      // A type condition, a directive, a variable: none of them name the definition.
      header.expectName = false;
    }
  }
  return header === undefined && nesting === 0 && braces === 0 ? definitions : undefined;
}

/**
 * The document with `goatRateLimit:rateLimit{cost}` added as the first root field of the operation
 * GitHub will run (`operationName`, else the only operation), so GitHub names what the request
 * cost. `undefined`, and the document is sent unchanged and counted as an estimate, when that
 * operation is a mutation or subscription (GitHub's `Mutation` type has no `rateLimit` field),
 * when the document already names the alias, or when it cannot be read. Comments, strings, block
 * strings, fragments and other operations are skipped; nothing else in the document changes.
 */
export function withRateLimitCost(query: string, operationName?: string): string | undefined {
  const tokens = graphQlTokens(query);
  if (tokens === undefined || tokens.some((token) => token.kind === "name" && token.text === RATE_LIMIT_ALIAS)) return undefined;
  const operations = graphQlDefinitions(tokens)?.filter((definition) => definition.keyword !== "fragment");
  if (operations === undefined) return undefined;
  const selected = operationName ? operations.filter((operation) => operation.name === operationName) : operations;
  const operation = selected.length === 1 ? selected[0]! : undefined;
  if (operation?.keyword !== "query") return undefined;
  return `${query.slice(0, operation.open)}${RATE_LIMIT_ALIAS}:rateLimit{cost} ${query.slice(operation.open)}`;
}

/** The cost GitHub named for an answer to {@link withRateLimitCost}'s query, and the data without it. */
export function takeRateLimitCost(data: unknown): { readonly cost: number | undefined; readonly data: unknown } {
  if (typeof data !== "object" || data === null || !Object.hasOwn(data, RATE_LIMIT_ALIAS)) return { cost: undefined, data };
  const { [RATE_LIMIT_ALIAS]: rateLimit, ...rest } = data as Record<string, unknown>;
  const cost = typeof rateLimit === "object" && rateLimit !== null ? (rateLimit as { cost?: unknown }).cost : undefined;
  return { cost: typeof cost === "number" && Number.isSafeInteger(cost) && cost >= 0 ? cost : undefined, data: rest };
}

export class GitHubGraphQlAuth extends GraphQLMiddleware.Service<
  GitHubGraphQlAuth,
  { requires: GitHubGraphQlTarget; error: GitHubRequestPolicy.GitHubApiError }
>()("@goat/source-control-github/server/gitHubGraphQlClient/GitHubGraphQlAuth") {
  static readonly layer = Layer.effect(
    GitHubGraphQlAuth,
    Effect.gen(function* () {
      const policy = yield* GitHubRequestPolicy.GitHubRequestPolicy;
      return GitHubGraphQlAuth.of({
        execute: Effect.fn("GitHubGraphQlAuth.execute")(function* ({ request, next }) {
          const target = yield* GitHubGraphQlTarget;
          const host = GitHubRequestPolicy.normalizeHost(target.host);
          yield* Effect.annotateCurrentSpan({
            "github.kind": "graphql",
            "github.graphql.query_hash": queryHash(request.query),
          });
          const costed = withRateLimitCost(request.query, request.operationName);
          return yield* policy.request(
            {
              host,
              operation: target.operation,
              resource: "graphql",
              allowReserve: target.allowReserve ?? (yield* SourceControlRateLimit.Interactive),
            },
            (headers) =>
              next({ ...request, ...(costed === undefined ? {} : { query: costed }), headers: Headers.setAll(request.headers, headers) }).pipe(
                Effect.map((raw) => {
                  const taken = costed === undefined ? { cost: undefined, data: raw.data } : takeRateLimitCost(raw.data);
                  const answer = costed === undefined ? raw : { ...raw, data: taken.data };
                  const status = answer.status;
                  const responseHeaders = answer.headers ?? Headers.empty;
                  const rateLimited = GitHubRequestPolicy.isRateLimited({
                    status: status ?? 200,
                    headers: responseHeaders,
                    ...(answer.errors === undefined ? {} : { graphqlErrors: answer.errors }),
                  });
                  return rateLimited
                    ? { _tag: "RateLimited" as const, status, headers: responseHeaders, limitKind: GitHubRequestPolicy.rateLimitKind({ headers: responseHeaders, ...(answer.errors === undefined ? {} : { graphqlErrors: answer.errors }) }) }
                    : { _tag: "Ok" as const, value: answer, status, headers: responseHeaders, graphqlCost: taken.cost };
                }),
                Effect.catchIf(GraphQLClientError.isGraphQLClientError, (error) =>
                  refused(error, { host, operation: target.operation }),
                ),
              ),
          );
        }),
        subscribe: () => Stream.die(new Error("GitHub GraphQL has no subscriptions.")),
      });
    }),
  );
}

/**
 * What a refusal GitHub sent as an HTTP status means, read the way REST reads one. A
 * failure that never reached GitHub is a request error; one that is not about the transport
 * (an answer that does not decode) is the client's own.
 */
const refused = Effect.fn("gitHubGraphQlClient.refused")(function* (
  error: GraphQLClientError.GraphQLClientError,
  context: { readonly host: string; readonly operation: string },
) {
  const reason = error.reason;
  if (reason._tag !== "TransportError" && reason._tag !== "ResponseError") {
    return yield* error;
  }
  const status = reason.status;
  if (reason._tag === "TransportError" && status === undefined) {
    return yield* new GitHubRequestPolicy.GitHubApiRequestError({ ...context, cause: error });
  }
  const headers = reason.headers ?? Headers.empty;
  // A secondary limit is a 403 that only its body names, which the transport read.
  const body =
    reason._tag === "TransportError" &&
    HttpClientError.isHttpClientError(reason.cause) &&
    reason.cause.response !== undefined
      ? yield* reason.cause.response.text.pipe(Effect.orElseSucceed(() => ""))
      : "";
  const tag = GitHubRequestPolicy.isRateLimited({
    status: status ?? 200,
    headers,
    body,
    ...(reason._tag === "ResponseError" ? { graphqlErrors: reason.errors } : {}),
  })
    ? "RateLimited"
    : status === 401
      ? "Unauthorized"
      : status === 404
        ? "NotFound"
        : "Failed";
  return tag === "RateLimited"
    ? { _tag: tag, status: status ?? 200, headers, limitKind: GitHubRequestPolicy.rateLimitKind({ headers, body, ...(reason._tag === "ResponseError" ? { graphqlErrors: reason.errors } : {}) }) } as const
    : { _tag: tag, status: status ?? 200, headers } as const;
});

/**
 * Reads each answer whole, up to the call's byte cap, before the protocol parses it. A body cut
 * at the cap hides any `errors` past the cut and cannot be decoded, so it fails, which the
 * middleware reports as a `GitHubApiResponseError` with the answer's status.
 */
const capResponse = Effect.fn("gitHubGraphQlClient.capResponse")(function* (
  effect: Effect.Effect<HttpClientResponse.HttpClientResponse, HttpClientError.HttpClientError>,
) {
  const response = yield* effect;
  const target = yield* Effect.serviceOption(GitHubGraphQlTarget);
  const maxBytes = Option.match(target, {
    onNone: () => DEFAULT_MAX_RESPONSE_BYTES,
    onSome: (target) => target.maxResponseBytes ?? DEFAULT_MAX_RESPONSE_BYTES,
  });
  const collected = yield* collectUint8StreamChunks({ stream: response.stream, maxBytes }).pipe(
    Effect.catchIf(
      (error) => error.reason._tag === "EmptyBodyError",
      () => Effect.succeed({ chunks: [], bytes: 0, truncated: false }),
    ),
  );
  if (collected.truncated) {
    return yield* new HttpClientError.HttpClientError({
      reason: new HttpClientError.DecodeError({
        request: response.request,
        response,
        description: `The answer is longer than ${maxBytes} bytes.`,
      }),
    });
  }
  const { text } = decodeUtf8(Buffer.concat(collected.chunks, collected.bytes));
  return HttpClientResponse.fromWeb(
    response.request,
    new Response(text === "" ? null : text, { status: response.status, headers: response.headers }),
  );
});

// Endpoint URLs isolate hosts. Disable client tracing to protect SHAs and branches in url.full.
const layerProtocol = GraphQLProtocol.layerHttp({
  url: ({ context }) =>
    GitHubRequestPolicy.gitHubApiUrls(Context.getUnsafe(context, GitHubGraphQlTarget).host).graphql,
}).pipe(
  Layer.provide(
    Layer.effect(
      HttpClient.HttpClient,
      Effect.gen(function* () {
        const client = yield* HttpClient.HttpClient;
        return HttpClient.transformResponse(client, (effect) =>
          capResponse(effect).pipe(
            Effect.provideService(HttpClient.TracerDisabledWhen, () => true),
          ),
        );
      }),
    ),
  ),
);

export const layer = Layer.merge(GitHubGraphQlAuth.layer, layerProtocol);

/** Isolate credentials/rate-limit scopes; transport URLs already separate hosts. */
export const batchKey = (context: Context.Context<GitHubGraphQlTarget>) =>
  JSON.stringify([
    Context.getOrElse(context, GitHubRequestPolicy.PinnedGitHubCredential, () => null)
      ?.credentialFingerprint ?? null,
    Context.getOrElse(context, SourceControlRateLimit.CredentialScope, () => ""),
  ]);

const fromClientError = (
  target: { readonly host: string; readonly operation: string },
  error: GraphQLClientError.GraphQLClientError,
):
  | GitHubRequestPolicy.GitHubApiNotFoundError
  | GitHubRequestPolicy.GitHubApiResponseError
  | GraphQLClientError.GraphQLClientError => {
  const reason = error.reason;
  if (reason._tag !== "ResponseError") return error;
  const context = {
    host: GitHubRequestPolicy.normalizeHost(target.host),
    operation: target.operation,
    githubErrors: describeErrors(error),
  };
  return isNotFoundOnly(error)
    ? new GitHubRequestPolicy.GitHubApiNotFoundError(context)
    : new GitHubRequestPolicy.GitHubApiResponseError({
        ...context,
        status: reason.status ?? 200,
        githubErrorTypes: reason.errors.map((graphQlError) =>
          typeof graphQlError["type"] === "string" ? graphQlError["type"] : null,
        ),
      });
};

/** Map response errors to policy errors; callers map decode errors to read errors. */
export const call: {
  (
    target: GitHubGraphQlTarget["Service"],
  ): <A, E, R>(
    effect: Effect.Effect<A, E, R>,
  ) => Effect.Effect<
    A,
    E | GitHubRequestPolicy.GitHubApiNotFoundError | GitHubRequestPolicy.GitHubApiResponseError,
    Exclude<R, GitHubGraphQlTarget>
  >;
  <A, E, R>(
    effect: Effect.Effect<A, E, R>,
    target: GitHubGraphQlTarget["Service"],
  ): Effect.Effect<
    A,
    E | GitHubRequestPolicy.GitHubApiNotFoundError | GitHubRequestPolicy.GitHubApiResponseError,
    Exclude<R, GitHubGraphQlTarget>
  >;
} = dual(2, <A, E, R>(effect: Effect.Effect<A, E, R>, target: GitHubGraphQlTarget["Service"]) =>
  effect.pipe(
    Effect.mapError((error) =>
      GraphQLClientError.isGraphQLClientError(error)
        ? (fromClientError(target, error) as
            | E
            | GitHubRequestPolicy.GitHubApiNotFoundError
            | GitHubRequestPolicy.GitHubApiResponseError)
        : error,
    ),
    Effect.provideService(GitHubGraphQlTarget, target),
  ),
);
