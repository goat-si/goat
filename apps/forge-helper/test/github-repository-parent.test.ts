import { strict as assert } from "node:assert";
import { test } from "node:test";
import { readRepositoryParent } from "../src/drivers/github-repository-parent.ts";

const key = { host: "github.com", repository: "fork/project" };
const response = (body: unknown) => ({ status: 200, body: JSON.stringify(body) });

test("reads the authoritative parent of the requested fork", async () => {
  const paths: string[] = [];
  const value = await readRepositoryParent({ ...key, rest: async (path) => {
    paths.push(path);
    return response({ full_name: "fork/project", fork: true, parent: { full_name: "upstream/project", owner: { login: "upstream" }, name: "project" } });
  } });
  assert.deepEqual(paths, ["repos/fork/project"]);
  assert.deepEqual(value, { repository: "fork/project", parent: "upstream/project" });
});

test("distinguishes non-forks from missing or inconsistent fork evidence", async () => {
  assert.deepEqual(await readRepositoryParent({ ...key, rest: async () => response({ full_name: "fork/project", fork: false }) }), { repository: "fork/project", parent: null });
  for (const body of [
    { full_name: "other/project", fork: false },
    { full_name: "fork/project", fork: true, parent: null },
    { full_name: "fork/project", fork: true, parent: { full_name: "fork/project", owner: { login: "fork" }, name: "project" } },
    { full_name: "fork/project", fork: true, parent: { full_name: "upstream/project", owner: { login: "other" }, name: "project" } },
    { full_name: "fork/project", fork: true, parent: { full_name: "../project", owner: { login: ".." }, name: "project" } },
  ]) await assert.rejects(readRepositoryParent({ ...key, rest: async () => response(body) }));
  await assert.rejects(readRepositoryParent({ ...key, rest: async () => ({ ...response({}), truncated: true }) }));
});

test("repository parent RPC scopes results and rejects malformed identities", async () => {
  const { createServer } = await import("../src/server.ts");
  let result: { repository: string; parent: string | null } = { repository: "fork/project", parent: "upstream/project" };
  const replies: Array<Record<string, unknown>> = [];
  const server = createServer({ makeDriver: () => ({
    getPullRequest: async () => { throw Error("unexpected"); },
    getRepositoryParent: async () => result,
  }), write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await new Promise<void>((resolve) => setImmediate(resolve)); return replies.find((reply) => reply.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  const params = { cwd: "/repo", ...key };
  assert.deepEqual((await send(2, "repository.parent", params))?.result, result);
  result = { repository: "other/project", parent: null };
  assert.equal(((await send(3, "repository.parent", params))?.error as { code: string }).code, "transport");
  result = { repository: "fork/project", parent: "../project" };
  assert.equal(((await send(4, "repository.parent", params))?.error as { code: string }).code, "transport");
  assert.equal(((await send(5, "repository.parent", { ...params, repository: "../project" }))?.error as { code: string }).code, "bad_request");
  result = { repository: "fork/project", parent: "upstream/project" };
  const credential = { provider: "github", origin: "https://github.com", account: null, sourceFingerprint: "fixture", value: "upstream" };
  assert.equal(((await send(6, "repository.parent", { ...params, credential }))?.error as { code: string }).code, "transport");
  assert.equal(((await send(7, "repository.parent", { ...params, credential: { ...credential, origin: "https://other.example" } }))?.error as { code: string }).code, "bad_request");
  await server.close();
});
