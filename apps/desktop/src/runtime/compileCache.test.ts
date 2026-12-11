import assert from "node:assert/strict";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  COMPILE_CACHE_MAX_AGE_MS,
  COMPILE_CACHE_READY_FILE,
  COMPILE_CACHE_WARM_CAP_MS,
  compileCacheRoot,
  compileCacheVersionKey,
  compileCacheWarmRequested,
  enableMainCompileCache,
  pruneStaleCompileCaches,
  warmCompileCache,
  type CompileCacheApi,
  type PruneFs,
} from "./compileCache.ts";

const DAY = 24 * 60 * 60 * 1000;
const STATUS = { FAILED: 0, ENABLED: 1, ALREADY_ENABLED: 2, DISABLED: 3 } as const;

function fakeApi(result: { status: number; directory?: string; message?: string } | Error) {
  const enabled: Array<string | undefined> = [];
  let flushed = 0;
  let directory: string | undefined;
  const api: CompileCacheApi = {
    constants: { compileCacheStatus: STATUS },
    enableCompileCache: (dir?: string) => {
      enabled.push(dir);
      if (result instanceof Error) throw result;
      directory = result.directory;
      return result;
    },
    flushCompileCache: () => {
      flushed += 1;
    },
    getCompileCacheDir: () => directory,
  };
  return { api, enabled, flushes: () => flushed, setDir: (dir: string | undefined) => (directory = dir) };
}

describe("main-process compile cache", () => {
  it("keeps the cache in the per-user Caches folder on macOS and next to userData elsewhere", () => {
    const input = { homeDir: "/Users/me", bundleId: "si.goat.goat2.nightly", userDataDir: "/data/desktop" };
    assert.equal(compileCacheRoot({ ...input, platform: "darwin" }), "/Users/me/Library/Caches/si.goat.goat2.nightly/node-compile-cache");
    assert.equal(compileCacheRoot({ ...input, platform: "linux" }), join("/data/desktop", "node-compile-cache"));
    assert.equal(compileCacheRoot({ ...input, platform: "win32" }), join("/data/desktop", "node-compile-cache"));
  });

  it("scopes the cache to the app version and build commit with a file-safe name", () => {
    assert.equal(compileCacheVersionKey("0.0.512", "0123456789ab"), "0.0.512-0123456789ab");
    assert.equal(compileCacheVersionKey("0.0.0", "unknown"), "0.0.0");
    assert.equal(compileCacheVersionKey("1.2.3+build/7", ""), "1.2.3_build_7");
    assert.equal(compileCacheVersionKey("..", "unknown"), "unversioned");
    assert.equal(compileCacheVersionKey("", ""), "unversioned");
    assert.ok(compileCacheVersionKey("9".repeat(200), "c").length <= 80);
  });

  it("enables the cache in the version folder when NODE_COMPILE_CACHE is not set", () => {
    const fake = fakeApi({ status: STATUS.ENABLED, directory: "/c/0.0.1/v24" });
    const outcome = enableMainCompileCache({ api: fake.api, env: {}, root: "/c", versionKey: "0.0.1" });
    assert.deepEqual(fake.enabled, [join("/c", "0.0.1")]);
    assert.deepEqual(outcome, { source: "app", status: "enabled", directory: "/c/0.0.1/v24", versionDir: join("/c", "0.0.1") });
  });

  it("passes NODE_COMPILE_CACHE through: Node picks the person's folder, the app names none", () => {
    const fake = fakeApi({ status: STATUS.ALREADY_ENABLED, directory: "/mine/v24" });
    const outcome = enableMainCompileCache({ api: fake.api, env: { NODE_COMPILE_CACHE: "/mine" }, root: "/c", versionKey: "0.0.1" });
    assert.deepEqual(fake.enabled, [undefined]);
    assert.deepEqual(outcome, { source: "env", status: "already-enabled", directory: "/mine/v24", versionDir: null });
    const empty = fakeApi({ status: STATUS.ENABLED, directory: "/c/0.0.1/v24" });
    enableMainCompileCache({ api: empty.api, env: { NODE_COMPILE_CACHE: "" }, root: "/c", versionKey: "0.0.1" });
    assert.deepEqual(empty.enabled, [join("/c", "0.0.1")], "an empty NODE_COMPILE_CACHE is not set");
  });

  it("reports a disabled or failed cache instead of throwing", () => {
    const disabled = enableMainCompileCache({ api: fakeApi({ status: STATUS.DISABLED }).api, env: {}, root: "/c", versionKey: "k" });
    assert.equal(disabled.status, "disabled");
    assert.equal(disabled.directory, null);
    const failed = enableMainCompileCache({ api: fakeApi({ status: STATUS.FAILED, message: "EACCES" }).api, env: {}, root: "/c", versionKey: "k" });
    assert.deepEqual([failed.status, failed.message], ["failed", "EACCES"]);
    const threw = enableMainCompileCache({ api: fakeApi(new Error("boom")).api, env: {}, root: "/c", versionKey: "k" });
    assert.deepEqual([threw.status, threw.message], ["failed", "boom"]);
  });

  it("skips an AppImage, whose mount path changes at every launch, unless NODE_COMPILE_CACHE names a folder", () => {
    const fake = fakeApi({ status: STATUS.ENABLED, directory: "/c/k/v24" });
    const skipped = enableMainCompileCache({ api: fake.api, env: { APPIMAGE: "/home/me/GOAT.AppImage" }, root: "/c", versionKey: "k" });
    assert.deepEqual([skipped.status, skipped.directory, skipped.message], ["skipped", null, "APPIMAGE"]);
    assert.deepEqual(fake.enabled, []);
    const chosen = enableMainCompileCache({ api: fake.api, env: { APPIMAGE: "/x", NODE_COMPILE_CACHE: "/mine" }, root: "/c", versionKey: "k" });
    assert.equal(chosen.source, "env");
    assert.deepEqual(fake.enabled, [undefined]);
  });

  it("asks for a warm run only with GOAT2_WARM_COMPILE_CACHE=1", () => {
    assert.equal(compileCacheWarmRequested({ GOAT2_WARM_COMPILE_CACHE: "1" }), true);
    assert.equal(compileCacheWarmRequested({ GOAT2_WARM_COMPILE_CACHE: "true" }), false);
    assert.equal(compileCacheWarmRequested({}), false);
  });
});

