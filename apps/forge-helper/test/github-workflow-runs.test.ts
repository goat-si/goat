import { strict as assert } from "node:assert";
import { test } from "node:test";
import { readWorkflowJobs, readWorkflowRuns } from "../src/drivers/github-workflow-runs.ts";

test("lists only runs for the requested repository and pull request head", async () => {
  const paths: string[] = [];
  const result = await readWorkflowRuns({ repository: "owner/repo", headSha: "abc", host: "github.com", rest: async (path) => {
    paths.push(path);
    return { status: 200, body: JSON.stringify({ total_count: 31, workflow_runs: [
      { id: 1, name: "CI", run_number: 1, run_attempt: 1, status: "completed", conclusion: "success", event: "push", run_started_at: null, updated_at: null, head_sha: "abc", repository: { full_name: "owner/repo" } },
      { id: 2, head_sha: "other", repository: { full_name: "owner/repo" } },
      { id: 3, head_sha: "abc", repository: { full_name: "owner/other" } },
    ] }), headers: {} };
  } });
  assert.deepEqual(paths, ["repos/owner/repo/actions/runs?head_sha=abc&per_page=30"]);
  assert.deepEqual(result.runs.map((run) => run.id), [1]);
  assert.equal(result.truncated, true);
});

test("checks run identity before loading jobs and rejects jobs from another head", async () => {
  const paths: string[] = [];
  const rest = async (path: string) => {
    paths.push(path);
    return { status: 200, body: JSON.stringify(path.endsWith("/jobs?per_page=50")
      ? { total_count: 51, jobs: [{ id: 10, run_id: 1, head_sha: "abc", name: "build", status: "completed", conclusion: "success", started_at: null, completed_at: null }, { id: 11, run_id: 1, head_sha: "other" }] }
      : { head_sha: "abc", repository: { full_name: "owner/repo" } }) };
  };
  const jobs = await readWorkflowJobs({ repository: "owner/repo", headSha: "abc", runId: 1, rest });
  assert.deepEqual(paths, ["repos/owner/repo/actions/runs/1", "repos/owner/repo/actions/runs/1/jobs?per_page=50"]);
  assert.deepEqual(jobs.jobs.map((job) => job.id), [10]);
  assert.equal(jobs.truncated, true);
  paths.length = 0;
  await assert.rejects(readWorkflowJobs({ repository: "owner/repo", headSha: "different", runId: 1, rest }));
  assert.equal(paths.length, 1);
});

test("refuses truncated replies and strips links to another host or repository", async () => {
  const row = { id: 1, name: "CI", run_number: 1, run_attempt: 1, status: "queued", conclusion: null, event: "push", run_started_at: null, updated_at: null, head_sha: "abc", repository: { full_name: "owner/repo" }, html_url: "https://evil.example/owner/repo/actions/runs/1" };
  const args = { host: "github.com", repository: "owner/repo", headSha: "abc" };
  const result = await readWorkflowRuns({ ...args, rest: async () => ({ status: 200, body: JSON.stringify({ total_count: 31, workflow_runs: [row] }) }) });
  assert.equal(result.runs[0]?.url, null);
  await assert.rejects(readWorkflowRuns({ ...args, rest: async () => ({ status: 200, body: "{}", truncated: true }) }));
});
