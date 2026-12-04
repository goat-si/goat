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
