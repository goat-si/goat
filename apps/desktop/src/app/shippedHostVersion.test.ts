import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { buildInfoHostVersion, parseHostVersionOutput, resolveShippedHostVersion } from "./shippedHostVersion.ts";

describe("shipped host version", () => {
  it("reads build-info.json's hostVersion without running the host binary", async () => {
    let runs = 0;
    const result = await resolveShippedHostVersion({
      build: { hostVersion: "v2026.12.9-nightly.3" },
      hostBinary: "/nowhere/goat2-host",
      run: async () => {
        runs += 1;
        return JSON.stringify({ version: "other" });
      },
    });
    assert.deepEqual(result, { version: "v2026.12.9-nightly.3", source: "build-info" });
    assert.equal(runs, 0);
  });

  it("falls back to an async goat2-host version only when build-info.json has no hostVersion", async () => {
    for (const build of [{}, { hostVersion: "" }, { hostVersion: "  " }, { hostVersion: 7 }, { hostVersion: null }]) {
      const calls: Array<[string, number]> = [];
      const result = await resolveShippedHostVersion({
        build,
        hostBinary: "/repo/target/debug/goat2-host",
        run: async (binary, timeoutMs) => {
          calls.push([binary, timeoutMs]);
          return `${JSON.stringify({ version: "0.0.0-dev+abc" })}\n`;
        },
      });
      assert.deepEqual(result, { version: "0.0.0-dev+abc", source: "host-binary" });
      assert.deepEqual(calls, [["/repo/target/debug/goat2-host", 5_000]]);
    }
  });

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
