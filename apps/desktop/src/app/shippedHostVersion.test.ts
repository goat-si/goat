import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { buildInfoHostVersion, parseHostVersionOutput, resolveShippedHostVersion } from "./shippedHostVersion.ts";

describe("shipped host version", () => {
  it("answers null when the dev host binary is missing, fails or prints something else", async () => {
    const failing = await resolveShippedHostVersion({
      build: {},
      hostBinary: "/missing",
      run: () => Promise.reject(Object.assign(new Error("spawn ENOENT"), { code: "ENOENT" })),
    });
    assert.deepEqual(failing, { version: null, source: "unknown" });
    const garbage = await resolveShippedHostVersion({ build: {}, hostBinary: "/x", run: async () => "goat2-host 1.0" });
    assert.deepEqual(garbage, { version: null, source: "unknown" });
  });

  it("runs the real fallback asynchronously and survives a binary that does not exist", async () => {
    const pending = resolveShippedHostVersion({ build: {}, hostBinary: "/definitely/not/goat2-host", timeoutMs: 1_000 });
    assert.ok(pending instanceof Promise);
    assert.deepEqual(await pending, { version: null, source: "unknown" });
  });

  it("parses only a JSON version string", () => {
    assert.equal(parseHostVersionOutput('{"version":"1.2.3"}'), "1.2.3");
    assert.equal(parseHostVersionOutput('{"version":""}'), null);
    assert.equal(parseHostVersionOutput("null"), null);
    assert.equal(buildInfoHostVersion({ hostVersion: " v1 " }), "v1");
  });
});
