// Re-run all completed GitHub Actions runs behind a pull request’s checks.
// Adapted from the GOAT 2 failed-checks driver with the same admission checks.
//
// Candidates come from the pull request's checks (their Actions URLs). Those come from the head
// commit's check rollup, which can also hold other pull requests' or other events' runs on that commit, so
// each run is read again and re-run only when it belongs to this pull request: its event is pull_request,
// pull_request_target or push, it ran on this pull request's head branch in its head repository, a
// pull_request run that names pull requests names this one, and it is still on the head the caller saw,
// completed. Anything else is skipped.
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import type { GitHubRestInput, GitHubRestResponse } from "../../../../packages/v1/source-control-github/src/server/GitHubRest.ts";

/** Workflow runs re-run in one request. */
export const RUN_LIMIT = 50;

export type RestCall = (input: GitHubRestInput) => Effect.Effect<GitHubRestResponse, unknown>;

export interface RerunOutcome {
  /** Runs GitHub accepted for a re-run. */
  readonly rerun: number;
  /** Runs whose re-run request failed. */
  readonly failed: number;
  /** Runs skipped: not this pull request's, no longer on the head, or still running. */
  readonly skipped: number;
  /** Whether a failed request was refused for lack of permission (403/404). */
  readonly refused: boolean;
  /** A sent POST may have succeeded without a definitive reply. */
  readonly unknown?: true;
}

function repositoryParts(repository: string): [string, string] | null {
  const [owner, name, ...rest] = repository.split("/");
  if (owner === undefined || name === undefined || rest.length > 0) return null;
  const safe = (part: string) => /^[A-Za-z0-9_.-]+$/u.test(part) && part !== "." && part !== "..";
  return safe(owner) && safe(name) ? [owner, name] : null;
}

/** Workflow run ids behind the pull request's checks: Actions URLs of this host and repository only. */
export function allCheckRunIds(checks: ReadonlyArray<{ readonly status: string; readonly url?: string | null | undefined }>,
  host: string, repository: string): { ids: number[]; truncated: boolean } {
  const repo = repositoryParts(repository);
  if (repo === null) return { ids: [], truncated: false };
  const ids = new Set<number>();
  for (const check of checks) {
    if (typeof check.url !== "string") continue;
    let url: URL;
    try { url = new URL(check.url); } catch { continue; }
    if (url.protocol !== "https:" || url.host.toLowerCase() !== host.toLowerCase() || url.username || url.password) continue;
    const [, owner, name, run] = /^\/([^/]+)\/([^/]+)\/actions\/runs\/([1-9][0-9]{0,15})(?:\/job\/[1-9][0-9]{0,15})?\/?$/u.exec(url.pathname) ?? [];
    if (owner?.toLowerCase() !== repo[0].toLowerCase() || name?.toLowerCase() !== repo[1].toLowerCase() || run === undefined) continue;
    const id = Number(run);
    if (Number.isSafeInteger(id)) ids.add(id);
  }
  const all = [...ids];
  return { ids: all.slice(0, RUN_LIMIT), truncated: all.length > RUN_LIMIT };
}

interface RunFacts {
  readonly id: number;
  readonly repository: string;
  readonly headSha: string;
  readonly status: string;
  readonly conclusion: string | null;
  readonly event: string;
  readonly headBranch: string | null;
  readonly headRepository: string | null;
  readonly pullRequests: ReadonlyArray<number>;
}

