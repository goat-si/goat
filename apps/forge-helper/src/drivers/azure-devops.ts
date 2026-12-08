// Azure DevOps through the pinned T3/v1 provider (AzureDevOpsPullRequestProvider.ts) on a REST
// transport bound to each request's admitted snapshot (azure-devops-pr-rest.ts). The pinned
// 'az' driver used the CLI's ambient login and is not built. Plan: docs/design/forge-azure-devops.md.
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Result from "effect/Result";

import { AzureDevOpsPullRequestCli } from "../../../../packages/v1/source-control-azure-devops/src/server/AzureDevOpsPullRequestCli.ts";
import * as AzureDevOpsPullRequestProvider from "../../../../packages/v1/source-control-azure-devops/src/server/AzureDevOpsPullRequestProvider.ts";
import type { PullRequestProviderApi } from "../../../../packages/v1/source-control-core/src/server/PullRequestProvider.ts";
import { excludeSeenAtBoundary, listCursorAt } from "../list-cursor.ts";
import { ForgeError, type CredentialSnapshot, type PullRequestKey } from "../protocol.ts";
import { azureDevOpsRepoRefForKey, isAzureDevOpsPullRequestLink, type AzureDevOpsRepoRef } from "./azure-devops-ref.ts";
import { AzureRequest, restPullRequestCli, type AzureRequestScope } from "./azure-devops-pr-rest.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { prReaders } from "./pr-reads.ts";
import { capabilityMetadata, runProviderWrite } from "./provider-writes.ts";
import { AZURE_VIEWER_PERMISSIONS, AZURE_WRITE_CAPABILITIES, azureDirectWrite, azureViewer } from "./azure-devops-writes.ts";
import { failClosedPermissions } from "../pr-writes.ts";
import { requestCredential } from "./runtime.ts";
import type { ProviderAdapter, ProviderAdapterFactory } from "./types.ts";

/** Provider caches (PR locations, iterations, change lists) never cross credentials. */
const MAX_CREDENTIAL_INSTANCES = 8;

function admitted(key: Pick<PullRequestKey, "host" | "repository">, credential: CredentialSnapshot): AzureDevOpsRepoRef {
  if (credential.provider !== "azure-devops" || !credential.value || !/^[\x21-\x7e]+$/.test(credential.value)) throw new ForgeError("unavailable");
  const ref = azureDevOpsRepoRefForKey(credential.origin, key.host, key.repository);
  if (ref === null) throw new ForgeError("unavailable");
  return ref;
}

type Failure = { readonly reason?: string };

export interface AzureDevOpsAdapterOptions {
  /** Tests only: the fake Azure transport. */
  readonly fetcher?: typeof fetch;
}

