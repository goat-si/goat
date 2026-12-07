import { strict as assert } from "node:assert";
import { test } from "node:test";
import { parseRead } from "../src/pr-reads.ts";

test("check log input refuses extraneous and oversized URLs", () => {
  const params = { cwd: "/repo", host: "github.com", repository: "org/repo", number: 7, checkUrl: "https://github.com/org/repo/actions/runs/1/job/2" };
  assert.equal((parseRead(params, "pr.check_log").key as unknown as { checkUrl: string }).checkUrl, params.checkUrl);
  assert.throws(() => parseRead({ ...params, checkUrl: "x".repeat(4097) }, "pr.check_log"));
  assert.throws(() => parseRead({ ...params, extra: 1 }, "pr.check_log"));
});
