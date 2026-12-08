import { prReaders } from "./pr-reads.ts";
import { createHash } from "node:crypto";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import { driver } from "../../../../packages/v1/source-control-bitbucket/src/server/driver.ts";
import { bitbucketRateLimitKey } from "../../../../packages/v1/source-control-bitbucket/src/server/BitbucketApi.ts";
import * as SourceControlRateLimit from "../../../../packages/v1/source-control-core/src/server/SourceControlRateLimit.ts";
import { ForgeError, type CredentialSnapshot, type Pause, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential } from "./runtime.ts";
import type { ProviderAdapterFactory } from "./types.ts";
import { runProviderWrite } from "./provider-writes.ts";
import { bitbucketDirectWrite } from "./bitbucket-direct.ts";
import { isMutationMethod } from "../pr-writes.ts";

function bound(key: PullRequestKey, snapshot: CredentialSnapshot) {
  let origin: URL;
  try { origin = new URL(snapshot.origin); } catch { throw new ForgeError("unavailable"); }
  if (snapshot.provider !== "bitbucket" || origin.origin !== snapshot.origin ||
      !["http:", "https:"].includes(origin.protocol) || origin.host.toLowerCase() !== key.host.toLowerCase() ||
      !/^[\x21-\x7e]+$/.test(snapshot.value) || !/^[^/\s?#]+\/[^/\s?#]+$/.test(key.repository) ||
      key.repository.split("/").some((part) => part === "." || part === "..")) throw new ForgeError("unavailable");
  const field = snapshot.secretKind;
  if (field !== "apiToken" && field !== "accessToken") throw new ForgeError("unavailable");
  const credential = requestCredential(snapshot, field);
  // Bitbucket Cloud's API is on a distinct, fixed first-party authority; no other alias is allowed.
  const apiOrigin = origin.origin === "https://bitbucket.org" ? "https://api.bitbucket.org" : origin.origin;
  return { ...credential, origin: apiOrigin, account: snapshot.account };
}

// Match the request's full admitted identity without retaining its secret. The provider's
// existing rate-limit key also includes the bound API origin, field, account and value.
function rateLimitScope(snapshot: CredentialSnapshot): string {
  return createHash("sha256").update(JSON.stringify([
    snapshot.provider, snapshot.origin, snapshot.account, snapshot.sourceFingerprint,
    snapshot.credentialId ?? null, snapshot.generation ?? null, snapshot.secretKind ?? null, snapshot.value,
  ])).digest("hex");
}

// Provider links are part of the returned identity, not just display text.
function checkLink(key: PullRequestKey, credential: CredentialSnapshot, value: { readonly url: string }): void {
  try {
    const url = new URL(value.url);
    const origin = new URL(credential.origin);
    if (url.origin !== origin.origin || url.username || url.password ||
        decodeURIComponent(url.pathname).replace(/\/+$/, "") !== `/${key.repository}/pull-requests/${key.number}`) {
      throw new Error();
    }
  } catch { throw new ForgeError("transport"); }
}

export const createBitbucketAdapter: ProviderAdapterFactory = async (runtime) => {
  const instance = await runtime.build(driver.make);
  const api = instance.pullRequests;
  if (!api || !api.getChangeRequestSummary) throw new ForgeError("unavailable");
  const summary = api.getChangeRequestSummary;
  const execute = async <A>(effect: Effect.Effect<A, { readonly reason?: string; readonly retryAt?: number | undefined }>, key: PullRequestKey, snapshot: CredentialSnapshot, signal: AbortSignal): Promise<A> => {
    const credential = bound(key, snapshot);
    if (signal.aborted) throw new ForgeError("cancelled");
    try {
      const scoped = effect.pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, rateLimitScope(snapshot)));
      const result = await runtime.run(Effect.result(scoped), { signal, credential });
      if (Result.isFailure(result)) throw new ForgeError(result.failure.reason === "not-found" ? "not_found" : result.failure.reason === "unauthenticated" ? "unavailable" : result.failure.reason === "rate-limited" ? "rate_limited" : "transport", result.failure.retryAt);
      return result.success;
    } catch (error) {
      if (signal.aborted) throw new ForgeError("cancelled");
      if (error instanceof ForgeError) throw error;
      throw new ForgeError("transport");
    }
  };
  const recovery = async <A>(snapshot: CredentialSnapshot, signal: AbortSignal,
    operation: (key: ReturnType<typeof bitbucketRateLimitKey>) => Effect.Effect<A, never, SourceControlRateLimit.SourceControlRateLimit>): Promise<A> => {
    let host: string;
    try { host = new URL(snapshot.origin).host; } catch { throw new ForgeError("unavailable"); }
    const credential = bound({ cwd: "/", host, repository: "status/probe", number: 1 }, snapshot);
    const effect = operation(bitbucketRateLimitKey(credential)).pipe(
      Effect.provideService(SourceControlRateLimit.CredentialScope, rateLimitScope(snapshot)),
    );
    try { return await runtime.run(effect, { signal, credential }); }
    catch { throw new ForgeError(signal.aborted ? "cancelled" : "transport"); }
  };
  const reads = prReaders(api, execute);
  return {
    kind: "bitbucket",
    getCheckoutInfo: reads.checkout,
    async writePullRequest(method, key, input, credential, signal) {
      const admitted = bound(key, credential);
      if (isMutationMethod(method)) return bitbucketDirectWrite(method, key, input, admitted, signal);
      return runProviderWrite(api, method, key, input, (effect) => execute(effect, key, credential, signal), (value) => checkLink(key, credential, value));
    },
    getPullRequestTimeline: reads.timeline as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestTimeline"]>,
    getPullRequestDiff: reads.diff as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiff"]>,
    getPullRequestDiffFileContents: reads.contents as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiffFileContents"]>,
    async pauseUpdates(snapshot, signal) {
      return recovery(snapshot, signal, (key) => Effect.gen(function* () {
        const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
        const until = yield* limits.check(key).pipe(
          Effect.as(null as number | null),
          Effect.catchTag("SourceControlRateLimitPausedError", (error) => Effect.succeed(error.retryAt)),
        );
        const pauses: Pause[] = [];
        if (until !== null && Number.isSafeInteger(until) && until > Date.now()) pauses.push({ mechanism: "rate-limit-backoff", until });
        return pauses;
      }));
    },
    async restorePauses(snapshot, pauses, signal) {
      if (pauses.some((pause) => pause.mechanism !== "rate-limit-backoff")) throw new ForgeError("bad_request");
      await recovery(snapshot, signal, (key) => Effect.gen(function* () {
        const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
        for (const pause of pauses) {
          if (pause.until > Date.now()) yield* limits.restore({ ...key, retryAt: pause.until });
        }
      }));
    },
    async status(request, signal) {
      if (signal.aborted) throw new ForgeError("cancelled");
      const credential = request.credential;
      let state: "authenticated" | "unauthenticated" | "unknown" = credential ? "unknown" : "unauthenticated";
      let account: string | null = null;
      let host: string | null = null;
      if (credential) {
        try {
          host = new URL(credential.origin).host;
          const key = { cwd: request.cwd ?? "/", host, repository: "status/probe", number: 1 };
          const viewer = await execute(api.getViewer(key), key, credential, signal);
          if (viewer.trim()) { state = "authenticated"; account = viewer; }
        } catch (error) {
          if (signal.aborted) throw new ForgeError("cancelled");
          if (error instanceof ForgeError && error.code === "rate_limited") throw error;
          if (error instanceof ForgeError && error.code === "unavailable") state = "unauthenticated";
        }
      }
      return { kind: "bitbucket", label: "Bitbucket", status: "available", version: null,
        installHint: "Add a Bitbucket token for this server.", detail: null,
        auth: { status: state, account, host, detail: null } };
    },
    async getPullRequest(key, credential, signal) {
      const value = await execute(summary(key), key, credential, signal);
      try { checkLink(key, credential, value); return toSummary(key, value, new Date().toISOString()); } catch { throw new ForgeError("transport"); }
    },
    async getPullRequestDetail(key, credential, signal) {
      const value = await execute(api.getChangeRequest(key), key, credential, signal);
      try { checkLink(key, credential, value); return toDetail(key, value, new Date().toISOString()); } catch { throw new ForgeError("transport"); }
    },
  };
};
