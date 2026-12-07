import { ForgeError } from "../protocol.ts";

type Response = { status: number; body: string; truncated?: boolean; invalidUtf8?: boolean };
type Rest = (path: string) => Promise<Response>;
export interface WorkflowRun {
  id: number; name: string; runNumber: number; attempt: number; status: string;
  conclusion: string | null; event: string; startedAt: string | null; updatedAt: string | null; url: string | null;
}
export interface WorkflowJob {
  id: number; name: string; status: string; conclusion: string | null; startedAt: string | null; completedAt: string | null;
}
const record = (value: unknown): Record<string, unknown> | null => value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : null;
const text = (value: unknown): string => { if (typeof value !== "string" || !value) throw new ForgeError("transport"); return value.slice(0, 512); };
const nullable = (value: unknown): string | null => { if (value === null) return null; return text(value); };
const positive = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value > 0;
function prefix(repository: string): string {
  const parts = repository.split("/");
  if (parts.length !== 2 || parts.some((p) => !/^[A-Za-z0-9_.-]+$/u.test(p) || p === "." || p === "..")) throw new ForgeError("bad_request");
  return `repos/${parts.map(encodeURIComponent).join("/")}/actions/runs`;
}
function json(response: Response): Record<string, unknown> {
  if (response.status !== 200 || response.truncated || response.invalidUtf8 || response.body.length > 2_000_000) throw new ForgeError("transport");
  try { const result = record(JSON.parse(response.body)); if (result) return result; } catch { /* invalid response */ }
  throw new ForgeError("transport");
}
function safeUrl(raw: unknown, host: string, repository: string, id: number): string | null {
  if (typeof raw !== "string" || raw.length > 2048) return null;
  try {
    const url = new URL(raw);
    const path = `/${repository}/actions/runs/${id}`.toLowerCase();
    return url.protocol === "https:" && url.host.toLowerCase() === host.toLowerCase() && !url.username && !url.password && !url.search && !url.hash && url.pathname.toLowerCase().replace(/\/$/u, "") === path ? url.href : null;
  } catch { return null; }
}
export async function readWorkflowRuns(input: { repository: string; headSha: string; host: string; rest: Rest }): Promise<{ runs: WorkflowRun[]; truncated: boolean }> {
  const path = `${prefix(input.repository)}?head_sha=${encodeURIComponent(input.headSha)}&per_page=30`;
  if (!input.headSha || input.headSha.length > 64) throw new ForgeError("bad_request");
  const data = json(await input.rest(path));
  if (!Array.isArray(data.workflow_runs) || !Number.isSafeInteger(data.total_count) || (data.total_count as number) < 0) throw new ForgeError("transport");
  const runs = data.workflow_runs.slice(0, 30).flatMap((value: unknown) => {
    const run = record(value), repo = record(run?.repository);
    if (!run || !positive(run.id) || run.head_sha !== input.headSha || typeof repo?.full_name !== "string" || repo.full_name.toLowerCase() !== input.repository.toLowerCase()) return [];
    if (!positive(run.run_number) || run.run_number > 0xffffffff || !positive(run.run_attempt) || run.run_attempt > 0xffffffff) throw new ForgeError("transport");
    return [{ id: run.id, name: text(run.name), runNumber: run.run_number, attempt: run.run_attempt,
      status: text(run.status), conclusion: nullable(run.conclusion), event: text(run.event), startedAt: nullable(run.run_started_at), updatedAt: nullable(run.updated_at), url: safeUrl(run.html_url, input.host, input.repository, run.id) }];
  });
  return { runs, truncated: (data.total_count as number) > 30 || data.workflow_runs.length > 30 };
}
export async function readWorkflowJobs(input: { repository: string; headSha: string; runId: number; rest: Rest }): Promise<{ jobs: WorkflowJob[]; truncated: boolean }> {
  if (!positive(input.runId)) throw new ForgeError("bad_request");
  const path = `${prefix(input.repository)}/${input.runId}`;
  const run = json(await input.rest(path));
  const repo = record(run.repository);
  if (run.head_sha !== input.headSha || typeof repo?.full_name !== "string" || repo.full_name.toLowerCase() !== input.repository.toLowerCase()) throw new ForgeError("not_found");
  const data = json(await input.rest(`${path}/jobs?per_page=50`));
  if (!Array.isArray(data.jobs) || !Number.isSafeInteger(data.total_count) || (data.total_count as number) < 0) throw new ForgeError("transport");
  const jobs = data.jobs.slice(0, 50).flatMap((value: unknown) => {
    const job = record(value);
    if (!job || !positive(job.id) || job.run_id !== input.runId || job.head_sha !== input.headSha) return [];
    return [{ id: job.id, name: text(job.name), status: text(job.status), conclusion: nullable(job.conclusion), startedAt: nullable(job.started_at), completedAt: nullable(job.completed_at) }];
  });
  return { jobs, truncated: (data.total_count as number) > 50 || data.jobs.length > 50 };
}
