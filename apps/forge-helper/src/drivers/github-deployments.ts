import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import type { RestCall } from "./github-rerun.ts";

type Target = { number: number; headBranch: string; headRepository: string };
type Context = { host: string; repository: string; headSha: string; target: Target | null };
type RecordValue = Record<string, unknown>;
const LIMIT = 30;
const object = (value: unknown): value is RecordValue => typeof value === "object" && value !== null && !Array.isArray(value);
const id = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value > 0;
const text = (value: unknown): value is string => typeof value === "string" && value.length > 0 && Buffer.byteLength(value, "utf8") <= 256 && value.trim() === value && !/\p{Cc}/u.test(value);
const repoPath = (repository: string): string | null => {
  const parts = repository.split("/");
  return parts.length === 2 && parts.every((part) => /^[A-Za-z0-9_.-]+$/u.test(part) && part !== "." && part !== "..") ? `repos/${parts.map(encodeURIComponent).join("/")}` : null;
};
const secureUrl = (value: unknown): string | null => {
  if (typeof value !== "string" || value.length > 2048) return null;
  try { const url = new URL(value); return url.protocol === "https:" && !url.username && !url.password ? url.href : null; } catch { return null; }
};
function body(response: { status: number; body: string; truncated: boolean; invalidUtf8: boolean }): unknown {
  if (response.status !== 200 || response.truncated || response.invalidUtf8 || response.body.length > 2_000_000) throw new Error("invalid response");
  return JSON.parse(response.body) as unknown;
}
function belongs(run: unknown, input: Context, runId?: number): boolean {
  const target = input.target;
  if (target === null) return false;
  if (!object(run) || !id(run.id) || (runId !== undefined && run.id !== runId) || run.head_sha !== input.headSha || run.status !== "waiting" || !object(run.repository) || typeof run.repository.full_name !== "string" || run.repository.full_name.toLowerCase() !== input.repository.toLowerCase() || !object(run.head_repository) || typeof run.head_repository.full_name !== "string" || run.head_repository.full_name.toLowerCase() !== target.headRepository.toLowerCase() || run.head_branch !== target.headBranch || !Array.isArray(run.pull_requests)) return false;
  if (!["push", "pull_request", "pull_request_target"].includes(run.event as string)) return false;
  return run.event === "push" || run.pull_requests.length === 0 || run.pull_requests.some((pr) => object(pr) && pr.number === target.number);
}
function pending(value: unknown, allowTruncation = false): { reviews: Array<{ id: number; name: string; canApprove: boolean }>; truncated: boolean } {
  if (!Array.isArray(value) || (!allowTruncation && value.length > LIMIT)) throw new Error("invalid pending reviews");
  const seen = new Set<number>();
  return { truncated: value.length > LIMIT, reviews: value.slice(0, LIMIT).map((entry) => {
    if (!object(entry) || !object(entry.environment) || !id(entry.environment.id) || !text(entry.environment.name) || typeof entry.current_user_can_approve !== "boolean") throw new Error("invalid pending review");
    if (seen.has(entry.environment.id)) throw new Error("duplicate pending environment");
    seen.add(entry.environment.id);
    return { id: entry.environment.id, name: entry.environment.name, canApprove: entry.current_user_can_approve };
  }) };
}

