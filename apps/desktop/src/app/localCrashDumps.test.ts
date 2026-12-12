import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { startLocalCrashDumps } from "./localCrashDumps.ts";

describe("local crash reports (#5631)", () => {
  it("keeps dumps in <data dir>/crashes, sets the folder before starting and never uploads", () => {
    const calls: unknown[][] = [];
    const result = startLocalCrashDumps({
      mkdir: (path) => void calls.push(["mkdir", path]),
      setCrashDumpsPath: (path) => void calls.push(["crashDumps", path]),
      startCrashReporter: (options) => void calls.push(["start", options]),
    }, "/data");
    assert.deepEqual(calls, [["mkdir", "/data/crashes"], ["crashDumps", "/data/crashes"], ["start", { uploadToServer: false, compress: true }]]);
    assert.equal(result.dir, "/data/crashes");
    assert.match(result.summary, /never uploaded/);
  });

  it("logs why when the reporter cannot start, without throwing", () => {
    const result = startLocalCrashDumps({
      mkdir: () => undefined,
      setCrashDumpsPath: () => undefined,
      startCrashReporter: () => { throw new Error("already started"); },
    }, "/data");
    assert.equal(result.dir, null);
    assert.match(result.summary, /^crash reports: not started: Error: already started$/);
  });
});
