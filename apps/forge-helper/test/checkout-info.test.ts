import { strict as assert } from "node:assert";
import { test } from "node:test";
import { checkoutInfo } from "../src/checkout-info.ts";
import { createServer } from "../src/server.ts";
import type { ForgeDriver } from "../src/protocol.ts";

test("checkout info identifies a fork without copying provider extras", () => {
  const source = {
    number: 7, title: "Fix", url: "https://github.com/base/repo/pull/7", baseBranch: "main",
    headBranch: "fix", headSha: "abcdef1234567890", headRepositoryNameWithOwner: "fork/repo", extra: "private",
  };
  const info = checkoutInfo({ cwd: "/repo", host: "github.com", repository: "base/repo", number: 7 }, source, "refs/pull/7/head");
  assert.deepEqual(info, {
    number: 7, title: "Fix", url: "https://github.com/base/repo/pull/7", baseBranch: "main",
    headBranch: "fix", headSha: "abcdef1234567890", headRepositoryNameWithOwner: "fork/repo",
    isCrossRepository: true, headRef: "refs/pull/7/head", headRepositoryCloneUrl: null,
  });
});

test("a provider-reported fork remains a fork when its source repository is unavailable", () => {
  const info = checkoutInfo({ cwd: "/repo", host: "github.com", repository: "base/repo", number: 7 }, {
    number: 7, title: "Fix", url: "https://github.com/base/repo/pull/7", baseBranch: "main", headBranch: "fix", isCrossRepository: true,
  }, "refs/pull/7/head");
  assert.equal(info.isCrossRepository, true);
  assert.equal(info.headRepositoryNameWithOwner, null);
});

test("checkout read refuses extra fields and wrong pull request identity", async () => {
  const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
  let result: Record<string, unknown> = { number: 7, title: "Fix", url: "https://example.test/org/repo/pull/7", baseBranch: "main", headBranch: "fix", headSha: null, headRepositoryNameWithOwner: null, isCrossRepository: false, headRef: "refs/pull/7/head", headRepositoryCloneUrl: null };
  const replies: Array<Record<string, unknown>> = [];
  const driver = { getPullRequest: async () => { throw Error("unexpected"); }, getCheckoutInfo: async () => result } as unknown as ForgeDriver;
  const server = createServer({ makeDriver: () => driver, write: (line, done) => { replies.push(JSON.parse(line)); done(); }, diagnostic: () => {}, exit: () => {} });
  const send = async (id: number, method: string, params: unknown) => { server.handleLine(JSON.stringify({ id, method, params })); await new Promise<void>((resolve) => setImmediate(resolve)); return replies.find((r) => r.id === id); };
  await send(1, "initialize", { protocol: 1, driver: "fake" });
  assert.deepEqual((await send(2, "pr.checkout_info", key))?.result, result);
  result = { ...result, extra: true };
  assert.equal(((await send(3, "pr.checkout_info", key))?.error as { code: string }).code, "transport");
  delete result.extra; result.number = 8;
  assert.equal(((await send(4, "pr.checkout_info", key))?.error as { code: string }).code, "transport");
  await server.close();
});
