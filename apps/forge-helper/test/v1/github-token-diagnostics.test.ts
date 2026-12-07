import assert from "node:assert/strict";
import { test } from "node:test";
import { makeGitHubAdapter } from "../../src/drivers/github.ts";
import { credential, harness, signal } from "./github-harness.ts";

test("authenticated GitHub status diagnoses only available classic scopes", async () => {
  const cases = [
    { token: "ghp_fixture", scope: "repo, read:org, workflow", expected: { kind: "classic", missingScopes: [] } },
    { token: "ghp_fixture", scope: "repo, read:org", expected: { kind: "classic", missingScopes: ["workflow"] } },
    { token: "github_pat_fixture", scope: undefined, expected: { kind: "fine-grained" } },
    { token: "ghs_fixture", scope: "repo", expected: { kind: "github-app" } },
    { token: "ghp_fixture", scope: undefined, expected: { kind: "classic" } },
    { token: "opaque_fixture", scope: undefined, expected: { kind: "unknown" } },
    { token: "ghp_fixture", scope: "repo, bad scope", expected: { kind: "classic" } },
  ];
  for (const { token, scope, expected } of cases) {
    const h = harness((request) => {
      assert.equal(request.url, "https://api.github.com/user");
      return { body: { id: 123, login: "viewer" }, headers: scope === undefined ? {} : { "x-oauth-scopes": scope, "x-unrelated": "private" } };
    });
    try {
      const result = await (await makeGitHubAdapter(h.runtime)).status({ credential: credential(token, "viewer") }, signal());
      assert.equal(result.auth.status, "authenticated");
      assert.equal(h.requests.filter((request) => request.url === "https://api.github.com/user").length, 1);
      assert.deepEqual(result.tokenDiagnostics, expected);
      assert.equal(JSON.stringify(result).includes(token), false);
      assert.equal(JSON.stringify(result).includes("private"), false);
    } finally { await h.runtime.dispose(); }
  }
});

test("concurrent status probes keep scope headers on their own credential", async () => {
  const h = harness((request) => ({ body: { id: 123, login: "viewer" }, headers: {
    "x-oauth-scopes": request.authorization?.endsWith("first") ? "repo, read:org, workflow" : "repo, read:org",
  } }));
  try {
    const adapter = await makeGitHubAdapter(h.runtime);
    const [first, second] = await Promise.all([
      adapter.status({ credential: credential("ghp_first", "viewer") }, signal()),
      adapter.status({ credential: credential("ghp_second", "viewer") }, signal()),
    ]);
    assert.deepEqual(first.tokenDiagnostics, { kind: "classic", missingScopes: [] });
    assert.deepEqual(second.tokenDiagnostics, { kind: "classic", missingScopes: ["workflow"] });
    assert.equal(h.requests.length, 2);
  } finally { await h.runtime.dispose(); }
});

test("viewer fallback after REST 403 leaves scopes unavailable", async () => {
  const h = harness((request) => request.url.endsWith("/user")
    ? { status: 403, body: { message: "forbidden" }, headers: { "x-oauth-scopes": "repo" } }
    : { body: { data: { viewer: { databaseId: 123, login: "viewer" } } } });
  try {
    const result = await (await makeGitHubAdapter(h.runtime)).status({ credential: credential("ghp_fixture", "viewer") }, signal());
    assert.equal(result.auth.status, "authenticated");
    assert.deepEqual(result.tokenDiagnostics, { kind: "classic" });
    assert.equal(h.requests.filter((request) => request.url.endsWith("/user")).length, 1);
  } finally { await h.runtime.dispose(); }
});
