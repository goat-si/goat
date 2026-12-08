import { SourceControlProviderKind } from "@goat/contracts";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Ref from "effect/Ref";

import * as SourceControlRateLimit from "@goat/source-control-core/server/SourceControlRateLimit";

const RESERVE_RATIO = 0.1;

type GitHubQuotaResource = string;

interface QuotaSnapshot {
  readonly limit: number;
  readonly remaining: number;
  readonly resetAtMs: number;
  /** Restored from the host after a restart, not observed: any real observation replaces it. */
  readonly restored?: boolean;
}
export interface GitHubQuotaState extends QuotaSnapshot { readonly resource: string }
export interface GitHubQuotaBalance { readonly limit: number; readonly remaining: number; readonly resetAtMs: number }

function quotaFromHeaders(
  headers: Readonly<Record<string, string | undefined>>,
): (QuotaSnapshot & { readonly resource: GitHubQuotaResource }) | null {
  const resource = headers["x-ratelimit-resource"]?.trim();
  const limit = Number(headers["x-ratelimit-limit"]);
  const remaining = Number(headers["x-ratelimit-remaining"]);
  const reset = Number(headers["x-ratelimit-reset"]);
  if (
    !resource || !["core", "graphql", "search", "code_search"].includes(resource) ||
    !Number.isFinite(limit) ||
    limit <= 0 ||
    !Number.isFinite(remaining) ||
    remaining < 0 ||
    !Number.isFinite(reset)
  ) {
    return null;
  }
  return { resource, limit, remaining, resetAtMs: reset * 1_000 };
}

/** Local debits would drift: 304s and requests that never reach GitHub spend nothing. */
export class GitHubQuota extends Context.Service<
  GitHubQuota,
  {
    readonly admit: (
      host: string,
      resource: GitHubQuotaResource,
      options?: { readonly allowReserve: boolean },
    ) => Effect.Effect<void, SourceControlRateLimit.SourceControlRateLimitPausedError>;
    readonly observe: (
      host: string,
      headers: Readonly<Record<string, string | undefined>>,
    ) => Effect.Effect<void>;
    /** Value-free state for the current credential scope; restart persistence is host-owned. */
    readonly snapshot: (host: string) => Effect.Effect<ReadonlyArray<GitHubQuotaState>>;
    readonly restore: (host: string, until: number, resource?: string) => Effect.Effect<void>;
    /** GitHub's own current balance (the free rate_limit answer): it replaces what was kept. */
    readonly refresh: (host: string, resource: "core" | "graphql", balance: GitHubQuotaBalance) => Effect.Effect<void>;
  }
>()("@goat/source-control-github/server/GitHubQuota") {}

const make = Effect.gen(function* () {
  const snapshots = yield* Ref.make<ReadonlyMap<string, QuotaSnapshot>>(new Map());
  const keyOf = (host: string, resource: string, scope: string) =>
    `${host.trim().toLowerCase()}\0${resource}\0${scope}`;

  const admit: GitHubQuota["Service"]["admit"] = Effect.fn("GitHubQuota.admit")(
    function* (host, resource, options) {
      const now = yield* Clock.currentTimeMillis;
      const key = keyOf(host, resource, yield* SourceControlRateLimit.CredentialScope);
      const snapshot = (yield* Ref.get(snapshots)).get(key);
      if (snapshot === undefined || snapshot.resetAtMs <= now) return;
      const floor = options?.allowReserve === true ? 1 : snapshot.limit * RESERVE_RATIO;
      if (snapshot.remaining >= floor) return;
      return yield* new SourceControlRateLimit.SourceControlRateLimitPausedError({
        provider: SourceControlProviderKind.make("github"),
        host: host.trim().toLowerCase(),
        retryAt: snapshot.resetAtMs,
      });
    },
  );

  const observe: GitHubQuota["Service"]["observe"] = Effect.fn("GitHubQuota.observe")(
    function* (host, headers) {
      const quota = quotaFromHeaders(headers);
      if (quota === null) return;
      const key = keyOf(host, quota.resource, yield* SourceControlRateLimit.CredentialScope);
      yield* Ref.update(snapshots, (current) => {
        const previous = current.get(key);
        // Regional responses can increase the balance within a window. A restored reserve is a
        // stand-in until GitHub answers, so any real observation replaces it.
        if (previous !== undefined && previous.restored !== true && quota.resetAtMs < previous.resetAtMs) return current;
        const next = new Map(current);
        next.set(key, {
          limit: quota.limit,
          remaining: quota.remaining,
          resetAtMs: quota.resetAtMs,
        });
        return next;
      });
    },
  );

  const snapshot: GitHubQuota["Service"]["snapshot"] = Effect.fn("GitHubQuota.snapshot")(function* (host) {
    const scope = yield* SourceControlRateLimit.CredentialScope;
    const prefix = `${host.trim().toLowerCase()}\0`;
    const suffix = `\0${scope}`;
    return [...(yield* Ref.get(snapshots))].flatMap(([key, value]) => {
      if (!key.startsWith(prefix) || !key.endsWith(suffix)) return [];
      const resource = key.slice(prefix.length, key.length - suffix.length);
      // These are the resources this helper reads. Do not export arbitrary response
      // header text through the value-free recovery seam.
      return ["core", "graphql", "search", "code_search"].includes(resource) ? [{ resource, ...value }] : [];
    }).sort((a, b) => a.resource.localeCompare(b.resource));
  });
  // Older recovery packets lack a resource and restore core and GraphQL conservatively.
  // New packets restore only the indicated bounded resource.
  // A balance this process observed on GitHub (still in its window) wins over a restored one.
  const restore: GitHubQuota["Service"]["restore"] = Effect.fn("GitHubQuota.restore")(function* (host, until, selectedResource) {
    const scope = yield* SourceControlRateLimit.CredentialScope;
    const now = yield* Clock.currentTimeMillis;
    yield* Ref.update(snapshots, (current) => {
      const next = new Map(current);
      for (const resource of selectedResource ? [selectedResource] : ["core", "graphql"]) {
        const key = keyOf(host, resource, scope);
        const previous = current.get(key);
        if (previous === undefined || previous.restored === true || previous.resetAtMs <= now) {
          next.set(key, { limit: 1, remaining: 0, resetAtMs: Math.max(until, previous?.resetAtMs ?? 0), restored: true });
        }
      }
      return next;
    });
  });
  const refresh: GitHubQuota["Service"]["refresh"] = Effect.fn("GitHubQuota.refresh")(function* (host, resource, balance) {
    const scope = yield* SourceControlRateLimit.CredentialScope;
    yield* Ref.update(snapshots, (current) => {
      const next = new Map(current);
      next.set(keyOf(host, resource, scope), { limit: balance.limit, remaining: balance.remaining, resetAtMs: balance.resetAtMs });
      return next;
    });
  });
  return GitHubQuota.of({ admit, observe, snapshot, restore, refresh });
});

export const layer = Layer.effect(GitHubQuota, make);
