import assert from "node:assert/strict";
import { test } from "node:test";
import { toSummary } from "../src/drivers/mapping.ts";
import { isSummary } from "../src/validation.ts";

test("summary carries bounded, validated labels and distinguishes absent from empty", () => {
  const key = { cwd: "/repo", host: "github.com", repository: "acme/repo", number: 7 };
  const input = { number: 7, title: "PR", url: "https://github.com/acme/repo/pull/7", state: "open", headBranch: "topic", baseBranch: "main", updatedAt: "2026-01-01T00:00:00Z", labels: [{ name: "bug", color: "ff0000" }] } as const;
  const result = toSummary(key, input, "2026-01-01T00:00:00Z");
  assert.deepEqual((result as unknown as { labels: unknown }).labels, input.labels);
  assert.equal(isSummary({ ...result, labels: input.labels }), true);
  assert.equal(isSummary({ ...result, labels: [{ name: "release", color: null }] }), true);
  assert.equal(isSummary({ ...result, labels: [{ name: "bug", color: "bad" }] }), false);
  assert.equal(isSummary({ ...result, labels: Array(21).fill(input.labels[0]) }), false);
});