export async function makeAzureDevOpsAdapter(runtime: Parameters<ProviderAdapterFactory>[0], options: AzureDevOpsAdapterOptions = {}): Promise<ProviderAdapter> {
  const make = AzureDevOpsPullRequestProvider.make.pipe(Effect.provide(Layer.succeed(AzureDevOpsPullRequestCli, restPullRequestCli)));
  const instances = new Map<string, Promise<PullRequestProviderApi>>();
  const providerFor = (credential: CredentialSnapshot): Promise<PullRequestProviderApi> => {
    const id = JSON.stringify([credential.origin, credential.account, credential.sourceFingerprint, credential.credentialId ?? null, credential.generation ?? null]);
    const held = instances.get(id);
    if (held) { instances.delete(id); instances.set(id, held); return held; }
    const oldest = instances.keys().next();
    if (instances.size >= MAX_CREDENTIAL_INSTANCES && !oldest.done) instances.delete(oldest.value);
    const pending = runtime.build(make);
    instances.set(id, pending);
    void pending.catch(() => { if (instances.get(id) === pending) instances.delete(id); });
    return pending;
  };

  const execute = async <A>(effect: Effect.Effect<A, Failure>, key: Pick<PullRequestKey, "host" | "repository">, credential: CredentialSnapshot, signal: AbortSignal): Promise<A> => {
    const ref = admitted(key, credential);
    if (signal.aborted) throw new ForgeError("cancelled");
    const scope: AzureRequestScope = { ref, credential: { origin: credential.origin, value: credential.value },
      ...(options.fetcher === undefined ? {} : { fetcher: options.fetcher }), state: {} };
    try {
      const result = await runtime.run(Effect.result(Effect.provideService(effect, AzureRequest, scope)), { signal, credential: requestCredential(credential) });
      if (Result.isFailure(result)) {
        const reason = result.failure.reason;
        if (reason === "rate-limited") throw new ForgeError("rate_limited", scope.state.retryAt);
        throw new ForgeError(reason === "not-found" ? "not_found" : reason === "unauthenticated" || reason === "missing-tool" ? "unavailable" : "transport");
      }
      return result.success;
    } catch (error) {
      if (signal.aborted) throw new ForgeError("cancelled");
      if (error instanceof ForgeError) throw error;
      throw new ForgeError("transport");
    }
  };

  const withProvider = async <A>(key: Pick<PullRequestKey, "host" | "repository">, credential: CredentialSnapshot, signal: AbortSignal,
    use: (api: PullRequestProviderApi) => Promise<A>): Promise<A> => {
    admitted(key, credential);
    if (signal.aborted) throw new ForgeError("cancelled");
    let api: PullRequestProviderApi;
    try { api = await providerFor(credential); } catch { throw new ForgeError("unavailable"); }
    return use(api);
  };

  // Provider links are part of the returned identity, not just display text.
  const checkLink = (key: PullRequestKey, credential: CredentialSnapshot, value: { readonly url: string }) => {
    if (!isAzureDevOpsPullRequestLink(admitted(key, credential), value.url, key.number)) throw new ForgeError("transport");
  };

  const readers = (api: PullRequestProviderApi) => prReaders(api, execute);

  return {
    kind: "azure-devops",
    async writePullRequest(method, key, input, credential, signal) {
      const ref = admitted(key, credential);
      if (signal.aborted) throw new ForgeError("cancelled");
      const target = { ref, credential: { origin: credential.origin, value: credential.value },
        ...(options.fetcher === undefined ? {} : { fetcher: options.fetcher }) };
      const direct = await azureDirectWrite(method, key, input, target, signal);
      if (direct !== null) return direct;
      return withProvider(key, credential, signal, async (api) => {
        if (method === "pr.merge_hold") {
          return runProviderWrite(api, method, key, input, (effect) => execute(effect, key, credential, signal), (value) => checkLink(key, credential, value));
        }
        const detail = await execute(api.getChangeRequest(key), key, credential, signal);
        checkLink(key, credential, detail);
        const viewer = await azureViewer(target, signal);
        return { capabilities: AZURE_WRITE_CAPABILITIES, viewerPermissions: failClosedPermissions(AZURE_VIEWER_PERMISSIONS),
          ...capabilityMetadata(detail, { accountId: viewer.id }) };
      });
    },
    getPullRequestTimeline: (key, credential, signal) => withProvider(key, credential, signal, (api) => readers(api).timeline(key, credential, signal)) as ReturnType<NonNullable<ProviderAdapter["getPullRequestTimeline"]>>,
    getPullRequestDiff: (key, credential, signal) => withProvider(key, credential, signal, (api) => readers(api).diff(key, credential, signal)) as ReturnType<NonNullable<ProviderAdapter["getPullRequestDiff"]>>,
    getPullRequestDiffFileContents: (key, credential, signal) => withProvider(key, credential, signal, (api) => readers(api).contents(key, credential, signal)) as ReturnType<NonNullable<ProviderAdapter["getPullRequestDiffFileContents"]>>,
    async status(request, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      // The identity read needs an organization, which a host-wide probe does not name; the host
      // verified the account of a CLI/env snapshot before admitting it.
      let host: string | null = null;
      if (request.credential?.provider === "azure-devops") {
        try { host = new URL(request.credential.origin).host; } catch { host = null; }
      }
      return { kind: "azure-devops", label: "Azure DevOps", status: "available", version: null,
        installHint: "Run `az login`, set AZURE_DEVOPS_EXT_PAT, or add an Azure DevOps token for this server.", detail: null,
        auth: { status: request.credential && host ? "unknown" : "unauthenticated", account: host ? request.credential?.account ?? null : null, host, detail: null } };
    },
    getPullRequest: (key, credential, signal) => withProvider(key, credential, signal, async (api) => {
      if (!api.getChangeRequestSummary) throw new ForgeError("unavailable");
      const value = await execute(api.getChangeRequestSummary(key), key, credential, signal);
      checkLink(key, credential, value);
      return toSummary(key, value, new Date().toISOString());
    }),
    getPullRequestDetail: (key, credential, signal) => withProvider(key, credential, signal, async (api) => {
      const value = await execute(api.getChangeRequest(key), key, credential, signal);
      checkLink(key, credential, value);
      return toDetail(key, value, new Date().toISOString());
    }),
    listPullRequests: (key, credential, signal) => withProvider(key, credential, signal, async (api) => {
      if (key.involvement === "assigned" || key.involvement === "mentions") throw new ForgeError("unavailable");
      // Azure has no text search for pull requests (T3 CAPABILITIES.search: false).
      if (key.query !== undefined && key.query.trim() !== "") throw new ForgeError("unavailable");
      const viewer = key.involvement === "all" ? "" : await execute(api.getViewer({ cwd: key.cwd, host: key.host }), key, credential, signal);
      const page = await execute(api.listChangeRequests({ cwd: key.cwd, host: key.host, repository: key.repository,
        state: key.state, involvement: key.involvement, viewer, limit: key.limit,
        ...(key.cursor === undefined ? {} : { cursor: key.cursor }) }), key, credential, signal);
      const syncedAt = new Date().toISOString();
      const fetched = page.items.map((row) => {
        const identity = { cwd: key.cwd, host: key.host, repository: key.repository, number: row.number };
        checkLink(identity, credential, row);
        return toSummary(identity, row, syncedAt);
      });
      const items = excludeSeenAtBoundary(key.cursor, fetched);
      return { scopeId: key.scopeId, host: key.host, repository: key.repository, items,
        truncated: page.truncated, continues: page.continues,
        ...(page.continues && page.truncated && fetched.length ? { nextCursor: listCursorAt(key, fetched, page.cursorAdvance ?? items.length, page.resumeAfter) } : {}) };
    }),
  };
}

export const createAzureDevOpsAdapter: ProviderAdapterFactory = (runtime) => makeAzureDevOpsAdapter(runtime);
