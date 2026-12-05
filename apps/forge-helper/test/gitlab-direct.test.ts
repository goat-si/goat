import assert from "node:assert/strict";
import { test } from "node:test";
import { gitLabDirectAction, gitLabDirectRequest } from "../src/drivers/gitlab-direct.ts";

test("GitLab mutation transport refuses redirects without replaying", async () => {
  let calls = 0;
  const fakeFetch: typeof fetch = async (_url, options) => {
    calls++;
    assert.equal(options?.redirect, "manual");
    return new Response("", { status: 307, headers: { location: "/elsewhere" } });
  };
  await assert.rejects(gitLabDirectRequest("https://git.example.test", "projects/a%2Fb/merge_requests/7/notes", "POST", "{}", "fixture", new AbortController().signal, fakeFetch));
  assert.equal(calls, 1);
});

test("GitLab merge uses one direct API write with the expected head", async () => {
  const requests: Array<{ url: string; method: string; body: string | null; redirect: RequestRedirect | undefined }> = [];
  const fakeFetch: typeof fetch = async (url, options) => {
    requests.push({ url: String(url), method: options?.method ?? "GET", body: typeof options?.body === "string" ? options.body : null, redirect: options?.redirect });
    return new Response("{}", { status: 200 });
  };
  await gitLabDirectAction("https://git.example.test", { repository: "a/b", number: 7 }, ["mr", "merge", "7", "--repo", "a/b", "--yes", "--squash", "--sha", "abcdef"], "fixture", new AbortController().signal, fakeFetch);
  assert.equal(requests.length, 1);
  assert.equal(requests[0]?.url, "https://git.example.test/api/v4/projects/a%2Fb/merge_requests/7/merge");
  assert.equal(requests[0]?.method, "PUT");
  assert.equal(requests[0]?.redirect, "manual");
  assert.deepEqual(JSON.parse(requests[0]!.body!), { sha: "abcdef", squash: true, auto_merge: false });
});

test("GitLab draft changes read the targeted MR then issue one title update", async () => {
  const requests: Array<{ method: string; body: string | null }> = [];
  const fakeFetch: typeof fetch = async (_url, options) => {
    const method = options?.method ?? "GET";
    requests.push({ method, body: typeof options?.body === "string" ? options.body : null });
    return new Response(method === "GET" ? JSON.stringify({ iid: 7, title: "Draft: Change" }) : "{}", { status: 200 });
  };
  await gitLabDirectAction("https://git.example.test", { repository: "a/b", number: 7 }, ["mr", "update", "7", "--repo", "a/b", "--ready"], "fixture", new AbortController().signal, fakeFetch);
  assert.deepEqual(requests, [{ method: "GET", body: null }, { method: "PUT", body: JSON.stringify({ title: "Change" }) }]);
});

test("GitLab branch update waits for the rebase result without replaying the write", async () => {
  const methods: string[] = [];
  const fakeFetch: typeof fetch = async (_url, options) => {
    const method = options?.method ?? "GET";
    methods.push(method);
    return new Response(JSON.stringify(method === "PUT" ? { rebase_in_progress: true } : { rebase_in_progress: false, merge_error: null }), { status: 200 });
  };
  await gitLabDirectAction("https://git.example.test", { repository: "a/b", number: 7 }, ["mr", "rebase", "7", "--repo", "a/b"], "fixture", new AbortController().signal, fakeFetch);
  assert.deepEqual(methods, ["PUT", "GET"]);
});
