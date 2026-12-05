import { prReaders } from "./pr-reads.ts";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import { driver } from "../../v1/packages/source-control-forgejo/src/server/driver.ts";
import { ForgeError, type CredentialSnapshot, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential } from "./runtime.ts";
import type { ProviderAdapterFactory } from "./types.ts";
import { runProviderWrite } from "./provider-writes.ts";

function admitted(key: PullRequestKey, credential: CredentialSnapshot): void {
  let origin: URL;
  try { origin = new URL(credential.origin); } catch { throw new ForgeError("unavailable"); }
  if (credential.provider !== "forgejo" || origin.origin !== credential.origin ||
      !["http:", "https:"].includes(origin.protocol) || origin.host.toLowerCase() !== key.host.toLowerCase() ||
      !/^[\x21-\x7e]+$/.test(credential.value) ||
      !/^[^/\s?#]+\/[^/\s?#]+$/.test(key.repository) ||
      key.repository.split("/").some((part) => part === "." || part === "..")) {
    throw new ForgeError("unavailable");
  }
}

// Provider links are part of the returned identity, not just display text.
function checkLink(key: PullRequestKey, credential: CredentialSnapshot, value: { readonly url: string }): void {
  try {
    const url = new URL(value.url);
    const origin = new URL(credential.origin);
    if (url.origin !== origin.origin || url.username || url.password ||
        decodeURIComponent(url.pathname).replace(/\/+$/, "") !== `/${key.repository}/pulls/${key.number}`) {
      throw new Error();
    }
  } catch { throw new ForgeError("transport"); }
}

export const createForgejoAdapter: ProviderAdapterFactory = async (runtime) => {
  const instance = await runtime.build(driver.make);
  const api = instance.pullRequests;
  if (!api || !api.getChangeRequestSummary) throw new ForgeError("unavailable");
  const summary = api.getChangeRequestSummary;
  const execute = async <A>(effect: Effect.Effect<A, { readonly reason?: string; readonly retryAt?: number | undefined }>, credential: CredentialSnapshot, signal: AbortSignal, noWriteReplay = false): Promise<A> => {
    if (signal.aborted) throw new ForgeError("cancelled");
    try {
      const result = await runtime.run(Effect.result(effect), { signal, credential: requestCredential(credential), noWriteReplay });
      if (Result.isFailure(result)) {
        const reason = result.failure.reason;
        if (reason === "rate-limited") throw new ForgeError("rate_limited", result.failure.retryAt);
        throw new ForgeError(reason === "not-found" ? "not_found" : reason === "unauthenticated" ? "unavailable" : "transport");
      }
      return result.success;
    } catch (error) {
      if (signal.aborted) throw new ForgeError("cancelled");
      if (error instanceof ForgeError) throw error;
      throw new ForgeError("transport");
    }
  };
  const reads = prReaders(api, (effect, key, credential, signal) => { admitted(key, credential); return execute(effect, credential, signal); });
  return {
    kind: "forgejo",
    getCheckoutInfo: reads.checkout,
    async writePullRequest(method, key, input, credential, signal) {
      admitted(key, credential);
      return runProviderWrite(api, method, key, input, (effect) => execute(effect, credential, signal, true), (value) => checkLink(key, credential, value));
    },
    getPullRequestTimeline: reads.timeline as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestTimeline"]>,
    getPullRequestDiff: reads.diff as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiff"]>,
    getPullRequestDiffFileContents: reads.contents as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiffFileContents"]>,
    async status(request, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      const credential = request.credential;
      let state: "authenticated" | "unauthenticated" | "unknown" = credential ? "unknown" : "unauthenticated";
      let account: string | null = null;
      let host: string | null = null;
      if (credential) {
        try {
          const origin = new URL(credential.origin);
          admitted({ cwd: request.cwd ?? "/", host: origin.host, repository: "status/probe", number: 1 }, credential);
          host = origin.host;
          const viewer = await execute(api.getViewer({ cwd: request.cwd ?? "/", host }), credential, signal);
          if (viewer.trim()) { state = "authenticated"; account = viewer; }
        } catch (error) {
          if (signal.aborted) throw new ForgeError("cancelled");
          if (error instanceof ForgeError && error.code === "rate_limited") throw error;
          if (error instanceof ForgeError && error.code === "unavailable") state = "unauthenticated";
        }
      }
      return { kind: "forgejo", label: "Forgejo / Gitea", status: "available", version: null,
        installHint: "Add a Forgejo or Gitea token for this server.", detail: null,
        auth: { status: state, account, host, detail: null } };
    },
    async getPullRequest(key, credential, signal) {
      admitted(key, credential);
      const value = await execute(summary(key), credential, signal);
      try { checkLink(key, credential, value); return toSummary(key, value, new Date().toISOString()); } catch { throw new ForgeError("transport"); }
    },
    async getPullRequestDetail(key, credential, signal) {
      admitted(key, credential);
      const value = await execute(api.getChangeRequest(key), credential, signal);
      try { checkLink(key, credential, value); return toDetail(key, value, new Date().toISOString()); } catch { throw new ForgeError("transport"); }
    },
  };
};
