import { strict as assert } from "node:assert";
import { test } from "node:test";
import { parseDispatchWorkflow, validateDispatchInputs } from "../src/drivers/github-workflow-dispatch.ts";
const yaml = `name: Build\non:\n  workflow_dispatch:\n    inputs:\n      target:\n        type: choice\n        required: true\n        options: [staging, production]\n      dry_run:\n        type: boolean\n        default: false\n      count:\n        type: number\n        required: false\n      environment:\n        type: environment\n      note:\n        description: A note\n`;
test("parses typed workflow inputs and validates submitted values", () => {
  const inputs = parseDispatchWorkflow(yaml);
  assert.ok(inputs); assert.deepEqual(inputs.map((x) => x.type), ["choice", "boolean", "number", "environment", "string"]);
  assert.deepEqual(validateDispatchInputs(inputs, { target: "staging", dry_run: "false", count: "2", environment: "staging", note: "ok" }), { target: "staging", dry_run: "false", count: "2", environment: "staging", note: "ok" });
  for (const values of [{}, { target: "other" }, { target: "staging", dry_run: "yes" }, { target: "staging", count: "nan" }, { target: "staging", unknown: "x" }]) assert.throws(() => validateDispatchInputs(inputs, values));
});
test("rejects absent dispatch, YAML aliases and oversized input", () => {
  assert.equal(parseDispatchWorkflow("on: push\n"), null);
  assert.deepEqual(parseDispatchWorkflow("on: [push, workflow_dispatch]\n"), []);
  assert.deepEqual(parseDispatchWorkflow("on:\n  workflow_dispatch:\n"), []);
  assert.throws(() => parseDispatchWorkflow("a: &a [1]\non: {workflow_dispatch: {inputs: *a}}"));
  assert.throws(() => parseDispatchWorkflow("on: {workflow_dispatch: {inputs: {x: {default: {nested: true}}}}}"));
  assert.throws(() => parseDispatchWorkflow("x".repeat(65537)));
});

test("dispatch refuses forks, stale branches and invalid input before posting; ambiguous POST is not retried", async () => {
  const { dispatchWorkflow } = await import("../src/drivers/github-workflow-dispatch.ts");
  const sha = "a".repeat(40), calls: string[] = [];
  const response = (value: unknown, status = 200) => ({ status, body: JSON.stringify(value), headers: {}, truncated: false, invalidUtf8: false });
  let lost = false;
  const rest = async (method: string, path: string) => {
    calls.push(`${method} ${path}`);
    if (method === "POST") { if (lost) throw new Error("lost"); return response({}, 204); }
    if (path.includes("/git/ref/heads/")) return response({ object: { sha } });
    if (path.includes("/actions/workflows?")) return response({ total_count: 1, workflows: [{ id: 9, name: "Build", path: ".github/workflows/build.yml", state: "active" }] });
    return response({ encoding: "base64", content: Buffer.from(yaml).toString("base64") });
  };
  const input = { repository: "owner/repo", host: "github.com", headSha: sha, headBranch: "topic", headRepository: "owner/repo", workflowId: 9, inputs: { target: "staging" }, rest };
  assert.equal(await dispatchWorkflow(input), true);
  assert.equal(calls.filter((c) => c.startsWith("POST")).length, 1);
  calls.length = 0; assert.equal(await dispatchWorkflow({ ...input, headRepository: "other/repo" }), false); assert.equal(calls.length, 0);
  calls.length = 0; assert.equal(await dispatchWorkflow({ ...input, headBranch: "../secret" }), false); assert.equal(calls.length, 0);
  calls.length = 0; assert.equal(await dispatchWorkflow({ ...input, inputs: { target: "bad" } }), false); assert.equal(calls.filter((c) => c.startsWith("POST")).length, 0);
  calls.length = 0; lost = true; await assert.rejects(dispatchWorkflow(input)); assert.equal(calls.filter((c) => c.startsWith("POST")).length, 1);
});

test("dispatch action requires a guarded head, workflow and bounded values", async () => {
  const { parseWriteRequest } = await import("../src/pr-writes.ts");
  const base = { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 1, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" }, action: "dispatch-workflow", headSha: "a".repeat(40), workflowId: 9, workflowInputs: { target: "staging" } };
  assert.equal(parseWriteRequest("pr.run_action", base).input.workflowId, 9);
  for (const bad of [{ workflowId: 0 }, { headSha: "" }, { workflowInputs: { target: "x".repeat(1025) } }, { workflowInputs: { target: 3 } }, { runId: 1 }]) assert.throws(() => parseWriteRequest("pr.run_action", { ...base, ...bad }));
});

test("a branch moving during schema reads refuses the POST", async () => {
  const { dispatchWorkflow } = await import("../src/drivers/github-workflow-dispatch.ts");
  const sha = "a".repeat(40); let reads = 0, posts = 0;
  const response = (value: unknown) => ({ status: 200, body: JSON.stringify(value), headers: {}, truncated: false, invalidUtf8: false });
  const rest = async (method: string, path: string) => {
    if (method === "POST") { posts++; return response({}); }
    if (path.includes("/git/ref/heads/")) return response({ object: { sha: ++reads === 1 ? sha : "b".repeat(40) } });
    if (path.includes("/actions/workflows?")) return response({ total_count: 1, workflows: [{ id: 9, name: "Build", path: ".github/workflows/build.yml", state: "active" }] });
    return response({ encoding: "base64", content: Buffer.from(yaml).toString("base64") });
  };
  assert.equal(await dispatchWorkflow({ repository: "owner/repo", host: "github.com", headSha: sha, headBranch: "topic", headRepository: "owner/repo", workflowId: 9, inputs: { target: "staging" }, rest }), false);
  assert.equal(posts, 0);
});

test("lost dispatch response is reported as an unknown outcome without retry", async () => {
  const { createServer } = await import("../src/server.ts");
  const replies: Array<Record<string, unknown>> = []; let calls = 0;
  const server = createServer({ makeDriver: () => ({ getPullRequest: async () => { throw Error("unexpected"); }, writePullRequest: async () => { calls++; throw Error("lost response"); } }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
  server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake" } })); await tick();
  server.handleLine(JSON.stringify({ id: 2, method: "pr.run_action", params: { cwd: "/repo", host: "github.com", repository: "owner/repo", number: 1, credential: { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "fixture-token" }, action: "dispatch-workflow", headSha: "a".repeat(40), workflowId: 9, workflowInputs: { target: "staging" } } })); await tick();
  assert.equal((replies.find((reply) => reply.id === 2)?.error as { code: string }).code, "result_unknown"); assert.equal(calls, 1);
  await server.close();
});
