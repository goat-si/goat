import { strict as assert } from "node:assert";
import { test } from "node:test";
import { actionJobId, allowedLogHost, tailLog } from "../src/drivers/github-check-log.ts";

test("admits only same-host repository Actions job URLs", () => {
  const host = "github.com", repository = "Owner/Repo";
  assert.equal(actionJobId("https://github.com/owner/repo/actions/runs/123/job/456", host, repository), "456");
  for (const url of ["https://evil.example/owner/repo/actions/runs/123/job/456", "https://github.com/owner/other/actions/runs/123/job/456", "https://github.com/owner/repo/pull/1", "http://github.com/owner/repo/actions/runs/123/job/456", "https://user:pass@github.com/owner/repo/actions/runs/123/job/456"]) assert.equal(actionJobId(url, host, repository), null);
});

test("storage allowlist uses hostname boundaries and rejects credentials", () => {
  assert.equal(allowedLogHost("https://logs.actions.githubusercontent.com/file", "github.com"), true);
  assert.equal(allowedLogHost("https://logs.blob.core.windows.net/file", "github.com"), true);
  assert.equal(allowedLogHost("https://logs.actions.githubusercontent.com.evil.example/file", "github.com"), false);
  assert.equal(allowedLogHost("https://user:pass@logs.actions.githubusercontent.com/file", "github.com"), false);
  assert.equal(allowedLogHost("http://logs.actions.githubusercontent.com/file", "github.com"), false);
  assert.equal(allowedLogHost("https://enterprise.example/file", "enterprise.example"), true);
});

test("returns only the last 200 log lines", () => {
  const lines = Array.from({ length: 205 }, (_, i) => `line ${i}`);
  assert.equal(tailLog(lines.join("\n")), lines.slice(-200).join("\n"));
});

import { readCheckLog } from "../src/drivers/github-check-log.ts";

test("missing log returns bounded check output and annotations", async () => {
  const paths: string[] = [];
  const rest = async (path: string) => {
    paths.push(path);
    const body = path.endsWith("actions/jobs/2") ? { head_sha: "head", run_id: 1 } : path.includes("annotations?") ? [{ annotation_level: "failure", message: "broken", path: "src/a.ts", start_line: 4 }] : { conclusion: "failure", output: { title: "Build failed", summary: "x".repeat(100000) } };
    return { status: 200, body: JSON.stringify(body), headers: {} };
  };
  const result = await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest, location: async () => ({ status: 404 }), storage: async () => new Response() });
  assert.deepEqual(Object.keys(result).sort(), ["detail", "log"]);
  assert.equal(result.detail, null);
  assert.match(result.log ?? "", /concluded failure/);
  assert.match(result.log ?? "", /Build failed/);
  assert.match(result.log ?? "", /src\/a.ts:4 failure: broken/);
  assert.ok(result.log && result.log.length < 100000);
  assert.equal(paths.length, 3);
});

test("missing annotations leave fallback detail available", async () => {
  const rest = async (path: string) => path.endsWith("actions/jobs/2") ? { status: 200, body: '{"head_sha":"head","run_id":1}', headers: {} } : path.includes("annotations?") ? { status: 404, body: "", headers: {} } : { status: 200, body: '{"output":{"title":"Failed"}}', headers: {} };
  const result = await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest, location: async () => ({ status: 404 }), storage: async () => new Response() });
  assert.equal(result.detail, null);
  assert.match(result.log ?? "", /Failed/);
});

test("oversized or failed annotations do not hide run output", async () => {
  const rest = async (path: string) => {
    if (path.includes("annotations?")) throw Error("oversize");
    return { status: 200, body: path.endsWith("actions/jobs/2") ? '{"head_sha":"head","run_id":1}' : '{"output":{"title":"Failed","summary":"Reason"}}', headers: {} };
  };
  const result = await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest, location: async () => ({ status: 404 }), storage: async () => new Response() });
  assert.match(result.log ?? "", /Failed\nReason/);
});

test("fallback caps annotation count, message and path", async () => {
  const rest = async (path: string) => ({ status: 200, body: JSON.stringify(path.endsWith("actions/jobs/2") ? { head_sha: "head", run_id: 1 } : path.includes("annotations?") ? Array.from({ length: 60 }, () => ({ annotation_level: "failure", message: "x".repeat(5000), path: "p".repeat(5000) })) : { output: {} }), headers: {} });
  const result = await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest, location: async () => ({ status: 404 }), storage: async () => new Response() });
  assert.equal(result.log?.split("\n").length, 51);
  assert.ok((result.log?.length ?? 0) < 110000);
});

test("fallback redacts signed storage URLs in all output fields", async () => {
  const signed = "https://logs.actions.githubusercontent.com/file?sig=private";
  const other = "https://other.blob.core.windows.net/file?secret=private2";
  const rest = async (path: string) => ({ status: 200, body: JSON.stringify(path.endsWith("actions/jobs/2") ? { head_sha: "head", run_id: 1 } : path.includes("annotations?") ? [{ annotation_level: "failure", message: other }] : { output: { title: signed, summary: other } }), headers: {} });
  const result = await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest, location: async () => ({ status: 302, location: signed }), storage: async () => new Response(null, { status: 404 }) });
  assert.ok(result.log);
  assert.doesNotMatch(JSON.stringify(result), /private/);
});

