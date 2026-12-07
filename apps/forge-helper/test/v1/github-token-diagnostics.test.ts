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
      assert.deepEqual(result.tokenDiagnostics, expected);
      assert.equal(JSON.stringify(result).includes(token), false);
      assert.equal(JSON.stringify(result).includes("private"), false);
    } finally { await h.runtime.dispose(); }
  }
});
