import { createHash } from "node:crypto";
import * as Effect from "effect/Effect";
import * as Redacted from "effect/Redacted";
import { SourceControlProviderKind } from "@goat/contracts";

import { SourceControlHost } from "../../v1/packages/source-control-core/src/server/SourceControlHost.ts";
import * as SourceControlRateLimit from "../../v1/packages/source-control-core/src/server/SourceControlRateLimit.ts";
import { makeGitHubInstance } from "../../v1/packages/source-control-github/src/server/driver.ts";
import type { GitHubQuotaState } from "../../v1/packages/source-control-github/src/server/GitHubQuota.ts";
import { PinnedGitHubCredential } from "../../v1/packages/source-control-github/src/server/GitHubRequestPolicy.ts";
import { normalizeDestination } from "../host/index.ts";
import { ForgeError, type CredentialSnapshot, type Pause, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential } from "./runtime.ts";
import type { ProviderAdapter } from "./types.ts";
import type { ProviderRuntime } from "./runtime.ts";

// Include the actual secret value as well as every admitted identity component. The digest,
// never the raw credential, is used by the v1 batch, validator, quota and pause scopes.
function bind(snapshot: CredentialSnapshot, requestedHost: string) {
  const host = normalizeDestination(requestedHost);
  let origin: URL;
  try { origin = new URL(snapshot.origin); } catch { throw new ForgeError("bad_request"); }
  if (snapshot.provider !== "github" || !host || origin.protocol !== "https:" ||
      normalizeDestination(snapshot.origin) !== host || !snapshot.value.trim()) throw new ForgeError("bad_request");
  const fingerprint = createHash("sha256").update(JSON.stringify([
    snapshot.provider, origin.origin, snapshot.account, snapshot.sourceFingerprint,
    snapshot.credentialId ?? null, snapshot.generation ?? null, snapshot.value,
  ])).digest("hex");
  return { host, token: Redacted.make(snapshot.value), credentialFingerprint: fingerprint };
}

// GitHub answers identify the requested PR by their canonical URL and number. Do not
// attach a requested host/repository to an answer for a different PR.
function verifyUrl(key: PullRequestKey, url: string): void {
  try {
    const parsed = new URL(url);
    const parts = parsed.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    const expected = key.repository.split("/");
    if (parsed.protocol === "https:" && !parsed.username && !parsed.password &&
        parsed.host.toLowerCase() === normalizeDestination(key.host) && expected.length === 2 &&
        parts.length === 4 && parts[0]!.toLowerCase() === expected[0]!.toLowerCase() &&
        parts[1]!.toLowerCase() === expected[1]!.toLowerCase() && parts[2] === "pull" &&
        parts[3] === String(key.number)) return;
  } catch { /* fixed error below */ }
  throw new ForgeError("transport");
}

function fixedFailure(error: { readonly reason?: string; readonly retryAt?: number }): ForgeError {
  switch (error.reason) {
    case "not-found": return new ForgeError("not_found");
    case "missing-tool":
    case "unauthenticated":
    case "forbidden": return new ForgeError("unavailable");
    case "rate-limited": return new ForgeError("rate_limited", error.retryAt);
    default: return new ForgeError("transport");
  }
}

/** The host can persist these value-free, credential-scoped observations in the recovery packet. */
export interface GitHubAdapter extends ProviderAdapter {
  pauseUpdates(snapshot: CredentialSnapshot, signal: AbortSignal): Promise<ReadonlyArray<Pause>>;
  restorePauses(snapshot: CredentialSnapshot, pauses: ReadonlyArray<Pause>, signal: AbortSignal): Promise<void>;
  quotaState(snapshot: CredentialSnapshot, signal: AbortSignal): Promise<{
    readonly primary: ReadonlyArray<GitHubQuotaState>;
    readonly backoffRetryAt: number | null;
  }>;
}

