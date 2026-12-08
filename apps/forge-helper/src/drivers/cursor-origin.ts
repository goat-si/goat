import { prReaders } from "./pr-reads.ts";
import * as Effect from "effect/Effect";
import { driver } from "../../../../packages/v1/source-control-cursor-origin/src/server/driver.ts";
import { SourceControlHost } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import { normalizeDestination } from "../host/settings.ts";
import { ForgeError, type CredentialSnapshot, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential, type ProviderRuntime } from "./runtime.ts";
import type { ProviderAdapter, ProviderAdapterFactory } from "./types.ts";
import { runProviderWrite } from "./provider-writes.ts";

const validate = (credential: CredentialSnapshot, host: string): void => {
  if (credential.provider !== "cursor-origin" || !credential.value.trim() || !credential.origin.startsWith("https://") ||
      normalizeDestination(host) !== "origin.cursor.com" ||
      normalizeDestination(credential.origin) !== "origin.cursor.com") throw new ForgeError("unavailable");
};
// The URL is an untrusted API field. Do not label a different PR as the requested one.
const verifyUrl = (key: PullRequestKey, value: string): void => {
  try {
    const url = new URL(value);
    const segments = url.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    const repository = key.repository.split("/");
    if (url.origin === "https://cursor.com" && !url.username && !url.password && repository.length === 2 &&
        segments.length === 5 && segments[0] === "codebase" && segments[1] === repository[0] &&
        segments[2] === repository[1] && segments[3] === "pull" && segments[4] === String(key.number)) return;
  } catch { /* Fixed failure below. */ }
  throw new ForgeError("transport");
};
const safe = <A, E, R>(effect: Effect.Effect<A, E, R>) => effect.pipe(Effect.mapError((error) => {
  const { reason, retryAt } = error as { reason?: string; retryAt?: number };
  return new ForgeError(reason === "not-found" ? "not_found" : reason === "missing-tool" || reason === "unauthenticated" || reason === "forbidden" ? "unavailable" : reason === "rate-limited" ? "rate_limited" : "transport", retryAt);
}));
const failed = (signal: AbortSignal, error: unknown): never => {
  if (signal.aborted) throw new ForgeError("cancelled");
  if (error instanceof ForgeError) throw error;
  throw new ForgeError("transport");
};

export const createCursorOriginAdapter: ProviderAdapterFactory = async (runtime: ProviderRuntime): Promise<ProviderAdapter> => {
  const instance = await runtime.build(driver.make);
  const provider = instance.pullRequests;
  if (!provider) throw new ForgeError("unavailable");
  const invoke = async <A, E>(effect: Effect.Effect<A, E>, credential: CredentialSnapshot, signal: AbortSignal, noWriteReplay = false): Promise<A> => {
    try { return await runtime.run(safe(effect), { credential: requestCredential(credential), signal, noWriteReplay }); }
    catch (error) { return failed(signal, error); }
  };
  const input = (key: PullRequestKey, credential: CredentialSnapshot) => { validate(credential, key.host); return key; };
  const reads = prReaders(provider, (effect, key, credential, signal) => { input(key, credential); return invoke(effect, credential, signal); });
  return {
    kind: "cursor-origin",
    getCheckoutInfo: reads.checkout,
    async writePullRequest(method, key, fields, credential, signal) {
      const ref = input(key, credential);
      return runProviderWrite(provider, method, ref, fields, (effect) => invoke(effect, credential, signal, true), (value) => verifyUrl(key, value.url));
    },
    getPullRequestTimeline: reads.timeline as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestTimeline"]>,
    getPullRequestDiff: reads.diff as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiff"]>,
    getPullRequestDiffFileContents: reads.contents as NonNullable<import("./types.ts").ProviderAdapter["getPullRequestDiffFileContents"]>,
    async status(request, signal) {
      if (request.credential) validate(request.credential, request.credential.origin);
      const probe = Effect.gen(function* () {
        const host = yield* SourceControlHost;
        return yield* host.process.run({ operation: "CursorOrigin.version", command: "origin", args: ["--version"], cwd: request.cwd ?? process.cwd(), timeoutMs: 5000, maxOutputBytes: 4096, outputMode: "error" }).pipe(
          Effect.as(true), Effect.catch(() => Effect.succeed(false)),
        );
      });
      let installed: boolean;
      try { installed = await runtime.run(probe, { signal, ...(request.credential ? { credential: requestCredential(request.credential) } : {}) }); }
      catch (error) { return failed(signal, error); }
      return { kind: "cursor-origin", label: "Cursor Origin", executable: "origin", status: installed ? "available" : "missing", version: null, installHint: "Install the Origin CLI.", detail: null, auth: { status: "unknown", account: null, host: "origin.cursor.com", detail: null } };
    },
    async getPullRequest(key, credential, signal) {
      const ref = input(key, credential);
      if (!provider.getChangeRequestSummary) throw new ForgeError("unavailable");
      const result = await invoke(provider.getChangeRequestSummary(ref), credential, signal);
      verifyUrl(key, result.url);
      return toSummary(key, result, new Date().toISOString());
    },
    async getPullRequestDetail(key, credential, signal) {
      const result = await invoke(provider.getChangeRequest(input(key, credential)), credential, signal);
      verifyUrl(key, result.url);
      return toDetail(key, result, new Date().toISOString());
    },
  };
};

export const makeCursorOriginAdapter = createCursorOriginAdapter;
