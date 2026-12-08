import { prReaders } from "./pr-reads.ts";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import { driver } from "../../../../packages/v1/source-control-forgejo/src/server/driver.ts";
import * as ForgejoCli from "../../../../packages/v1/source-control-forgejo/src/server/ForgejoCli.ts";
import { forgejoChangeRequest } from "../../../../packages/v1/source-control-forgejo/src/server/forgejoPullRequestJson.ts";
import { withOwnServices } from "../../../../packages/v1/source-control-core/src/server/driver.ts";
import { ForgeError, type CredentialSnapshot, type PullRequestKey } from "../protocol.ts";
import { toDetail, toSummary } from "./mapping.ts";
import { requestCredential } from "./runtime.ts";
import type { ProviderAdapterFactory } from "./types.ts";
import { runProviderWrite } from "./provider-writes.ts";
import { findBranchPullRequests, headQueryBranch, type GiteaGet } from "./gitea-branch.ts";
import { excludeSeenAtBoundary, listCursorAt } from "../list-cursor.ts";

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
  // Branch lookup reads raw pages; ForgejoCli.api still admits only the call's snapshot (ForgejoCli.ts:723).
  const cli = await runtime.build(withOwnServices(Effect.gen(function* () { return yield* ForgejoCli.ForgejoCli; }), ForgejoCli.layer));
  const execute = async <A>(effect: Effect.Effect<A, { readonly reason?: string; readonly retryAt?: number | undefined }>, credential: CredentialSnapshot, signal: AbortSignal, noWriteReplay = false, list = false): Promise<A> => {
    if (signal.aborted) throw new ForgeError("cancelled");
    try {
      const result = await runtime.run(Effect.result(effect), { signal, credential: requestCredential(credential), noWriteReplay });
      if (Result.isFailure(result)) {
        const reason = result.failure.reason;
        if (reason === "rate-limited") throw new ForgeError("rate_limited", result.failure.retryAt);
        if (list && (reason === "unauthenticated" || reason === "forbidden")) throw new ForgeError(reason);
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
  // One admitted GET per page for the branch lookup, with ForgejoCli's fixed failure reasons.
  const pageReader = (key: { readonly cwd: string; readonly host: string; readonly repository: string }, credential: CredentialSnapshot, signal: AbortSignal): GiteaGet => async (path) => {
    if (signal.aborted) throw new ForgeError("cancelled");
    try {
      const result = await runtime.run(Effect.result(cli.api({ cwd: key.cwd, host: key.host, repository: key.repository, path })), { signal, credential: requestCredential(credential) });
      if (Result.isFailure(result)) {
        const reason = result.failure.reason;
        throw new ForgeError(reason === "rate-limit" ? "rate_limited" : reason === "not-found" ? "not_found"
          : reason === "authentication" ? "unauthenticated" : reason === "forbidden" ? "forbidden" : "transport");
      }
      if (result.success.stdoutTruncated) throw new ForgeError("transport");
      return { body: result.success.stdout, link: /^link:\s*(.*)$/im.exec(result.success.stderr)?.[1] };
    } catch (error) {
      if (signal.aborted) throw new ForgeError("cancelled");
      if (error instanceof ForgeError) throw error;
      throw new ForgeError("transport");
    }
  };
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
    async listPullRequests(key, credential, signal) {
      if (key.involvement === "assigned" || key.involvement === "mentions") throw new ForgeError("unavailable");
      admitted({ cwd: key.cwd, host: key.host, repository: key.repository, number: 1 }, credential);
      const syncedAt = new Date().toISOString();
      const row = (value: Parameters<typeof toSummary>[1]) => {
        const identity = { cwd: key.cwd, host: key.host, repository: key.repository, number: value.number };
        try { checkLink(identity, credential, value); return toSummary(identity, value, syncedAt); } catch { throw new ForgeError("transport"); }
      };
      const branch = headQueryBranch(key.query);
      if (branch !== undefined) {
        // Discovery of a branch's open pull requests (Orca client.ts:196-246); one page, no cursor.
        if (key.state !== "open" || key.involvement !== "all" || key.cursor !== undefined) throw new ForgeError("bad_request");
        const found = await findBranchPullRequests(pageReader(key, credential, signal), key.repository, branch);
        const items = found.pulls.slice(0, key.limit).map((pull) => row(forgejoChangeRequest(pull)));
        return { scopeId: key.scopeId, host: key.host, repository: key.repository, items,
          truncated: found.truncated || found.pulls.length > key.limit, continues: false };
      }
      // Forgejo lists can filter by author but not by search text or requested reviewer: refuse
      // those rather than return rows that do not match (ForgejoPullRequestProvider.ts:295-354).
      if (key.query !== undefined || key.involvement === "reviewing") throw new ForgeError("bad_request");
      const viewer = key.involvement === "authored" ? await execute(api.getViewer({ cwd: key.cwd, host: key.host }), credential, signal, false, true) : "";
      const page = await execute(api.listChangeRequests({ cwd: key.cwd, host: key.host, repository: key.repository,
        state: key.state, involvement: key.involvement, viewer, limit: key.limit,
        ...(key.involvement === "authored" ? { filters: { author: "@me" } } : {}),
        ...(key.cursor === undefined ? {} : { cursor: key.cursor }) }), credential, signal, false, true);
      const fetched = page.items.map(row);
      const items = excludeSeenAtBoundary(key.cursor, fetched);
      return { scopeId: key.scopeId, host: key.host, repository: key.repository, items,
        truncated: page.truncated, continues: page.continues,
        ...(page.continues && page.truncated && fetched.length ? { nextCursor: listCursorAt(key, fetched, page.cursorAdvance ?? items.length, page.resumeAfter) } : {}) };
    },
    async getPullRequestDetail(key, credential, signal) {
      admitted(key, credential);
      const value = await execute(api.getChangeRequest(key), credential, signal);
      try { checkLink(key, credential, value); return toDetail(key, value, new Date().toISOString()); } catch { throw new ForgeError("transport"); }
    },
  };
};
