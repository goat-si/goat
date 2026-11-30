import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { createFramer } from "../src/framer.ts";
import { parsePullRequestKey } from "../src/validation.ts";

test("rejects PR numbers outside u32", () => {
  assert.throws(() => parsePullRequestKey({ cwd: "/x", host: "h", repository: "r", number: 4_294_967_296 }));
});

test("malformed UTF-8 is discarded without corrupting the next frame", () => {
  const lines: string[] = [];
  const diagnostics: string[] = [];
  const framer = createFramer((line) => lines.push(line), (message) => diagnostics.push(message));
  framer.feed(Buffer.from([0xc3]));
  framer.feed(Buffer.from([0x28, 0x0a, 0x6f, 0x6b, 0x0a]));
  assert.deepEqual(lines, ["ok"]);
  assert.deepEqual(diagnostics, ["Dropping malformed UTF-8 frame"]);
});

test("production refuses seeded fake initialization", () => {
  const result = spawnSync(process.execPath, [fileURLToPath(new URL("../src/main.ts", import.meta.url))], {
    input: JSON.stringify({ id: 1, method: "initialize", params: { protocol: 1, driver: "fake", fake: { pullRequests: [] } } }),
    encoding: "utf8",
  });
  assert.equal(result.status, 0);
  assert.deepEqual(JSON.parse(result.stdout), { id: 1, error: { code: "unavailable", message: "Forge driver unavailable" } });
});
