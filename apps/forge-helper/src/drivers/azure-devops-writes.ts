// Azure DevOps pull request writes on the snapshot-bound REST transport (plan:
// docs/design/forge-azure-devops.md section 5). T3 Code's AzureDevOpsPullRequestCli.ts:780-880
// @ 1516df5c74da (MIT, Copyright (c) 2026 T3 Tools Inc.) runs these as 'az repos pr update';
// here each is one repository-scoped REST call, never retried and never redirected.
import { ForgeError, type PullRequestKey } from "../protocol.ts";
import { WritePreconditionError, type WriteMethod } from "../pr-writes.ts";
import type { AzureDevOpsRepoRef } from "./azure-devops-ref.ts";
import { AzureRestError, azureRequest, type AzureCredential, type AzureRequestOptions, type AzureRoute } from "./azure-devops-rest.ts";
import { parseConnectionData, type AzureViewer } from "./azure-devops-pr-rest.ts";

const ACTIONS = ["merge", "close", "reopen", "ready", "draft"] as const;
const MERGE_METHODS = ["merge", "squash"] as const;
const VERDICTS = ["approve", "request-changes"] as const;
/** Azure reviewer votes: 10 approved, -5 waiting for the author (its request-changes). */
const VOTES: Readonly<Record<string, number>> = { approve: 10, "request-changes": -5 };

/** What this adapter can write. Azure states no per-user permission cheaply (T3 note); its 403 is final. */
export const AZURE_WRITE_CAPABILITIES = {
  diff: true, comment: true, actions: ACTIONS, mergeMethods: MERGE_METHODS, expectedHeadMergeMethods: MERGE_METHODS,
  search: false, reactions: false, viewedFiles: "environment",
  review: { inlineComment: false, reply: false, resolve: false, verdicts: VERDICTS },
  reviewers: { request: false, listCandidates: false }, edit: { changeRequest: true, comment: false },
} as const;
export const AZURE_VIEWER_PERMISSIONS = {
  actions: ACTIONS, comment: true, resolve: false, verdicts: VERDICTS, requestReviewers: false,
  labels: false, editChangeRequest: true, maintainerEdits: false,
};

export interface AzureWriteTarget {
  readonly ref: AzureDevOpsRepoRef;
  readonly credential: AzureCredential;
  readonly fetcher?: typeof fetch;
}

function failure(error: unknown): ForgeError {
  if (error instanceof ForgeError || error instanceof WritePreconditionError) throw error;
  if (!(error instanceof AzureRestError)) return new ForgeError("transport");
  if (error.code === "rate_limited") return new ForgeError("rate_limited", error.retryAt);
  return new ForgeError(error.code === "unauthenticated" ? "unavailable" : error.code === "not_found" ? "not_found" : "transport");
}

async function call(target: AzureWriteTarget, route: AzureRoute, options: AzureRequestOptions, signal: AbortSignal): Promise<unknown> {
  let text: string;
  try { text = await azureRequest(target.ref, target.credential, route, options, signal, target.fetcher); }
  catch (error) { if (signal.aborted) throw new ForgeError("cancelled"); throw failure(error); }
  try { return text ? JSON.parse(text) as unknown : null; } catch { throw new ForgeError("transport"); }
}

export async function azureViewer(target: AzureWriteTarget, signal: AbortSignal): Promise<AzureViewer> {
  const viewer = parseConnectionData(await call(target, { kind: "connectionData" }, {}, signal));
  if (viewer === null) throw new ForgeError("unavailable");
  return viewer;
}

const pullRequestPath = (ref: AzureDevOpsRepoRef, number: number) =>
  `/_apis/git/repositories/${encodeURIComponent(ref.repository)}/pullRequests/${number}`;

const write = (target: AzureWriteTarget, key: PullRequestKey, suffix: string, method: "POST" | "PATCH" | "PUT", body: object, signal: AbortSignal) =>
  call(target, { kind: "project", path: pullRequestPath(target.ref, key.number) + suffix }, { method, body: JSON.stringify(body), mutation: true }, signal);

