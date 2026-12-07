import test from "node:test";
import assert from "node:assert/strict";
import { diagnoseToken } from "../src/drivers/github-token-diagnostics.ts";

test("scope diagnostics use only a well-formed classic scope list", () => {
  assert.deepEqual(diagnoseToken("ghp_example", "repo, read:org, workflow"), { kind: "classic", missingScopes: [] });
  assert.deepEqual(diagnoseToken("ghp_example", "repo, admin:org, workflow"), { kind: "classic", missingScopes: [] });
  assert.deepEqual(diagnoseToken("ghp_example", null), { kind: "classic" });
  assert.deepEqual(diagnoseToken("ghp_example", "repo, read:org"), { kind: "classic", missingScopes: ["workflow"] });
  assert.deepEqual(diagnoseToken("github_pat_example", null), { kind: "fine-grained" });
  assert.deepEqual(diagnoseToken("ghs_example", "repo"), { kind: "github-app" });
  assert.deepEqual(diagnoseToken("unknown", null), { kind: "unknown" });
  assert.deepEqual(diagnoseToken("ghp_example", "repo, bad scope"), { kind: "classic" });
});
