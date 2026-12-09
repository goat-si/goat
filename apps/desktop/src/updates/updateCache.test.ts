import assert from "node:assert/strict";
import { mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { pruneUpdateCache, renameWithTransientRetry } from "./updateCache.ts";

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()?.();
});

function errno(code: string): NodeJS.ErrnoException {
  return Object.assign(new Error(code + ": operation not permitted, rename"), { code });
}

describe("renameWithTransientRetry (#4764)", () => {
  it("rides out a scanner holding the verified download for a moment", async () => {
    const tries: string[] = [];
    const sleeps: number[] = [];
    await renameWithTransientRetry("a.part", "a.exe", {
      rename: async (from, to) => {
        tries.push(from + ">" + to);
        if (tries.length <= 3) throw errno(["EPERM", "EBUSY", "EACCES"][tries.length - 1] as string);
      },
      sleep: async (ms) => {
        sleeps.push(ms);
      },
    });
    assert.equal(tries.length, 4);
    assert.deepEqual(sleeps, [100, 200, 400]);
  });

  it("gives up after its attempts with the last error, and never retries other errors", async () => {
    let tries = 0;
    const sleeps: number[] = [];
    await assert.rejects(
      renameWithTransientRetry("a", "b", { rename: async () => { tries++; throw errno("EBUSY"); }, sleep: async (ms) => { sleeps.push(ms); } }),
      { code: "EBUSY" },
    );
    assert.equal(tries, 10);
    assert.deepEqual(sleeps, [100, 200, 400, 800, 1000, 1000, 1000, 1000, 1000]);
    tries = 0;
    await assert.rejects(renameWithTransientRetry("a", "b", { rename: async () => { tries++; throw errno("ENOENT"); }, sleep: async () => undefined }), { code: "ENOENT" });
    assert.equal(tries, 1);
  });
});

describe("pruneUpdateCache on Windows (#4764)", () => {
  it("keeps a handed-off setup.exe whose recorded path differs only in case", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-update-cache-"));
    cleanups.push(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, "GOAT-setup.exe"), "x");
    await writeFile(join(dir, "old-setup.exe"), "x");
    const recorded = join(dir, "GOAT-setup.exe").toUpperCase();
    const removed = await pruneUpdateCache({ cacheDir: dir, keep: [recorded], partialMaxAgeMs: 0, now: Date.now(), mayContinue: () => true, platform: "win32" });
    assert.deepEqual(removed, ["old-setup.exe"]);
    assert.deepEqual(await readdir(dir), ["GOAT-setup.exe"]);
  });

  it("still compares exactly where file names are case-sensitive", async () => {
    const dir = await mkdtemp(join(tmpdir(), "goat2-update-cache-"));
    cleanups.push(() => rm(dir, { recursive: true, force: true }));
    await writeFile(join(dir, "GOAT-setup.AppImage"), "x");
    const removed = await pruneUpdateCache({ cacheDir: dir, keep: [join(dir, "goat-setup.appimage")], partialMaxAgeMs: 0, now: Date.now(), mayContinue: () => true, platform: "linux" });
    assert.deepEqual(removed, ["GOAT-setup.AppImage"]);
  });
});
