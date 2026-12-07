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

test("verifies job head and never sends credentials to storage", async () => {
  let calls = 0;
  const rest = async () => ({ status: 200, body: JSON.stringify({ head_sha: "other" }), headers: {} });
  const storage = async () => { calls++; return new Response("secret"); };
  assert.match((await readCheckLog({ host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "expected", rest, storage })).detail ?? "", /head/i);
  assert.equal(calls, 0);
});

test("refuses untrusted redirects and handles unavailable logs", async () => {
  const input = { host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head" };
  const rest = async () => ({ status: 200, body: JSON.stringify({ head_sha: "head" }), headers: {} });
  const location = async () => ({ status: 302, location: "https://evil.example/file" });
  let called = false;
  const storage = async () => { called = true; return new Response("bad"); };
  assert.match((await readCheckLog({ ...input, rest, location, storage })).detail ?? "", /refused/i);
  assert.equal(called, false);
  assert.match((await readCheckLog({ ...input, rest, location: async () => ({ status: 404 }), storage })).detail ?? "", /unavailable/i);
});

test("storage fetch omits credentials and bounds the body", async () => {
  const input = { host: "github.com", repository: "owner/repo", checkUrl: "https://github.com/owner/repo/actions/runs/1/job/2", headSha: "head", rest: async () => ({ status: 200, body: JSON.stringify({ head_sha: "head" }), headers: {} }), location: async () => ({ status: 302, location: "https://logs.actions.githubusercontent.com/file" }) };
  const lines = Array.from({ length: 205 }, (_, i) => `line ${i}`);
  const result = await readCheckLog({ ...input, storage: async (_url, init) => {
    assert.equal(init.credentials, "omit");
    assert.equal(init.redirect, "manual");
    assert.equal(new Headers(init.headers).has("authorization"), false);
    return new Response(lines.join("\n"));
  } });
  assert.equal(result.log, lines.slice(-200).join("\n"));
  const big = await readCheckLog({ ...input, storage: async () => new Response("x".repeat(4 * 1024 * 1024 + 1)) });
  assert.match(big.detail ?? "", /size limit/i);
});
