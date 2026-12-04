import assert from "node:assert/strict";
import { test } from "node:test";
import * as Effect from "effect/Effect";
import { runProviderWrite } from "../src/drivers/provider-writes.ts";

test("provider comment uses the requested identity exactly once", async () => {
  let calls = 0;
  const key = { cwd: "/repo", host: "example.test", repository: "org/repo", number: 7 };
  const provider = { comment: (input: unknown) => { calls++; assert.deepEqual(input, { ...key, body: "hello" }); return Effect.void; } };
  const result = await runProviderWrite(provider as never, "pr.comment", key, { body: "hello" }, (effect) => Effect.runPromise(effect as Effect.Effect<unknown>) as never, () => {});
  assert.deepEqual(result, {});
  assert.equal(calls, 1);
});
