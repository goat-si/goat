import assert from "node:assert/strict";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeFileSystem from "@effect/platform-node/NodeFileSystem";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as ManagedRuntime from "effect/ManagedRuntime";
import * as Scope from "effect/Scope";
import { HttpClient, HttpClientResponse } from "effect/http";
import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
import { coreResponse } from "../../../../packages/v1/source-control-github/src/server/gitHubPullRequestTestFixtures.ts";
import { HostRequestContext, makeHost } from "../../src/host/index.ts";
import type { CredentialSnapshot } from "../../src/protocol.ts";
import type { ProviderRuntime } from "../../src/drivers/runtime.ts";
import { processSucceeded, settingsWith } from "../support/fakes.ts";
import { VcsProcessSpawnError } from "../../../../packages/v1/contracts/src/vcs.ts";
import type { SourceControlProcessInput } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";

export const key = { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 7 };
export const signal = () => new AbortController().signal;
export const credential = (value: string, account = "account"): CredentialSnapshot => ({ provider: "github", origin: "https://github.com", account, sourceFingerprint: "stable-fingerprint", value });

export const node = (title = "Pull request 7") => ({
  number: 7, title, url: "https://github.com/acme/web/pull/7", state: "OPEN", isDraft: false,
  mergeable: "MERGEABLE", reviewDecision: null, additions: 12, deletions: 3, changedFiles: 2,
  updatedAt: "2026-07-02T00:00:00Z", mergedAt: null, closedAt: null,
  headRefName: "feature", baseRefName: "main", author: null, latestReviews: { nodes: [] }, commits: { nodes: [] },
});

type Incoming = { url: string; authorization: string | undefined; ifNoneMatch: string | undefined; query: string; method: string; body: unknown; variables: Record<string, unknown> | undefined };
type Reply = { status?: number; headers?: Record<string, string>; body?: unknown } | { wait: Promise<void>; status?: number; headers?: Record<string, string>; body?: unknown } | "hang";
export function harness(answer: (request: Incoming) => Reply, missingGh = false) {
  const requests: Incoming[] = [];
  const noReplay: boolean[] = [];
  const processes: string[][] = [];
  let interrupted = false;
  let started: (() => void) | undefined;
  const onStart = new Promise<void>((resolve) => { started = resolve; });
  const client = HttpClient.make((request, url) => {
    const body = request.body._tag === "Uint8Array" ? new TextDecoder().decode(request.body.body) : "";
    let query = "";
    let variables: Record<string, unknown> | undefined;
    let payload: unknown = undefined;
    if (body) { const parsed = JSON.parse(body); payload = parsed; query = parsed.query ?? ""; variables = parsed.variables; }
    const incoming = { url: url.href, authorization: request.headers.authorization, ifNoneMatch: request.headers["if-none-match"], query, method: request.method, body: payload, variables };
    requests.push(incoming);
    const reply = answer(incoming);
    if (reply === "hang") {
      started?.();
      return Effect.callback((_) => Effect.sync(() => { interrupted = true; }));
    }
    if ("wait" in reply) return Effect.promise(() => reply.wait).pipe(Effect.map(() => HttpClientResponse.fromWeb(request, new Response(reply.status === 304 ? null : JSON.stringify(reply.body ?? {}), {
      status: reply.status ?? 200, headers: { "content-type": "application/json", ...reply.headers },
    }))));
    return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(reply.status === 304 || reply.status === 204 ? null : JSON.stringify(reply.body ?? {}), {
      status: reply.status ?? 200, headers: { "content-type": "application/json", ...reply.headers },
    })));
  });
  const baseHost = makeHost({ get: () => settingsWith() });
  const host = SourceControlHost.of({ ...baseHost, process: { run: (input: SourceControlProcessInput) => {
    processes.push([input.command, ...input.args]);
    if (input.command !== "gh") throw new Error("Unexpected process");
    if (missingGh) return Effect.fail(new VcsProcessSpawnError({ operation: input.operation, command: input.command, cwd: input.cwd, cause: new Error("gh missing") }));
    if (input.args.join(" ") === "config get http_unix_socket") return processSucceeded("");
    if (input.args.join(" ") === "--version") return processSucceeded("gh version 2.80.0\n");
    throw new Error("Unexpected gh invocation");
  } } });
  const layers = Layer.mergeAll(Layer.succeed(SourceControlHost, host), Layer.succeed(HttpClient.HttpClient, client),
    SourceControlRateLimit.layer, NodeFileSystem.layer, NodeCrypto.layerDigest);
  const managed = ManagedRuntime.make(layers);
  const scope = Scope.makeUnsafe();
  const runtime: ProviderRuntime = {
    build: (effect) => managed.runPromise(Scope.provide(scope)(effect)),
    run: (effect, { signal, credential, noWriteReplay }) => {
      noReplay.push(noWriteReplay === true);
      return managed.runPromise(Effect.provideService(effect, HostRequestContext, { ...(credential ? { credential } : {}), ...(noWriteReplay ? { noWriteReplay: true } : {}) }), { signal });
    },
    dispose: async () => { await managed.runPromise(Scope.close(scope, Exit.void)); await managed.dispose(); },
  };
  return { runtime, requests, processes, noReplay, onStart, wasInterrupted: () => interrupted };
}

export const response = (request: Incoming, title = "Pull request 7", extra: Record<string, unknown> = {}): Reply => {
  if (request.url.endsWith("/issues/7")) return { body: { url: request.url, number: 7, milestone: null } };
  assert.equal(request.url, "https://api.github.com/graphql");
  if (request.query.includes("AssigneePermission")) return { body: { data: { repository: { viewerPermission: "WRITE" } } } };
  if (request.query.includes("PullRequestAssignees")) return { body: { data: { repository: {
    pullRequest: { assignees: { nodes: [{ login: "alice", name: "Alice", avatarUrl: "https://avatars.example/alice" }], pageInfo: { hasNextPage: false } } },
  } } } };
  if (request.query.includes("PullRequestSummary")) return { body: { data: { repository: { pullRequest: node(title) } } } };
  if (request.query.includes("PullRequestCore")) return { body: coreResponse({ title, state: "CLOSED", headRefOid: "", ...extra }) };
  throw new Error(`Unexpected request: ${request.query.slice(0, 60)}`);
};
