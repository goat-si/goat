import { expect, it } from "vitest";
import { pullRequestDiffPathMatches } from "./pullRequestDiffPathMatches.ts";

it.each([
  [
    "src/hello world.ts",
    "bcea8deb9d67b305e28c4a0b0d021615",
    "066802cf2cf056706e4e4951cb7dff2717a2ae32fd9797c1f1b41062d57db929",
  ],
  [
    "src/日本語.ts",
    "5c66d5d565666e46924cf80d7bbfdab3",
    "191b8ebf2241225db999eaf8b6ff44b07934d577f347d0ff684591eecad34944",
  ],
  [
    "old/path.ts",
    "f5d455478d496859b654884654393a61",
    "aa38d67014e2c59d51ea456a155e039f4e32f636a4c450714c3b517bb8bde7e7",
  ],
])("matches GitHub path digests for %s", (path, legacy, current) => {
  for (const digest of [legacy, current]) {
    expect(pullRequestDiffPathMatches(digest, path)).toBe(true);
    expect(pullRequestDiffPathMatches(digest, "other.ts")).toBe(false);
  }
});

it("matches a GitLab path digest", () => {
  const path = "internal/commands/issuable/view/issuable_view_test.go";
  expect(pullRequestDiffPathMatches("0cd3702f060909d3161d1095b8347d4d07671427", path)).toBe(true);
});
