import assert from "node:assert/strict";
import { mkdtemp, mkdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { HELPER_PID_FILENAME, sweepStaleStaging, type LeftoverDeps } from "./updateLeftovers.ts";

const deps: LeftoverDeps = { execFile: async () => ({ stdout: "", stderr: "" }) };

test("an interrupted staging directory is removed and a live helper pid is kept", async () => {
  const dir = await mkdtemp(join(tmpdir(), "goat2-staging-"));
  try {
    const dead = join(dir, "staging-dead");
    const live = join(dir, "staging-live");
    await mkdir(dead);
    await mkdir(live);
    await writeFile(join(dead, HELPER_PID_FILENAME), "2147483647");
    await writeFile(join(live, HELPER_PID_FILENAME), String(process.pid));
    const removed = await sweepStaleStaging(dir, deps, { platform: "linux", minAgeMs: 0 });
    assert.deepEqual(removed, ["staging-dead"]);
    await assert.rejects(stat(dead));
    assert.equal((await stat(live)).isDirectory(), true);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