export const makeGitHubAdapter = async (runtime: ProviderRuntime): Promise<GitHubAdapter> => {
  const instance = await runtime.build(makeGitHubInstance);
  const pr = instance.pullRequests;
  if (!pr || !pr.getChangeRequestSummary) throw new ForgeError("unavailable");
  const summary = pr.getChangeRequestSummary;

  async function read<A, E>(effect: Effect.Effect<A, E>, key: PullRequestKey, snapshot: CredentialSnapshot, signal: AbortSignal,
    mapFailure: (error: { readonly reason?: string; readonly retryAt?: number }) => ForgeError = fixedFailure): Promise<A> {
    const pinned = bind(snapshot, key.host);
    try {
      return await runtime.run(effect.pipe(
        Effect.provideService(PinnedGitHubCredential, pinned),
        Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint),
        Effect.mapError((error) => mapFailure(error as { reason?: string; retryAt?: number })),
      ), { signal, credential: requestCredential(snapshot) });
    } catch (error) {
      if (signal.aborted) throw new ForgeError("cancelled");
      if (error instanceof ForgeError) throw error;
      throw new ForgeError("transport");
    }
  }

  async function quotaState(snapshot: CredentialSnapshot, signal: AbortSignal) {
    const host = normalizeDestination(snapshot.origin);
    if (!host) throw new ForgeError("bad_request");
    const pinned = bind(snapshot, host);
    const effect = Effect.gen(function* () {
      const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
      const primary = yield* instance.quota.snapshot(host);
      const backoffRetryAt = yield* limits.check({ provider: SourceControlProviderKind.make("github"), host }).pipe(
        Effect.as(null as number | null),
        Effect.catchTag("SourceControlRateLimitPausedError", (error) => Effect.succeed(error.retryAt)),
      );
      return { primary, backoffRetryAt };
    }).pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint));
    try { return await runtime.run(effect, { signal, credential: requestCredential(snapshot) }); }
    catch { throw new ForgeError(signal.aborted ? "cancelled" : "transport"); }
  }
  return {
    kind: "github",
    quotaState,
    async pauseUpdates(snapshot, signal) {
      const state = await quotaState(snapshot, signal);
      const now = Date.now();
      const primary = state.primary.filter((entry) => entry.remaining < entry.limit * 0.1 && entry.resetAtMs > now && Number.isSafeInteger(entry.resetAtMs));
      const pauses: Pause[] = [];
      if (primary.length) pauses.push({ mechanism: "primary-quota-reserve", until: Math.max(...primary.map((entry) => entry.resetAtMs)) });
      if (state.backoffRetryAt !== null && Number.isSafeInteger(state.backoffRetryAt) && state.backoffRetryAt > now) pauses.push({ mechanism: "rate-limit-backoff", until: state.backoffRetryAt });
      return pauses;
    },
    async restorePauses(snapshot, pauses, signal) {
      const host = normalizeDestination(snapshot.origin);
      if (!host) throw new ForgeError("bad_request");
      const pinned = bind(snapshot, host);
      const effect = Effect.gen(function* () {
        const limits = yield* SourceControlRateLimit.SourceControlRateLimit;
        for (const pause of pauses) {
          if (pause.until <= Date.now()) continue;
          if (pause.mechanism === "primary-quota-reserve") yield* instance.quota.restore(host, pause.until);
          else yield* limits.restore({ provider: SourceControlProviderKind.make("github"), host, retryAt: pause.until });
        }
      }).pipe(Effect.provideService(SourceControlRateLimit.CredentialScope, pinned.credentialFingerprint));
      try { await runtime.run(effect, { signal, credential: requestCredential(snapshot) }); }
      catch { throw new ForgeError(signal.aborted ? "cancelled" : "transport"); }
    },
    async status(request, signal) {
      // Only the version is probed through the bounded process port. In particular, no
      // gh auth token/status or environment credential is consulted for this snapshot.
      const probe = Effect.gen(function* () {
        const host = yield* SourceControlHost;
        return yield* host.process.run({
          operation: "GitHub.discovery.version", command: "gh", args: ["--version"],
          cwd: request.cwd ?? process.cwd(), timeoutMs: 5_000, maxOutputBytes: 8_000,
          env: { GH_PROMPT_DISABLED: "1" },
        }).pipe(Effect.map((result) => ({ available: true, text: result.stdout })), Effect.orElseSucceed(() => ({ available: false, text: "" })));
      });
      let cli: { available: boolean; text: string };
      try { cli = await runtime.run(probe, { signal }); }
      catch { if (signal.aborted) throw new ForgeError("cancelled"); throw new ForgeError("transport"); }
      const match = /^gh version (\d+(?:\.\d+){1,3}(?:[-+][a-zA-Z0-9.-]+)?)(?:\s|$)/.exec(cli.text);
      let auth: "authenticated" | "unauthenticated" | "unknown" = "unknown";
      let account: string | null = null;
      let host: string | null = null;
      if (request.credential) {
        const snapshot = request.credential;
        const destination = normalizeDestination(snapshot.origin);
        if (!destination) throw new ForgeError("bad_request");
        host = destination;
        const key = { cwd: request.cwd ?? process.cwd(), host: destination, repository: "status/status", number: 1 };
        try {
          account = await read(pr.getViewer({ cwd: key.cwd, host: destination }), key, snapshot, signal,
            (error) => error.reason === "rate-limited" ? new ForgeError("rate_limited", error.retryAt) : new ForgeError(error.reason === "unauthenticated" ? "unavailable" : "transport"));
          auth = "authenticated";
        } catch (error) {
          if (error instanceof ForgeError && error.code === "cancelled") throw error;
          if (error instanceof ForgeError && (error.code === "bad_request" || error.code === "rate_limited")) throw error;
          if (error instanceof ForgeError && error.code === "unavailable") auth = "unauthenticated";
        }
      }
      return {
        kind: "github", label: "GitHub", executable: "gh",
        status: cli.available || auth === "authenticated" ? "available" : "missing",
        version: match?.[1] ?? null,
        installHint: "Install GitHub CLI from https://cli.github.com/.", detail: null,
        auth: { status: auth, account, host, detail: null },
      };
    },
    async getPullRequest(key, credential, signal) {
      const result = await read(summary(key), key, credential, signal);
      verifyUrl(key, result.url);
      return toSummary(key, result, new Date().toISOString());
    },
    async getPullRequestDetail(key, credential, signal) {
      const result = await read(pr.getChangeRequest(key), key, credential, signal);
      verifyUrl(key, result.url);
      return toDetail(key, result, new Date().toISOString());
    },
    async getPullRequestActivity(key, credential, signal) {
      const [activity, viewer] = await Promise.all([
        read(pr.getChangeRequestActivity(key), key, credential, signal),
        read(pr.getViewer(key), key, credential, signal),
      ]);
      return {
        comments: activity.comments.map((comment) => ({
          id: comment.id, kind: comment.kind, author: comment.author === null ? null : {
            login: comment.author.login, name: comment.author.name, avatarUrl: comment.author.avatarUrl,
            ...(comment.author.isBot === undefined ? {} : { isBot: comment.author.isBot }),
          }, body: comment.body,
          createdAt: comment.createdAt, editedAt: comment.editedAt ?? null,
          url: comment.url, path: comment.path, reviewState: comment.reviewState,
        })),
        commentsTruncated: activity.commentsTruncated,
        reviewThreadsTruncated: activity.reviewThreadsTruncated ?? false,
        viewer,
      };
    },
  };
};
