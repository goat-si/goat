import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { defaultDataDirs } from "../app/desktopChannel.ts";
import { BENCH_DEFAULT_IDLE_MS, benchConfigFromEnv } from "./benchConfig.ts";

const POSIX = { defaultDataDirs: ["/home/u/.goat2", "/home/u/.goat2-dev", "/Users/real/.goat2"], platform: "darwin" as NodeJS.Platform };
const ok = { GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "/tmp/run/marks.fifo", GOAT2_DATA_DIR: "/tmp/run/data" };

const refused = (env: Record<string, string>, ctx = POSIX): string => {
  const result = benchConfigFromEnv(env, ctx);
  assert.ok(result !== null && "refused" in result, JSON.stringify(result));
  return result.refused;
};

describe("bench mode config", () => {
  it("is null, with nothing to do, when no bench variable is set", () => {
    assert.equal(benchConfigFromEnv({ GOAT2_DATA_DIR: "/tmp/x", HOME: "/home/u" }, POSIX), null);
  });

  it("turns on only with GOAT2_BENCH=1, an absolute sink and a scratch data dir", () => {
    assert.deepEqual(benchConfigFromEnv(ok, POSIX), { config: { sinkPath: "/tmp/run/marks.fifo", scenario: "startup", idleMs: BENCH_DEFAULT_IDLE_MS, sampleMs: null } });
    assert.deepEqual(benchConfigFromEnv({ ...ok, GOAT2_BENCH_SCENARIO: "soak", GOAT2_BENCH_SAMPLE_MS: "5000", GOAT2_BENCH_IDLE_MS: "100" }, POSIX), {
      config: { sinkPath: "/tmp/run/marks.fifo", scenario: "soak", idleMs: 100, sampleMs: 5000 },
    });
  });

  it("refuses every partial or unsafe setting, naming why", () => {
    assert.match(refused({ GOAT2_BENCH_MARKS: "/tmp/m.fifo", GOAT2_DATA_DIR: "/tmp/d" }), /GOAT2_BENCH=1 is required/u);
    assert.match(refused({ ...ok, GOAT2_BENCH: "true" }), /GOAT2_BENCH=1 is required/u);
    assert.match(refused({ GOAT2_BENCH: "1", GOAT2_DATA_DIR: "/tmp/d" }), /GOAT2_BENCH_MARKS is not set/u);
    assert.match(refused({ ...ok, GOAT2_BENCH_MARKS: "marks.fifo" }), /absolute path to a FIFO/u);
    assert.match(refused({ ...ok, GOAT2_DATA_DIR: "" }), /GOAT2_DATA_DIR set to an absolute scratch folder/u);
    assert.match(refused({ GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "/tmp/m.fifo" }), /GOAT2_DATA_DIR set to an absolute scratch folder/u);
    assert.match(refused({ ...ok, GOAT2_DATA_DIR: "/home/u/.goat2/" }), /never runs in a channel.s own data folder/u);
    assert.match(refused({ ...ok, GOAT2_DATA_DIR: "/home/u/x/../.goat2" }), /never runs in a channel.s own data folder/u);
    assert.match(refused({ ...ok, GOAT2_DATA_DIR: "/HOME/U/.GOAT2" }), /never runs in a channel.s own data folder/u, "macOS file systems ignore case");
    assert.match(refused({ ...ok, GOAT2_DATA_DIR: "/home/u/.goat2-dev" }), /never runs in a channel.s own data folder/u, "another channel's folder");
    assert.match(refused({ ...ok, GOAT2_DATA_DIR: "/Users/real/.goat2" }), /never runs in a channel.s own data folder/u, "the account's home, whatever HOME says");
    assert.match(refused({ ...ok, GOAT2_BENCH_SCENARIO: "inspect" }), /must be one of startup, first-word, typing, soak/u);
    assert.match(refused({ ...ok, GOAT2_BENCH_IDLE_MS: "5" }), /between 10 and 600000/u);
    assert.match(refused({ ...ok, GOAT2_BENCH_IDLE_MS: "1e3" }), /whole number/u);
  });

  it("refuses Windows default folders even when USERPROFILE is missing", { skip: process.platform !== "win32" }, () => {
    const bench = { GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "\\\\.\\pipe\\goat2-ademark-ab12", GOAT2_BENCH_SCENARIO: "first-word" };
    for (const profile of [
      { HOME: "D:\\alice" },
      { HOME: "C:\\other-tool", HOMEDRIVE: "D:", HOMEPATH: "\\alice" },
      { HOME: "C:\\other-tool", USERPROFILE: "D:\\alice" },
    ]) {
      for (const home of ["D:\\alice", "C:\\os", "C:\\account"]) {
        for (const folder of [".goat2", ".goat2-dev", ".goat2-release"]) {
          const env = { ...bench, ...profile, GOAT2_HOME: "C:\\override", GOAT2_DATA_DIR: home + "\\" + folder };
          const defaults = defaultDataDirs(env, "C:\\os", "C:\\account");
          assert.match(refused(env, { platform: "win32", defaultDataDirs: defaults }), /channel's own/u);
        }
      }
    }
  });

  it("Windows: only a named pipe is a sink", () => {
    const win = { defaultDataDirs: ["C:\\Users\\u\\.goat2"], platform: "win32" as NodeJS.Platform };
    const env = { GOAT2_BENCH: "1", GOAT2_BENCH_MARKS: "\\\\.\\pipe\\goat2-ademark-ab12", GOAT2_DATA_DIR: "C:\\scratch\\data" };
    const result = benchConfigFromEnv(env, win);
    assert.ok(result !== null && "config" in result, JSON.stringify(result));
    assert.match(refused({ ...env, GOAT2_BENCH_MARKS: "C:\\scratch\\marks.ndjson" }, win), /pipe/u);
  });
});