/** Read only deployments and waiting runs pinned to the pull request's head. */
export function readDeployments(rest: RestCall, input: Context) {
  return Effect.gen(function* () {
    const prefix = repoPath(input.repository);
    if (prefix === null || !/^[0-9a-f]{40,64}$/iu.test(input.headSha)) throw new Error("invalid request");
    const deploymentsRaw = body(yield* rest({ host: input.host, operation: "readDeployments", method: "GET", path: `${prefix}/deployments?sha=${encodeURIComponent(input.headSha)}&per_page=${LIMIT + 1}`, maxResponseBytes: 2_000_000 }));
    if (!Array.isArray(deploymentsRaw)) throw new Error("invalid deployments");
    const deployments: Array<{ id: number; environment: string; state: string | null; environmentUrl: string | null }> = [];
    const seenDeployments = new Set<number>();
    for (const entry of deploymentsRaw.slice(0, LIMIT)) {
      if (!object(entry) || !id(entry.id) || entry.sha !== input.headSha || !text(entry.environment)) throw new Error("invalid deployment");
      if (seenDeployments.has(entry.id)) throw new Error("duplicate deployment");
      seenDeployments.add(entry.id);
      const statuses = body(yield* rest({ host: input.host, operation: "readDeploymentStatus", method: "GET", path: `${prefix}/deployments/${entry.id}/statuses?per_page=1`, maxResponseBytes: 256_000 }));
      if (!Array.isArray(statuses) || statuses.length > 1 || (statuses.length && (!object(statuses[0]) || !text(statuses[0].state)))) throw new Error("invalid deployment status");
      const status = statuses[0];
      deployments.push({ id: entry.id, environment: entry.environment, state: object(status) && typeof status.state === "string" ? status.state : null, environmentUrl: object(status) ? secureUrl(status.environment_url) : null });
    }
    const result = body(yield* rest({ host: input.host, operation: "readWaitingRuns", method: "GET", path: `${prefix}/actions/runs?head_sha=${encodeURIComponent(input.headSha)}&status=waiting&per_page=${LIMIT + 1}`, maxResponseBytes: 2_000_000 }));
    if (!object(result) || !Array.isArray(result.workflow_runs) || !Number.isSafeInteger(result.total_count) || (result.total_count as number) < result.workflow_runs.length) throw new Error("invalid waiting runs");
    const pendingReviews: Array<{ runId: number; environments: Array<{ id: number; name: string }>; canApprove: boolean }> = [];
    let truncated = deploymentsRaw.length > LIMIT || result.workflow_runs.length > LIMIT || (result.total_count as number) > LIMIT || (input.target === null && (result.total_count as number) > 0);
    const seenRuns = new Set<number>();
    for (const run of result.workflow_runs.slice(0, LIMIT)) {
      if (!belongs(run, input) || !object(run) || !id(run.id)) { truncated = true; continue; }
      if (seenRuns.has(run.id)) { truncated = true; continue; }
      seenRuns.add(run.id);
      const reviews = pending(body(yield* rest({ host: input.host, operation: "readPendingDeployments", method: "GET", path: `${prefix}/actions/runs/${run.id}/pending_deployments`, maxResponseBytes: 256_000 })), true);
      if (reviews.truncated) { truncated = true; continue; }
      for (const review of reviews.reviews) {
        if (pendingReviews.length === LIMIT) { truncated = true; break; }
        pendingReviews.push({ runId: run.id, environments: [{ id: review.id, name: review.name }], canApprove: review.canApprove });
      }
    }
    return { headSha: input.headSha, deployments, pendingReviews, truncated };
  });
}

/** Freshly verify the run and each environment before one review mutation. */
export function reviewDeployment(rest: RestCall, input: Context & { runId: number; environmentIds: number[]; state: "approved" | "rejected"; comment: string }, verifyHead: () => Effect.Effect<boolean, unknown>) {
  return Effect.gen(function* () {
    const prefix = repoPath(input.repository);
    if (!prefix || !/^[0-9a-f]{40,64}$/iu.test(input.headSha) || !id(input.runId) || !Array.isArray(input.environmentIds) || input.environmentIds.length === 0 || input.environmentIds.length > LIMIT || !input.environmentIds.every(id) || new Set(input.environmentIds).size !== input.environmentIds.length || !["approved", "rejected"].includes(input.state) || typeof input.comment !== "string" || input.comment.length > 1024) return false;
    const path = `${prefix}/actions/runs/${input.runId}`;
    const fetchedRun = yield* Effect.result(rest({ host: input.host, operation: "readRunForDeploymentReview", method: "GET", path, maxResponseBytes: 256_000 }));
    if (Result.isFailure(fetchedRun)) return false;
    let run: unknown;
    try { run = body(fetchedRun.success); } catch { return false; }
    if (!belongs(run, input, input.runId)) return false;
    const fetchedReviews = yield* Effect.result(rest({ host: input.host, operation: "readPendingDeploymentReview", method: "GET", path: `${path}/pending_deployments`, maxResponseBytes: 256_000 }));
    if (Result.isFailure(fetchedReviews)) return false;
    let reviews: ReturnType<typeof pending>;
    try { reviews = pending(body(fetchedReviews.success)); } catch { return false; }
    if (!input.environmentIds.every((environmentId) => reviews.reviews.some((review) => review.id === environmentId && review.canApprove))) return false;
    const freshHead = yield* Effect.result(verifyHead());
    if (Result.isFailure(freshHead) || !freshHead.success) return false;
    const outcome = yield* Effect.result(rest({ host: input.host, operation: "reviewPendingDeployment", method: "POST", path: `${path}/pending_deployments`, body: { environment_ids: input.environmentIds, state: input.state, comment: input.comment } }));
    if (Result.isFailure(outcome)) return yield* Effect.fail("deployment_review_result_unknown" as const);
    let returned: unknown;
    try { returned = body(outcome.success); } catch { return yield* Effect.fail("deployment_review_result_unknown" as const); }
    if (!Array.isArray(returned) || returned.length === 0 || returned.length > LIMIT || returned.some((entry) => !object(entry) || !id(entry.id) || entry.sha !== input.headSha)) return yield* Effect.fail("deployment_review_result_unknown" as const);
    return true;
  });
}
