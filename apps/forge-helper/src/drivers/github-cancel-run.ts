import * as Effect from "effect/Effect";
import type { RestCall } from "./github-rerun.ts";

/** Check the run's repository, head and state before issuing exactly one cancel request. */
export function cancelWorkflowRun(rest: RestCall, input: { host: string; repository: string; headSha: string; runId: number; target: { number: number; headBranch: string; headRepository: string } }) {
  return Effect.gen(function* () {
    const parts = input.repository.split("/");
    if (parts.length !== 2 || parts.some((part) => !/^[A-Za-z0-9_.-]+$/u.test(part) || part === "." || part === "..") || !/^[0-9a-f]{40,64}$/iu.test(input.headSha) || !Number.isSafeInteger(input.runId) || input.runId <= 0) return false;
    const path = `repos/${parts.map(encodeURIComponent).join("/")}/actions/runs/${input.runId}`;
    const response = yield* rest({ host: input.host, operation: "readWorkflowRunForCancel", method: "GET", path, maxResponseBytes: 256 * 1024 });
    let raw: unknown;
    try { raw = JSON.parse(response.body); } catch { return false; }
    if (response.status !== 200 || response.truncated || response.invalidUtf8 || !raw || typeof raw !== "object" || Array.isArray(raw)) return false;
    const run = raw as Record<string, unknown>;
    const repo = run.repository && typeof run.repository === "object" && !Array.isArray(run.repository) ? run.repository as Record<string, unknown> : null;
    const headRepo = run.head_repository && typeof run.head_repository === "object" && !Array.isArray(run.head_repository) ? run.head_repository as Record<string, unknown> : null;
    if (run.id !== input.runId || run.head_sha !== input.headSha || typeof repo?.full_name !== "string" || repo.full_name.toLowerCase() !== input.repository.toLowerCase() || (run.status !== "queued" && run.status !== "in_progress")) return false;
    if (run.head_branch !== input.target.headBranch || typeof headRepo?.full_name !== "string" || headRepo.full_name.toLowerCase() !== input.target.headRepository.toLowerCase() || !Array.isArray(run.pull_requests)) return false;
    if (run.event !== "push" && run.event !== "pull_request" && run.event !== "pull_request_target") return false;
    if (run.event !== "push" && run.pull_requests.length > 0 && !run.pull_requests.some((pr: unknown) => pr && typeof pr === "object" && "number" in pr && pr.number === input.target.number)) return false;
    const result = yield* rest({ host: input.host, operation: "cancelWorkflowRun", method: "POST", path: `${path}/cancel` });
    if (result.status !== 202) return yield* Effect.fail("cancel_result_unknown" as const);
    return true;
  });
}