describe("compile cache pruning", () => {
  const NOW = 1_800_000_000_000;
  function fakeFs(entries: Array<{ name: string; dir?: boolean; link?: boolean; ageMs: number }>) {
    const removed: string[] = [];
    const touched: string[] = [];
    const fs: PruneFs = {
      readdir: async () =>
        entries.map((entry) => ({
          name: entry.name,
          isDirectory: () => entry.dir !== false && entry.link !== true,
          isSymbolicLink: () => entry.link === true,
        })),
      stat: async (path) => {
        const entry = entries.find((candidate) => join("/c", candidate.name) === path);
        if (entry === undefined) throw new Error("ENOENT " + path);
        return { mtimeMs: NOW - entry.ageMs };
      },
      rm: async (path) => {
        removed.push(path);
      },
      utimes: async (path) => {
        touched.push(path);
      },
    };
    return { fs, removed, touched };
  }

  it("removes other versions' folders older than 7 days and keeps the current one", async () => {
    const { fs, removed, touched } = fakeFs([
      { name: "0.0.9-current", ageMs: 30 * DAY },
      { name: "0.0.8-old", ageMs: 8 * DAY },
      { name: "0.0.7-recent", ageMs: 2 * DAY },
      { name: "0.0.6-edge", ageMs: 7 * DAY },
      { name: "notes.txt", dir: false, ageMs: 90 * DAY },
      { name: "linked", link: true, ageMs: 90 * DAY },
      { name: "weird name", ageMs: 90 * DAY },
    ]);
    const result = await pruneStaleCompileCaches({ root: "/c", keep: "0.0.9-current", nowMs: NOW, fs });
    assert.equal(COMPILE_CACHE_MAX_AGE_MS, 7 * DAY);
    assert.deepEqual(removed, [join("/c", "0.0.8-old")]);
    assert.deepEqual(result.removed, ["0.0.8-old"]);
    assert.deepEqual(touched, [join("/c", "0.0.9-current")], "the current folder is marked as used today");
  });

  it("does nothing when the cache folder does not exist yet", async () => {
    const fs: PruneFs = {
      readdir: async () => {
        throw Object.assign(new Error("ENOENT"), { code: "ENOENT" });
      },
      stat: async () => ({ mtimeMs: 0 }),
      rm: async () => assert.fail("nothing to remove"),
      utimes: async () => undefined,
    };
    assert.deepEqual(await pruneStaleCompileCaches({ root: "/c", keep: "k", nowMs: NOW, fs }), { removed: [] });
  });
});

