// Re-run the failed GitHub Actions jobs of a pull request's head (T3 Code GitHubPullRequestApi.ts:3101,
// Orca rerun-pr-checks.ts:79-103). GOAT 2-owned: it uses the vendored GitHubRest client the driver already
// holds, so the pinned v1 provider stays verbatim.
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import type { GitHubRestInput, GitHubRestResponse } from "../../v1/packages/source-control-github/src/server/GitHubRest.ts";

/** Conclusions GitHub can re-run with "Re-run failed jobs". */
const RERUNNABLE = new Set(["failure", "timed_out", "cancelled", "startup_failure"]);
/** Workflow runs read for one head: three pages of 100. */
const PAGE_LIMIT = 3;

export type RestCall = (input: GitHubRestInput) => Effect.Effect<GitHubRestResponse, unknown>;

export interface RerunOutcome {
  /** Runs GitHub accepted for a re-run of their failed jobs. */
  readonly rerun: number;
  /** Runs whose re-run request failed. */
  readonly failed: number;
  /** Whether a failed request was refused for lack of permission (403/404). */
  readonly refused: boolean;
}

function repositoryPath(repository: string): string | null {
  const parts = repository.split("/");
  if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..")) return null;
  return parts.map(encodeURIComponent).join("/");
}

function parseRuns(body: string, headSha: string): { ids: number[]; count: number } | null {
  let parsed: unknown;
  try { parsed = JSON.parse(body); } catch { return null; }
  const runs = (parsed as { workflow_runs?: unknown })?.workflow_runs;
  if (!Array.isArray(runs)) return null;
  const ids: number[] = [];
  for (const run of runs) {
    if (typeof run !== "object" || run === null) return null;
    const { id, head_sha: sha, status, conclusion } = run as Record<string, unknown>;
    if (!Number.isSafeInteger(id) || (id as number) <= 0) return null;
    if (sha === headSha && status === "completed" && typeof conclusion === "string" && RERUNNABLE.has(conclusion)) ids.push(id as number);
  }
  return { ids, count: runs.length };
}

/** Failed workflow runs of exactly this head. A malformed reply fails the whole read. */
export function failedRunIds(rest: RestCall, input: { host: string; repository: string; headSha: string }) {
  return Effect.gen(function* () {
    const path = repositoryPath(input.repository);
    if (path === null || !/^[0-9a-f]{40}$/u.test(input.headSha)) return yield* Effect.fail("bad_request" as const);
    const ids: number[] = [];
    for (let page = 1; page <= PAGE_LIMIT; page++) {
      const response = yield* rest({ host: input.host, operation: "listFailedWorkflowRuns", method: "GET",
        path: "repos/" + path + "/actions/runs?head_sha=" + input.headSha + "&status=completed&per_page=100&page=" + page });
      const runs = response.truncated ? null : parseRuns(response.body, input.headSha);
      if (runs === null) return yield* Effect.fail("transport" as const);
      ids.push(...runs.ids);
      if (runs.count < 100) break;
    }
    return [...new Set(ids)];
  });
}

/** Ask GitHub to re-run the failed jobs of every failed run on the head, one at a time. */
export function rerunFailedChecks(rest: RestCall, input: { host: string; repository: string; headSha: string }) {
  return Effect.gen(function* () {
    const ids = yield* failedRunIds(rest, input);
    const path = repositoryPath(input.repository)!;
    let rerun = 0;
    let failed = 0;
    let refused = false;
    for (const id of ids) {
      const outcome = yield* Effect.result(rest({ host: input.host, operation: "rerunFailedWorkflowJobs", method: "POST",
        path: "repos/" + path + "/actions/runs/" + id + "/rerun-failed-jobs" }));
      if (Result.isSuccess(outcome) && outcome.success.status >= 200 && outcome.success.status < 300) rerun++;
      else {
        failed++;
        const status = Result.isSuccess(outcome) ? outcome.success.status : (outcome.failure as { status?: unknown })?.status;
        const tag = Result.isSuccess(outcome) ? undefined : (outcome.failure as { _tag?: unknown })?._tag;
        if (status === 403 || status === 404 || tag === "GitHubApiNotFoundError" || tag === "GitHubApiAuthenticationError") refused = true;
      }
    }
    return { rerun, failed, refused } satisfies RerunOutcome;
  });
}