test("verifies job head and never sends credentials to storage", async () => {
  let calls = 0;
  let reads = 0;
  const rest = async () => { reads++; return { status: 200, body: JSON.stringify({ head_sha: "other" }), headers: {} }; };
  const storage = async () => { calls++; return new Response("secret"); };
  assert.match((await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "expected", rest, storage })).detail ?? "", /head/i);
  assert.equal(calls, 0);
  assert.equal(reads, 1);
});

test("refuses untrusted redirects and handles unavailable logs", async () => {
  const input = { host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head" };
  const rest = async () => ({ status: 200, body: JSON.stringify({ head_sha: "head", run_id: 1 }), headers: {} });
  const location = async () => ({ status: 302, location: "https://evil.example/file" });
  let called = false;
  const storage = async () => { called = true; return new Response("bad"); };
  assert.match((await readCheckLog({ ...input, rest, location, storage })).detail ?? "", /refused/i);
  assert.equal(called, false);
  assert.match((await readCheckLog({ ...input, rest, location: async () => ({ status: 404 }), storage })).detail ?? "", /unavailable/i);
});

test("storage fetch omits credentials and bounds the body", async () => {
  const input = { host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest: async () => ({ status: 200, body: JSON.stringify({ head_sha: "head", run_id: 1 }), headers: {} }), location: async () => ({ status: 302, location: "https://logs.actions.githubusercontent.com/file" }) };
  const lines = Array.from({ length: 205 }, (_, i) => `line ${i}`);
  const result = await readCheckLog({ ...input, storage: async (_url, init) => {
    assert.equal(init.credentials, "omit");
    assert.equal(init.redirect, "error");
    assert.equal(new Headers(init.headers).has("authorization"), false);
    return new Response(lines.join("\n"));
  } });
  assert.equal(result.log, lines.slice(-200).join("\n"));
  const big = await readCheckLog({ ...input, storage: async () => new Response("x".repeat(4 * 1024 * 1024 + 1)) });
  assert.match(big.detail ?? "", /size limit/i);
});

test("authenticated location request is manual, bounded and sanitizes failures", async () => {
  const { fetchLogLocation } = await import("../src/drivers/github-check-log.ts");
  let count = 0;
  const request = async (url: string | URL | Request, init?: RequestInit) => {
    count++;
    assert.equal(String(url), "https://api.github.com/repos/owner/repo/actions/jobs/2/logs");
    assert.equal(init?.redirect, "manual");
    assert.equal(new Headers(init?.headers).get("authorization"), "Bearer test-token");
    return new Response(null, { status: 302, headers: { location: "https://logs.actions.githubusercontent.com/file?sig=private" } });
  };
  const result = await fetchLogLocation("https://api.github.com", "repos/owner/repo/actions/jobs/2/logs", "test-token", new AbortController().signal, request);
  assert.equal(result.status, 302);
  assert.equal(count, 1);
  const missing = await fetchLogLocation("https://api.github.com", "repos/owner/repo/actions/jobs/2/logs", "test-token", new AbortController().signal, async () => new Response(null, { status: 404 }));
  assert.deepEqual(missing, { status: 404 });
  await assert.rejects(fetchLogLocation("https://api.github.com", "repos/owner/repo/actions/jobs/2/logs", "test-token", new AbortController().signal, async () => { throw new Error("test-token private"); }), (error: Error) => !error.message.includes("test-token") && !error.message.includes("private"));
});

test("does not return a signed storage URL contained in the response", async () => {
  const signed = "https://logs.actions.githubusercontent.com/file?sig=private";
  const result = await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest: async () => ({ status: 200, body: '{"head_sha":"head","run_id":1}', headers: {} }), location: async () => ({ status: 302, location: signed }), storage: async () => new Response(signed) });
  assert.equal(result.log, null);
  assert.equal(JSON.stringify(result).includes("private"), false);
});

test("a job from another run than the check names is refused", async () => {
  const { readCheckLog } = await import("../src/drivers/github-check-log.ts");
  let located = false;
  const result = await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head",
    rest: async () => ({ status: 200, body: JSON.stringify({ head_sha: "head", run_id: 9 }), headers: {} }),
    location: async () => { located = true; return { status: 302, location: "https://logs.actions.githubusercontent.com/file" }; },
    storage: async () => new Response("never") });
  assert.equal(result.log, null);
  assert.equal(located, false);
});

test("a tail of very long lines stays inside the frame budget", () => {
  const long = "x".repeat(10_000);
  const tail = tailLog(Array.from({ length: 200 }, () => long).join("\n"));
  assert.equal(tail.length, 256 * 1024);
  assert.ok(tail.endsWith("x"));
});