describe("compile cache warm run", () => {
  function fakeClock() {
    let seq = 0;
    const timers = new Map<number, () => void>();
    return {
      now: () => 0,
      setTimer: (run: () => void, _ms: number): unknown => {
        seq += 1;
        timers.set(seq, run);
        return seq;
      },
      clearTimer: (handle: unknown) => void timers.delete(handle as number),
      fireAll: () => {
        for (const [id, run] of [...timers]) {
          timers.delete(id);
          run();
        }
      },
      pending: () => timers.size,
    };
  }

  it("loads every lazy chunk, flushes, then writes .ready", async () => {
    const fake = fakeApi({ status: STATUS.ENABLED });
    fake.setDir("/cache/v24");
    const imported: string[] = [];
    const removed: string[] = [];
    const written: Array<[string, string]> = [];
    const clock = fakeClock();
    const outcome = await warmCompileCache({
      api: fake.api,
      distDir: "/app/dist",
      entryFile: "main.js",
      listDir: async () => ["main.js", "mainSubsystems-a1.js", "preload.cjs", "node_modules", "ScreenTabOps-b2.js"],
      importChunk: async (path) => void imported.push(path),
      writeFile: async (path, text) => void written.push([path, text]),
      removeFile: async (path) => void removed.push(path),
      clock,
      capMs: COMPILE_CACHE_WARM_CAP_MS,
    });
    assert.deepEqual(imported, [join("/app/dist", "ScreenTabOps-b2.js"), join("/app/dist", "mainSubsystems-a1.js")]);
    assert.equal(fake.flushes(), 1);
    assert.equal(outcome.ready, true);
    assert.deepEqual(removed, [join("/cache/v24", COMPILE_CACHE_READY_FILE)], "an older marker goes first");
    assert.equal(written.length, 1);
    assert.equal(written[0]?.[0], join("/cache/v24", COMPILE_CACHE_READY_FILE));
    const ready = JSON.parse(written[0]?.[1] ?? "{}") as { loaded: string[] };
    assert.deepEqual(ready.loaded, ["ScreenTabOps-b2.js", "mainSubsystems-a1.js"]);
    assert.equal(clock.pending(), 0, "the cap timer is cleared");
  });

  it("writes no .ready when a chunk failed to load or the flush failed", async () => {
    for (const failure of ["chunk", "flush"] as const) {
      const fake = fakeApi({ status: STATUS.ENABLED });
      fake.setDir("/cache/v24");
      if (failure === "flush") {
        fake.api.flushCompileCache = () => {
          throw new Error("EROFS");
        };
      }
      const written: string[] = [];
      const outcome = await warmCompileCache({
        api: fake.api,
        distDir: "/app/dist",
        entryFile: "main.js",
        listDir: async () => ["main.js", "a.js", "b.js"],
        importChunk: async (path) => {
          if (failure === "chunk" && path.endsWith("b.js")) throw new Error("needs ready");
        },
        writeFile: async (path) => void written.push(path),
        removeFile: async () => undefined,
        clock: fakeClock(),
        capMs: COMPILE_CACHE_WARM_CAP_MS,
      });
      assert.equal(outcome.ready, false, failure);
      assert.deepEqual(outcome.failed, failure === "chunk" ? ["b.js"] : []);
      assert.deepEqual(written, []);
    }
  });

  it("stops at the 60 s cap: flushes what compiled and writes no .ready", async () => {
    const fake = fakeApi({ status: STATUS.ENABLED });
    fake.setDir("/cache/v24");
    const written: string[] = [];
    const clock = fakeClock();
    const running = warmCompileCache({
      api: fake.api,
      distDir: "/app/dist",
      entryFile: "main.js",
      listDir: async () => ["main.js", "hang-a.js"],
      importChunk: () => new Promise(() => undefined),
      writeFile: async (path) => void written.push(path),
      removeFile: async () => undefined,
      clock,
      capMs: COMPILE_CACHE_WARM_CAP_MS,
    });
    await new Promise<void>((resolve) => setImmediate(resolve));
    clock.fireAll();
    const outcome = await running;
    assert.equal(outcome.timedOut, true);
    assert.equal(outcome.ready, false);
    assert.equal(fake.flushes(), 1);
    assert.deepEqual(written, []);
  });

  it("writes no .ready when the compile cache is off", async () => {
    const fake = fakeApi({ status: STATUS.DISABLED });
    fake.setDir(undefined);
    const outcome = await warmCompileCache({
      api: fake.api,
      distDir: "/app/dist",
      entryFile: "main.js",
      listDir: async () => assert.fail("nothing is loaded without a cache"),
      importChunk: async () => undefined,
      writeFile: async () => assert.fail("no .ready without a cache"),
      removeFile: async () => assert.fail("no cache folder to clean"),
      clock: fakeClock(),
      capMs: COMPILE_CACHE_WARM_CAP_MS,
    });
    assert.equal(outcome.ready, false);
  });
});