/** The PR's current source commit and status, read right before a head-bound write. */
async function current(target: AzureWriteTarget, key: PullRequestKey, signal: AbortSignal): Promise<{ commit: string; status: string }> {
  const raw = await call(target, { kind: "project", path: pullRequestPath(target.ref, key.number) }, {}, signal) as
    { pullRequestId?: unknown; status?: unknown; lastMergeSourceCommit?: { commitId?: unknown } } | null;
  const commit = raw?.lastMergeSourceCommit?.commitId;
  if (raw?.pullRequestId !== key.number || typeof commit !== "string" || !/^[0-9a-f]{40,64}$/i.test(commit) || typeof raw.status !== "string") throw new ForgeError("transport");
  return { commit: commit.toLowerCase(), status: raw.status.toLowerCase() };
}

function sameHead(expected: unknown, actual: string): boolean {
  return typeof expected === "string" && /^[0-9a-f]{7,64}$/i.test(expected) && actual.startsWith(expected.toLowerCase());
}

/** One write; null when the method is answered elsewhere (capabilities, merge hold). */
export async function azureDirectWrite(method: WriteMethod, key: PullRequestKey, input: Record<string, unknown>, target: AzureWriteTarget, signal: AbortSignal): Promise<object | null> {
  switch (method) {
    case "pr.capabilities":
    case "pr.merge_hold":
      return null;
    case "pr.routing_identity": {
      const viewer = await azureViewer(target, signal);
      return { accountId: viewer.id, viewer: viewer.login };
    }
    case "pr.comment":
      await write(target, key, "/threads", "POST", { comments: [{ parentCommentId: 0, content: input.body, commentType: 1 }], status: "active" }, signal);
      return {};
    case "pr.update": {
      const body = { ...(input.title === undefined ? {} : { title: input.title }), ...(input.body === undefined ? {} : { description: input.body }) };
      if (Object.keys(body).length === 0 || input.maintainerCanModify !== undefined) throw new ForgeError("unavailable");
      await write(target, key, "", "PATCH", body, signal);
      return {};
    }
    case "pr.submit_review": {
      const verdict = String(input.verdict);
      if ((Array.isArray(input.comments) && input.comments.length > 0) || input.revision !== undefined) throw new WritePreconditionError();
      const vote = VOTES[verdict];
      // Resolve the viewer and head before anything is posted, so a refusal leaves nothing behind.
      const viewer = vote === undefined ? null : await azureViewer(target, signal);
      if (input.expectedHeadSha !== undefined && !sameHead(input.expectedHeadSha, (await current(target, key, signal)).commit)) throw new WritePreconditionError();
      if (typeof input.body === "string" && input.body.trim()) {
        await write(target, key, "/threads", "POST", { comments: [{ parentCommentId: 0, content: input.body, commentType: 1 }], status: "active" }, signal);
      } else if (vote === undefined) throw new ForgeError("bad_request");
      if (viewer !== null && vote !== undefined) await write(target, key, `/reviewers/${encodeURIComponent(viewer.id)}`, "PUT", { vote }, signal);
      return {};
    }
    case "pr.run_action": {
      const action = input.action;
      if (action === "merge") {
        const strategy = input.mergeMethod === "squash" ? "squash" : input.mergeMethod === "merge" ? "noFastForward" : null;
        if (strategy === null || typeof input.headSha !== "string") throw new WritePreconditionError();
        // Complete with the exact source commit the viewer saw; Azure refuses it once the source moved.
        const head = await current(target, key, signal);
        if (head.status !== "active" || !sameHead(input.headSha, head.commit)) throw new WritePreconditionError();
        await write(target, key, "", "PATCH", { status: "completed", lastMergeSourceCommit: { commitId: head.commit }, completionOptions: { mergeStrategy: strategy } }, signal);
        return {};
      }
      const patch = action === "close" ? { status: "abandoned" } : action === "reopen" ? { status: "active" }
        : action === "ready" ? { isDraft: false } : action === "draft" ? { isDraft: true } : null;
      if (patch === null || input.headSha !== undefined) throw new ForgeError("unavailable");
      await write(target, key, "", "PATCH", patch, signal);
      return {};
    }
    default:
      throw new ForgeError("unavailable");
  }
}
