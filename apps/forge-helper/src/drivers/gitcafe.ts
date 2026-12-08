import { prReaders } from "./pr-reads.ts";
import * as Effect from "effect/Effect";
import { driver } from "../../../../packages/v1/source-control-gitcafe/src/server/driver.ts";
import { normalizeDestination } from "../host/settings.ts";
import { ForgeError, type CredentialSnapshot, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential, type ProviderRuntime } from "./runtime.ts";
import type { ProviderAdapter, ProviderAdapterFactory } from "./types.ts";
import { runProviderWrite } from "./provider-writes.ts";

const hostFor = (snapshot: CredentialSnapshot, host: string): string => {
  const requested = normalizeDestination(host);
  if (snapshot.provider !== "gitcafe" || !snapshot.value.trim() || !snapshot.origin.startsWith("https://") ||
      (requested !== "git.cafe" && requested !== "staging.git.cafe") ||
      normalizeDestination(snapshot.origin) !== requested) throw new ForgeError("unavailable");
  return requested;
};
const safe = <A, E>(effect: Effect.Effect<A, E>) => effect.pipe(Effect.mapError((error) => {
  const { reason, retryAt } = error as { reason?: string; retryAt?: number };
  return new ForgeError(reason === "not-found" ? "not_found" : reason === "missing-tool" || reason === "unauthenticated" || reason === "forbidden" ? "unavailable" : reason === "rate-limited" ? "rate_limited" : "transport", retryAt);
}));
const failed = (signal: AbortSignal, error: unknown): never => {
  if (signal.aborted) throw new ForgeError("cancelled");
  if (error instanceof ForgeError) throw error;
  throw new ForgeError("transport");
};

export const createGitCafeAdapter: ProviderAdapterFactory = async (runtime: ProviderRuntime): Promise<ProviderAdapter> => {
  const instance = await runtime.build(driver.make);
  const provider = instance.pullRequests;
  if (!provider) throw new ForgeError("unavailable");
  const invoke = async <A, E>(effect: Effect.Effect<A, E>, credential: CredentialSnapshot, signal: AbortSignal, noWriteReplay = false): Promise<A> => {
    try { return await runtime.run(safe(effect), { credential: requestCredential(credential), signal, noWriteReplay }); }
    catch (error) { return failed(signal, error); }
  };
  const input = (key: PullRequestKey, credential: CredentialSnapshot) => ({ ...key, host: hostFor(credential, key.host) });
  const reads = prReaders(provider, (effect, key, credential, signal) => { input(key, credential); return invoke(effect, credential, signal); });
  return {
    kind: "gitcafe",
    getCheckoutInfo: reads.checkout,
    async writePullRequest(method, key, fields, credential, signal) {
      const ref = input(key, credential);
      return runProviderWrite(provider, method, ref, fields, (effect) => invoke(effect, credential, signal, true), (value) => {
        try {
          const url = new URL(value.url);
          if (url.origin !== credential.origin || url.username || url.password || decodeURIComponent(url.pathname).replace(/\/+$/, "") !== `/${key.repository}/pulls/${key.number}`) throw new Error();
        } catch { throw new ForgeError("transport"); }
      });
    },
    getPullRequestTimeline: reads.timeline as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestTimeline"]>,
    getPullRequestDiff: reads.diff as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiff"]>,
    getPullRequestDiffFileContents: reads.contents as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiffFileContents"]>,
    async status(request, signal) {
      const base = { kind: "gitcafe", label: "GitCafe", status: "available" as const, version: null, installHint: "Configure a GitCafe token.", detail: null };
      if (!request.credential) return { ...base, auth: { status: "unknown", account: null, host: null, detail: null } };
      const host = hostFor(request.credential, request.credential.origin);
      const account = await invoke(provider.getViewer({ cwd: request.cwd ?? process.cwd(), host }), request.credential, signal);
      return { ...base, auth: { status: "authenticated", account, host, detail: null } };
    },
    async getPullRequest(key, credential, signal) {
      const ref = input(key, credential);
      if (!provider.getChangeRequestSummary) throw new ForgeError("unavailable");
      return toSummary(key, await invoke(provider.getChangeRequestSummary(ref), credential, signal), new Date().toISOString());
    },
    async getPullRequestDetail(key, credential, signal) {
      return toDetail(key, await invoke(provider.getChangeRequest(input(key, credential)), credential, signal), new Date().toISOString());
    },
  };
};

export const makeGitCafeAdapter = createGitCafeAdapter;
