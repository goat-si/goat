import { expect, test, vi } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { actOnJob, JobFeed, readCompleted, readJob, readPastJobs, type WireJob } from "./jobContract.ts";

const wire = (jobId: string, more: Partial<WireJob> = {}): WireJob => ({
  jobId, title: "Job", originClient: { key: "k", label: "Claude Code", kind: "claude_code" }, createdAt: "a", updatedAt: "b",
  totalThreads: 4, runningThreads: 1, needsYouThreads: 1, doneThreads: 2, failedThreads: 1, unreadThreads: 0, ...more,
});
const answering = (answer: object) => {
  const command = vi.fn(async (_frame: object, _key?: string, _options?: object) => ({ type: "command_result", reqId: "r", ...answer }));
  return { client: { command } as never, command };
};
function feed() {
  const sent: ClientFrame[] = [];
  const heard = vi.fn();
  let n = 0;
  const made = new JobFeed((frame) => sent.push(frame), (prefix) => prefix + "-" + ++n, heard);
  const jobs = (subId: string, active: WireJob[], activeTotal = active.length, changedJobIds: string[] = []) =>
    made.onFrame({ type: "external_jobs", subId, active, activeTotal, pastTotal: 7, archivedTotal: 0, changedJobIds } as unknown as HostFrame);
  return { made, sent, heard, jobs };
}

test("the feed subscribes on each connection and asks every open view to read again after it", () => {
  const { made, sent, heard, jobs } = feed();
  made.onOpen();
  made.serve(true);
  expect(sent).toEqual([{ type: "subscribe_external_jobs", subId: "external-jobs-1" }]);
  expect(jobs("external-jobs-1", [wire("j1")])).toBe(true);
  expect(heard).toHaveBeenLastCalledWith(expect.objectContaining({ complete: true, pastCount: 7 }), null);
  jobs("external-jobs-1", [wire("j1")], 1, ["j1"]);
  expect(heard).toHaveBeenLastCalledWith(expect.anything(), ["j1"]);
  made.onClosed();
  expect(jobs("external-jobs-1", [])).toBe(false);
  made.onOpen();
  made.serve(true);
  jobs("external-jobs-2", []);
  expect(heard).toHaveBeenLastCalledWith(expect.anything(), null);
});

test("a host that does not serve jobs is asked nothing", () => {
  const { made, sent } = feed();
  made.onOpen();
  made.serve(false);
  expect(sent).toEqual([]);
  made.serve(true);
  made.serve(true);
  expect(sent).toHaveLength(1);
});

test("with more active jobs than the frame holds, no job is called finished", () => {
  const { made, heard, jobs } = feed();
  made.onOpen();
  made.serve(true);
  jobs("external-jobs-1", [wire("j1")], 201);
  expect(heard.mock.calls[0]?.[0]).toMatchObject({ complete: false });
});

test("past jobs are read a page at a time", async () => {
  const { client, command } = answering({ ok: true, value: { externalJobList: { jobs: [wire("p1")], total: 40, nextCursor: "c2" } } });
  const answer = await readPastJobs(client, "c1");
  expect(command.mock.calls[0]?.[0]).toEqual({ type: "external_job_list", state: "past", cursor: "c1" });
  expect(answer).toMatchObject({ ok: true, value: { next: "c2", jobs: [{ id: "p1", client: { kind: "claude_code", label: "Claude Code" }, counts: { total: 4, failed: 1, unavailable: 0 } }] } });
});

test("the detail keeps the source thread of a pull request", async () => {
  const machine = { nodeId: "mac", name: "Mac" };
  const { client } = answering({ ok: true, value: { externalJobDetail: { job: wire("j1"), activeThreads: [], completedThreads: [], pullRequests: [{ threadId: "t", machine, pullRequest: { number: 7 } }], artifacts: [{ artifactId: "a", title: "Plan", extra: 1 }] } } });
  expect(await readJob(client, "j1")).toMatchObject({ ok: true, value: { next: null, activeTruncated: false, pullRequests: [{ threadId: "t", machine, pullRequest: { number: 7 } }], artifacts: [{ artifactId: "a", title: "Plan", machine: null }] } });
});

test("a completed page carries only completed threads", async () => {
  const { client, command } = answering({ ok: true, value: { externalJobDetail: { job: wire("j1"), activeThreads: [], completedThreads: [], pullRequests: [], artifacts: [] } } });
  const answer = await readCompleted(client, "j1", "c");
  expect(command.mock.calls[0]?.[0]).toEqual({ type: "external_job_detail", jobId: "j1", completedCursor: "c" });
  expect(answer.ok && Object.keys(answer.value).sort()).toEqual(["job", "next", "threads"]);
});

test("one call per job, and a partly failed stop says how many", async () => {
  const { client, command } = answering({ ok: true, value: { externalJobAction: { jobId: "j1", affected: 2, failed: [{ threadId: "t", message: "offline" }] } } });
  expect(await actOnJob(client, "j1", "stop_running")).toEqual({ ok: true, value: { affected: 2, failed: 1 } });
  expect(command).toHaveBeenCalledTimes(1);
  expect(command.mock.calls[0]?.[0]).toEqual({ type: "external_job_stop_running", jobId: "j1" });
});

test("a job that is gone is told apart from a failed read", async () => {
  expect(await readJob(answering({ ok: false, error: { code: "not_found", reason: "job_not_found", message: "x", retryable: false } }).client, "j")).toMatchObject({ ok: false, missing: true });
  expect(await readJob(answering({ ok: false, error: { code: "unavailable", reason: "not_connected", message: "x", retryable: true } }).client, "j")).toMatchObject({ ok: false, missing: false });
});
