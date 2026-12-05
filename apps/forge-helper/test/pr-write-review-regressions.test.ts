import assert from "node:assert/strict";
import { test } from "node:test";
import { createServer } from "../src/server.ts";

const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
const tick = () => new Promise<void>((resolve) => setImmediate(resolve));

function fixture(provider: string) {
  let mutations = 0;
  const responses: Array<Record<string, unknown>> = [];
  const server = createServer({
    makeDriver: () => ({ getPullRequest: async () => { throw new Error(); },
      writePullRequest: async () => { mutations++; return {}; } }),
    write: (line, done) => { responses.push(JSON.parse(line) as Record<string, unknown>); done(); },
    diagnostic: () => {}, exit: () => {},
  });
  const credential = { provider, origin: "https://example.test", account: null, sourceFingerprint: "fixture", value: "synthetic",
    ...(provider === "bitbucket" ? { secretKind: "accessToken" } : {}) };
  return { server, responses, credential, mutations: () => mutations };
}

test("revision-specific reviews refuse every non-GitHub provider before driver dispatch", async () => {
  for (const provider of ["gitlab", "bitbucket", "forgejo", "gitcafe", "cursor-origin", "azure-devops", "other"]) {
    const f = fixture(provider);
    f.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
    await tick();
    f.server.handleLine(JSON.stringify({ id: 2, method: "pr.submit_review", params: { ...key, credential: f.credential,
      verdict: "approve", body: "", comments: [], revision: { baseSha: "abc1234", headSha: "deadbeef" } } }));
    await tick();
    assert.equal(f.mutations(), 0, provider);
    assert.equal((f.responses.find((frame) => frame.id === 2)?.error as { code: string } | undefined)?.code, "write_precondition", provider);
    await f.server.close();
  }
});

test("GitHub revision-specific reviews still reach the driver", async () => {
  const f = fixture("github");
  f.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await tick();
  f.server.handleLine(JSON.stringify({ id: 2, method: "pr.submit_review", params: { ...key, credential: f.credential,
    verdict: "approve", body: "", comments: [], revision: { baseSha: "abc1234", headSha: "deadbeef" } } }));
  await tick();
  assert.deepEqual(f.responses.find((frame) => frame.id === 2), { id: 2, result: {} });
  assert.equal(f.mutations(), 1);
  await f.server.close();
});

test("head guards on non-merge actions or stacks never reach any provider driver", async () => {
  const actions = ["close", "ready", "draft", "reopen", "delete-branch", "update-branch", "disable-auto-merge", "revert", "approve-workflows"];
  for (const provider of ["github", "gitlab", "bitbucket", "forgejo", "gitcafe", "cursor-origin", "azure-devops", "other"]) {
    const f = fixture(provider);
    f.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
    await tick();
    let id = 2;
    for (const action of actions) {
      f.server.handleLine(JSON.stringify({ id, method: "pr.run_action", params: { ...key, credential: f.credential, action, headSha: "abcdef123" } }));
      await tick();
      assert.equal(f.mutations(), 0, `${provider}/${action}`);
      assert.equal((f.responses.find((frame) => frame.id === id)?.error as { code: string } | undefined)?.code, "write_precondition", `${provider}/${action}`);
      id++;
    }
    f.server.handleLine(JSON.stringify({ id, method: "pr.run_action", params: { ...key, credential: f.credential, action: "merge", headSha: "abcdef123", stackNumber: 1 } }));
    await tick();
    assert.equal(f.mutations(), 0, `${provider}/stack`);
    assert.equal((f.responses.find((frame) => frame.id === id)?.error as { code: string } | undefined)?.code, "write_precondition", `${provider}/stack`);
    await f.server.close();
  }
});

test("head guards on merge and auto-merge still reach the driver", async () => {
  const f = fixture("github");
  f.server.handleLine(JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fixture" } }));
  await tick();
  for (const [id, action] of [[2, "merge"], [3, "enable-auto-merge"]] as const) {
    f.server.handleLine(JSON.stringify({ id, method: "pr.run_action", params: { ...key, credential: f.credential, action, headSha: "abcdef123" } }));
    await tick();
    assert.deepEqual(f.responses.find((frame) => frame.id === id), { id, result: {} });
  }
  assert.equal(f.mutations(), 2);
  await f.server.close();
});