function parseRun(body: string): RunFacts | null {
  let run: unknown;
  try { run = JSON.parse(body); } catch { return null; }
  if (typeof run !== "object" || run === null) return null;
  const { id, repository, head_sha: headSha, status, conclusion, event, head_branch: headBranch, head_repository: repo, pull_requests: prs } = run as Record<string, unknown>;
  const repositoryName = typeof repository === "object" && repository !== null ? (repository as { full_name?: unknown }).full_name : null;
  if (typeof id !== "number" || !Number.isSafeInteger(id) || id <= 0 || typeof repositoryName !== "string") return null;
  if (typeof headSha !== "string" || typeof status !== "string" || typeof event !== "string" ||
      (conclusion !== null && typeof conclusion !== "string") || (headBranch !== null && typeof headBranch !== "string") ||
      !Array.isArray(prs)) return null;
  const fullName = typeof repo === "object" && repo !== null ? (repo as { full_name?: unknown }).full_name : null;
  const pullRequests: number[] = [];
  for (const pr of prs) {
    const number = typeof pr === "object" && pr !== null ? (pr as { number?: unknown }).number : undefined;
    if (!Number.isSafeInteger(number)) return null;
    pullRequests.push(number as number);
  }
  return { id, repository: repositoryName, headSha, status, conclusion, event, headBranch, headRepository: typeof fullName === "string" ? fullName : null, pullRequests };
}

/** The pull request a re-run must belong to. */
export interface RerunTarget {
  readonly number: number;
  readonly headBranch: string;
  /** owner/name of the head repository (the fork for a cross-repository pull request). */
  readonly headRepository: string;
}

function belongs(run: RunFacts, target: RerunTarget): boolean {
  if (run.headBranch !== target.headBranch || run.headRepository?.toLowerCase() !== target.headRepository.toLowerCase()) return false;
  if (run.event === "push") return true;
  if (run.event !== "pull_request" && run.event !== "pull_request_target") return false;
  // GitHub leaves the list empty for runs from forks; branch and head repository bind those.
  return run.pullRequests.length === 0 || run.pullRequests.includes(target.number);
}

/** Re-run, one at a time, each run that is still on 'headSha' and completed. */
export function rerunAllChecks(rest: RestCall, input: { host: string; repository: string; headSha: string; runIds: ReadonlyArray<number>; target: RerunTarget }) {
  return Effect.gen(function* () {
    const repo = repositoryParts(input.repository);
    if (repo === null || !/^[0-9a-f]{40}$/u.test(input.headSha)) return yield* Effect.fail("bad_request" as const);
    const path = "repos/" + repo.map(encodeURIComponent).join("/") + "/actions/runs/";
    let rerun = 0, failed = 0, skipped = 0, refused = false, unknown = false;
    for (const id of input.runIds.slice(0, RUN_LIMIT)) {
      const read = yield* Effect.result(rest({ host: input.host, operation: "readWorkflowRun", method: "GET", path: path + id }));
      const run = Result.isSuccess(read) && !read.success.truncated && !read.success.invalidUtf8 && read.success.status >= 200 && read.success.status < 300 ? parseRun(read.success.body) : null;
      if (run === null) {
        if (rerun > 0) { failed++; break; }
        return yield* Effect.fail("transport" as const);
      }
      if (run.id !== id || run.repository.toLowerCase() !== input.repository.toLowerCase() || !belongs(run, input.target) || run.headSha !== input.headSha || run.status !== "completed" || run.conclusion === null) { skipped++; continue; }
      const outcome = yield* Effect.result(rest({ host: input.host, operation: "rerunWorkflow", method: "POST", path: path + id + "/rerun" }));
      if (Result.isSuccess(outcome) && outcome.success.status >= 200 && outcome.success.status < 300) rerun++;
      else {
        failed++;
        const status = Result.isSuccess(outcome) ? outcome.success.status : (outcome.failure as { status?: unknown })?.status;
        const tag = Result.isSuccess(outcome) ? undefined : (outcome.failure as { _tag?: unknown })?._tag;
        if (status === 403 || status === 404 || tag === "GitHubApiNotFoundError" || tag === "GitHubApiAuthenticationError") refused = true;
        else { unknown = true; break; }
      }
    }
    return { rerun, failed, skipped, refused, ...(unknown ? { unknown: true as const } : {}) } satisfies RerunOutcome;
  });
}
