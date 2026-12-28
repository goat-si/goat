import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { GPU_CRASH_THRESHOLD, isGpuCrash, recordGpuCrash, shouldDisableHardwareAcceleration } from "./gpuCrashFallback.ts";

function memoryFs() {
  let contents: string | undefined;
  return {
    readFileSync: () => {
      if (contents === undefined) throw new Error("missing");
      return contents;
    },
    writeFileSync: (_path: string, data: string) => {
      contents = data;
    },
  };
}

describe("GPU crash fallback", () => {
  it("counts only rapid GPU crashes and persists the CPU fallback", () => {
    const fs = memoryFs();
    for (let i = 0; i < GPU_CRASH_THRESHOLD - 1; i += 1) {
      assert.equal(recordGpuCrash("state", 10_000 + i, fs).relaunch, false);
    }
    assert.equal(recordGpuCrash("state", 10_002, fs).relaunch, true);
    assert.equal(shouldDisableHardwareAcceleration("state", 10_003, fs), true);
    assert.equal(recordGpuCrash("state", 100_000, fs).relaunch, false);
  });

  it("does not count renderer exits, clean exits, or killed GPU processes", () => {
    assert.equal(isGpuCrash({ type: "renderer", reason: "crashed" }), false);
    assert.equal(isGpuCrash({ type: "GPU", reason: "clean-exit" }), false);
    assert.equal(isGpuCrash({ type: "GPU", reason: "killed" }), false);
    assert.equal(isGpuCrash({ type: "GPU", reason: "crashed" }), true);
  });

  it("does not throw or request a relaunch when persistence is unavailable", () => {
    const fs = memoryFs();
    fs.writeFileSync = () => { throw new Error("read-only"); };
    assert.doesNotThrow(() => {
      for (let i = 0; i < GPU_CRASH_THRESHOLD; i += 1) recordGpuCrash("read-only", 20_000 + i, fs);
    });
    assert.equal(recordGpuCrash("read-only", 20_003, fs).relaunch, false);
  });
});
