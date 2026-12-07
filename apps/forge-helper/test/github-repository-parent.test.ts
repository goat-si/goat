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
    { full_name: "fork/project", fork: true, parent: { full_name: "upstream/project", owner: { login: "other" }, name: "project" } },
    { full_name: "fork/project", fork: true, parent: { full_name: "../project", owner: { login: ".." }, name: "project" } },
  ]) await assert.rejects(readRepositoryParent({ ...key, rest: async () => response(body) }));
  await assert.rejects(readRepositoryParent({ ...key, rest: async () => ({ ...response({}), truncated: true }) }));
});
