import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { applyHostMallocEnv, HOST_MALLOC_MARKER } from "./hostMallocEnv.ts";

describe("host allocator env", () => {
  it("macOS: adds both settings and names them for the host to drop before it starts children", () => {
    const env: NodeJS.ProcessEnv = { PATH: "/usr/bin", GOAT2_HOST_OWNER: "app" };
    applyHostMallocEnv(env, "darwin");
    assert.deepEqual(env, {
      PATH: "/usr/bin",
      GOAT2_HOST_OWNER: "app",
      MallocSpaceEfficient: "1",
      MallocNanoZone: "0",
      [HOST_MALLOC_MARKER]: "MallocSpaceEfficient,MallocNanoZone",
    });
  });

  it("keeps a value the person set and leaves it out of the marker, so their children still get it", () => {
    const env: NodeJS.ProcessEnv = { MallocNanoZone: "1" };
    applyHostMallocEnv(env, "darwin");
    assert.equal(env.MallocNanoZone, "1");
    assert.equal(env.MallocSpaceEfficient, "1");
    assert.equal(env[HOST_MALLOC_MARKER], "MallocSpaceEfficient");
  });

  it("is idempotent: a second call keeps the first marker", () => {
    const env: NodeJS.ProcessEnv = {};
    applyHostMallocEnv(env, "darwin");
    const first = { ...env };
    applyHostMallocEnv(env, "darwin");
    assert.deepEqual(env, first);
  });

  it("changes nothing on Linux or Windows", () => {
    for (const platform of ["linux", "win32"] as const) {
      const env: NodeJS.ProcessEnv = { PATH: "/usr/bin" };
      applyHostMallocEnv(env, platform);
      assert.deepEqual(env, { PATH: "/usr/bin" });
    }
  });
});
