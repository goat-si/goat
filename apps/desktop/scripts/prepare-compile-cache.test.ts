import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readdir, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { machine, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { describe, it } from "node:test";
import { BOOT_CHUNKS_FILE, COMPILE_CACHE_DIR_NAME, PREPARED_MANIFEST_FILE } from "../src/runtime/compileCache.ts";
import { packDirectoryToAsar } from "./pack-app-asar.ts";
import {
  appTreeChanges,
  asarDistChunks,
  checkPreparedCompileCache,
  compileCacheWarmGuard,
  describePreparedCompileCache,
  nativeArch,
  packagedAppLayout,
  parsePrepareArgs,
  prepareBundledCompileCache,
  snapshotAppTree,
  spawnWarmRun,
  verifyPreparedCompileCache,
  warmArguments,
  warmEnvironment,
  type PreparedListingEntry,
  type TargetPlatform,
  type WarmRunner,
} from "./prepare-compile-cache.ts";

const RUNTIME = { electron: "45.5.0", node: "v24.22.3", platform: "linux", arch: "x64", v8Tag: 3825254655 };
const manifestOf = (over: Record<string, unknown> = {}, entries = [["a.js", "0000000a"], ["b.js", "0000000b"]]) =>
  JSON.stringify({
    format: 1, versionKey: "0.2.0-abc123", runtime: RUNTIME,
    entries: entries.map(([chunk, file]) => ({ module: "app.asar/dist/" + chunk, file })), ...over,
  });
const files = (...names: string[]): PreparedListingEntry[] => [
  { name: PREPARED_MANIFEST_FILE, kind: "file", size: 300 },
  ...names.map((name) => ({ name, kind: "file" as const, size: 4096 })),
];
const EXPECTED = { platform: "linux", arch: "x64", versionKey: "0.2.0-abc123", electron: "45.5.0", chunks: ["a.js", "b.js"] } as const;

describe("packaged app layout", () => {
  it("resolves Windows paths with spaces and non-ASCII names", () => {
    assert.deepEqual(packagedAppLayout("win32", "C:\\Users\\Jun Ho\\빌드\\app", "GOAT 2 (Nightly).exe"), {
      resourcesDir: "C:\\Users\\Jun Ho\\빌드\\app\\resources",
      executable: "C:\\Users\\Jun Ho\\빌드\\app\\GOAT 2 (Nightly).exe",
      preparedDir: "C:\\Users\\Jun Ho\\빌드\\app\\resources\\" + COMPILE_CACHE_DIR_NAME,
    });
  });

  it("resolves a Linux tarball folder", () => {
    assert.deepEqual(packagedAppLayout("linux", "/home/jun ho/빌드/GOAT-2-nightly-0.2.0-abc-linux-x64", "goat2-desktop-nightly"), {
      resourcesDir: "/home/jun ho/빌드/GOAT-2-nightly-0.2.0-abc-linux-x64/resources",
      executable: "/home/jun ho/빌드/GOAT-2-nightly-0.2.0-abc-linux-x64/goat2-desktop-nightly",
      preparedDir: "/home/jun ho/빌드/GOAT-2-nightly-0.2.0-abc-linux-x64/resources/" + COMPILE_CACHE_DIR_NAME,
    });
  });

  it("resolves a macOS bundle", () => {
    assert.deepEqual(packagedAppLayout("darwin", "/Users/jun ho/빌드/GOAT 2 (Nightly).app", "GOAT 2 (Nightly)"), {
      resourcesDir: "/Users/jun ho/빌드/GOAT 2 (Nightly).app/Contents/Resources",
      executable: "/Users/jun ho/빌드/GOAT 2 (Nightly).app/Contents/MacOS/GOAT 2 (Nightly)",
      preparedDir: "/Users/jun ho/빌드/GOAT 2 (Nightly).app/Contents/Resources/" + COMPILE_CACHE_DIR_NAME,
    });
  });
});

describe("prepare run guard", () => {
  it("names the CPU os.machine() reports", () => {
    for (const name of ["x86_64", "AMD64", "x64"]) assert.equal(nativeArch(name), "x64", name);
    for (const name of ["aarch64", "arm64", "ARM64", "armv8l"]) assert.equal(nativeArch(name), "arm64", name);
    assert.equal(nativeArch("riscv64"), null);
  });

  it("runs only where the target runs natively, and says why not", () => {
    assert.deepEqual(compileCacheWarmGuard({ platform: "linux", machine: "x86_64" }, { platform: "linux", arch: "x64" }), { run: true });
    assert.deepEqual(compileCacheWarmGuard({ platform: "win32", machine: "ARM64" }, { platform: "win32", arch: "arm64" }), { run: true });
    assert.deepEqual(compileCacheWarmGuard({ platform: "darwin", machine: "arm64" }, { platform: "darwin", arch: "arm64" }), { run: true });
    assert.deepEqual(compileCacheWarmGuard({ platform: "darwin", machine: "x86_64" }, { platform: "darwin", arch: "arm64" }), {
      run: false, reason: "a darwin-arm64 app does not run natively on darwin-x64",
    });
    assert.deepEqual(compileCacheWarmGuard({ platform: "darwin", machine: "arm64" }, { platform: "darwin", arch: "x64" }), {
      run: false, reason: "a darwin-x64 app does not run natively on darwin-arm64",
    });
    assert.deepEqual(compileCacheWarmGuard({ platform: "linux", machine: "x86_64" }, { platform: "linux", arch: "arm64" }), {
      run: false, reason: "a linux-arm64 app does not run natively on linux-x64",
    });
    assert.deepEqual(compileCacheWarmGuard({ platform: "linux", machine: "x86_64" }, { platform: "win32", arch: "x64" }), {
      run: false, reason: "a win32-x64 app does not run on linux",
    });
    assert.deepEqual(compileCacheWarmGuard({ platform: "linux", machine: "riscv64" }, { platform: "linux", arch: "x64" }), {
      run: false, reason: "unknown CPU riscv64",
    });
  });
});

describe("prepare run environment", () => {
  const inherited = {
    PATH: "/usr/bin", DISPLAY: ":0", SystemRoot: "C:\\Windows", GOAT2_DATA_DIR: "/home/me/.goat2", GOAT2_HOST_TOKEN: "t",
    GOAT2_HOST_PORT: "3875", NODE_OPTIONS: "--inspect", ELECTRON_RUN_AS_NODE: "1", NODE_COMPILE_CACHE: "/x", HOME: "/home/me",
  };

  it("builds the whole environment from scratch: no host identity, NODE_OPTIONS or RunAsNode", () => {
    const env = warmEnvironment("linux", "/scratch", inherited);
    assert.deepEqual(env, {
      PATH: "/usr/bin", DISPLAY: ":0", HOME: "/scratch/home", TMPDIR: "/scratch/tmp",
      GOAT2_DATA_DIR: "/scratch/data", GOAT2_WARM_COMPILE_CACHE: "prepare",
    });
  });

  it("gives Windows its system folders and a scratch profile", () => {
    const env = warmEnvironment("win32", "C:\\scratch dir\\빌드", { ...inherited, Path: "C:\\Windows\\system32" });
    assert.equal(env["SystemRoot"], "C:\\Windows");
    assert.equal(env["USERPROFILE"], "C:\\scratch dir\\빌드\\home");
    assert.equal(env["LOCALAPPDATA"], "C:\\scratch dir\\빌드\\home\\AppData\\Local");
    assert.equal(env["GOAT2_DATA_DIR"], "C:\\scratch dir\\빌드\\data");
    for (const name of ["NODE_OPTIONS", "ELECTRON_RUN_AS_NODE", "NODE_COMPILE_CACHE", "GOAT2_HOST_TOKEN", "GOAT2_HOST_PORT", "HOME", "DISPLAY"]) {
      assert.equal(env[name], undefined, name);
    }
  });

  it("isolates macOS with CFFIXED_USER_HOME, HOME, TMPDIR, and GOAT2_DATA_DIR and strips ambient vars", () => {
    const env: Record<string, string | undefined> = warmEnvironment("darwin", "/tmp/scratch dir/빌드", { ...inherited, LANG: "en_US.UTF-8" });
    for (const name of ["NODE_OPTIONS", "ELECTRON_RUN_AS_NODE", "NODE_COMPILE_CACHE", "GOAT2_HOST_TOKEN", "GOAT2_HOST_PORT", "DISPLAY", "SystemRoot"]) {
      assert.equal(env[name], undefined, name);
    }
    assert.deepEqual(env, {
      PATH: "/usr/bin",
      LANG: "en_US.UTF-8",
      HOME: "/tmp/scratch dir/빌드/home",
      CFFIXED_USER_HOME: "/tmp/scratch dir/빌드/home",
      TMPDIR: "/tmp/scratch dir/빌드/tmp",
      GOAT2_DATA_DIR: "/tmp/scratch dir/빌드/data",
      GOAT2_WARM_COMPILE_CACHE: "prepare",
    });
  });

  it("passes the switches a run without GPU, set-uid sandbox or display needs", () => {
    assert.deepEqual(warmArguments("linux", {}), ["--no-sandbox", "--disable-gpu", "--ozone-platform=headless"]);
    assert.deepEqual(warmArguments("linux", { WAYLAND_DISPLAY: "wayland-0" }), ["--no-sandbox", "--disable-gpu"]);
    assert.deepEqual(warmArguments("win32", {}), ["--disable-gpu"]);
    assert.deepEqual(warmArguments("darwin", {}), ["--disable-gpu"]);
  });
});

describe("prepared cache check", () => {
  it("tells added, removed and rewritten app files apart, and leaves the prepared folder out", async () => {
    const root = await mkdtemp(join(tmpdir(), "goat2-app-tree-"));
    try {
      await mkdir(join(root, "resources", COMPILE_CACHE_DIR_NAME), { recursive: true });
      await writeFile(join(root, "keep.txt"), "a");
      await writeFile(join(root, "gone.txt"), "a");
      await writeFile(join(root, "resources", "app.asar"), "asar");
      const before = await snapshotAppTree(root, "resources/" + COMPILE_CACHE_DIR_NAME);
      await writeFile(join(root, "resources", COMPILE_CACHE_DIR_NAME, "0000000a"), "cache");
      await rm(join(root, "gone.txt"));
      await writeFile(join(root, "resources", "app.asar"), "asar, longer");
      await writeFile(join(root, "new.log"), "x");
      assert.deepEqual(appTreeChanges(before, await snapshotAppTree(root, "resources/" + COMPILE_CACHE_DIR_NAME)), [
        "added new.log", "removed gone.txt", "rewrote resources/app.asar",
      ]);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  it("accepts a complete cache for this package", () => {
    assert.deepEqual(verifyPreparedCompileCache(files("0000000a", "0000000b"), manifestOf(), EXPECTED), []);
  });

  it("names every way a cache can fall short", () => {
    assert.deepEqual(verifyPreparedCompileCache(files(), null, EXPECTED), ["no manifest.json"]);
    assert.deepEqual(verifyPreparedCompileCache(files("0000000a"), manifestOf({}, [["a.js", "0000000a"]]), EXPECTED), ["no entry for app.asar/dist/b.js"]);
    assert.deepEqual(
      verifyPreparedCompileCache(files("0000000a", "0000000b", "0000000c"), manifestOf({}, [["a.js", "0000000a"], ["b.js", "0000000b"], ["c.js", "0000000c"]]), EXPECTED),
      ["entries for chunks the package lacks: app.asar/dist/c.js"],
    );
    assert.deepEqual(
      verifyPreparedCompileCache([...files("0000000a"), { name: "0000000b", kind: "file", size: 0 }], manifestOf(), EXPECTED),
      ["entry file 0000000b missing or empty"],
    );
    assert.deepEqual(
      verifyPreparedCompileCache([...files("0000000a", "0000000b"), { name: "v24.22.3-x64-e400b4ff", kind: "dir", size: 0 }, { name: ".ready", kind: "file", size: 2 }], manifestOf(), EXPECTED),
      ["unlisted files: v24.22.3-x64-e400b4ff/, .ready"],
    );
    assert.deepEqual(verifyPreparedCompileCache(files("0000000a", "0000000b"), manifestOf({ runtime: { ...RUNTIME, arch: "arm64" } }), EXPECTED), [
      "made on linux-arm64, package is linux-x64",
    ]);
    assert.deepEqual(verifyPreparedCompileCache(files("0000000a", "0000000b"), manifestOf({ runtime: { ...RUNTIME, electron: "44.0.0" } }), EXPECTED), [
      "made by Electron 44.0.0, package ships 45.5.0",
    ]);
    assert.deepEqual(verifyPreparedCompileCache(files("0000000a", "0000000b"), manifestOf({ versionKey: "0.1.0-old" }), EXPECTED), [
      "made for 0.1.0-old, package is 0.2.0-abc123",
    ]);
    assert.deepEqual(
      verifyPreparedCompileCache([...files("0000000a", "0000000b"), { name: "._manifest.json", kind: "file", size: 128 }, { name: "extra.dSYM", kind: "dir", size: 0 }], manifestOf(), EXPECTED),
      ["unlisted files: ._manifest.json, extra.dSYM/"],
    );
  });

  it("reads lazy dist/*.js chunks directly from app.asar and ignores main.js, preload.cjs, and nested directories", async () => {
    const root = await mkdtemp(join(tmpdir(), "goat2-asar-chunks-"));
    try {
      const stageDir = join(root, "stage");
      await mkdir(join(stageDir, "dist", "node_modules", "pkg"), { recursive: true });
      await writeFile(join(stageDir, "package.json"), '{"type":"module","main":"dist/main.js"}\n');
      await writeFile(join(stageDir, "dist", "main.js"), "export {};\n");
      await writeFile(join(stageDir, "dist", "b-chunk.js"), "export const b = 1;\n");
      await writeFile(join(stageDir, "dist", "a-chunk.js"), "export const a = 1;\n");
      await writeFile(join(stageDir, "dist", "preload.cjs"), "module.exports = {};\n");
      await writeFile(join(stageDir, "dist", "node_modules", "pkg", "index.js"), "export const p = 1;\n");
      const asarPath = join(root, "app.asar");
      packDirectoryToAsar(stageDir, asarPath);
      assert.deepEqual(await asarDistChunks(asarPath), { status: "chunks", chunks: ["a-chunk.js", "b-chunk.js"] });
      assert.deepEqual(await asarDistChunks(join(root, "missing.asar")), { status: "missing" });
      await writeFile(join(root, "corrupt.asar"), "not-an-asar");
      const corrupt = await asarDistChunks(join(root, "corrupt.asar"));
      assert.equal(corrupt.status, "error");
      // With boot-chunks.json listing static boot siblings (e.g. rolldown-runtime-*.js), only lazy chunks remain.
      await writeFile(join(stageDir, "dist", "rolldown-runtime-test.js"), "export const r = 1;\n");
      await writeFile(join(stageDir, "dist", BOOT_CHUNKS_FILE), JSON.stringify(["main.js", "rolldown-runtime-test.js"]) + "\n");
      const withBootAsar = join(root, "app-boot.asar");
      packDirectoryToAsar(stageDir, withBootAsar);
      assert.deepEqual(await asarDistChunks(withBootAsar), { status: "chunks", chunks: ["a-chunk.js", "b-chunk.js"] });
      // Corrupt boot-chunks.json fails closed instead of silently skipping validation.
      await writeFile(join(stageDir, "dist", BOOT_CHUNKS_FILE), "{bad json");
      const badBootAsar = join(root, "app-bad-boot.asar");
      packDirectoryToAsar(stageDir, badBootAsar);
      assert.equal((await asarDistChunks(badBootAsar)).status, "error");
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  it("parses CLI arguments strictly for packaging hooks", () => {
    const parsed = parsePrepareArgs([
      "--platform", "darwin",
      "--arch", "arm64",
      "--app", "/tmp/GOAT 2 (Nightly).app",
      "--exe", "GOAT 2 (Nightly)",
      "--version", "0.2.0-nightly.20261213.1",
      "--commit", "0123456789ab",
      "--electron-version", "45.5.0",
    ]);
    assert.deepEqual(parsed, {
      platform: "darwin",
      arch: "arm64",
      appPath: "/tmp/GOAT 2 (Nightly).app",
      exeName: "GOAT 2 (Nightly)",
      version: "0.2.0-nightly.20261213.1",
      commit: "0123456789ab",
      electronVersion: "45.5.0",
    });
    assert.throws(() => parsePrepareArgs(["--platform", "freebsd"]));
    assert.throws(() => parsePrepareArgs(["--platform", "darwin"]));
    assert.throws(() => parsePrepareArgs(["--unknown"]));
  });
});

describe("prepareBundledCompileCache", () => {
  it("does not wait for a helper that keeps the app's output open after it exited", async () => {
    const root = await mkdtemp(join(tmpdir(), "goat2-warm-drain-"));
    const pidFile = join(root, "grandchild.pid");
    // The app starts a helper that inherits its stdout/stderr and lives on, writes the helper's pid, then exits.
    const app = [
      "const { spawn } = require('node:child_process'); const { writeFileSync, renameSync } = require('node:fs');",
      // discipline-allow: test-fixed-sleep the helper's own lifetime (killed by the test), not a wait in the test
      "const g = spawn(process.execPath, ['-e', 'setTimeout(() => {}, 60000)'], { stdio: ['ignore', 'inherit', 'inherit'] });",
      "writeFileSync(process.argv[1] + '.tmp', String(g.pid)); renameSync(process.argv[1] + '.tmp', process.argv[1]);",
      "g.unref(); process.exit(0);",
    ].join("\n");
    let grandchild = 0;
    try {
      const started = Date.now();
      const result = await spawnWarmRun(process.execPath, ["-e", app, pidFile], {
        env: { PATH: process.env["PATH"] ?? "", SystemRoot: process.env["SystemRoot"] ?? "" },
        timeoutMs: 60_000,
      });
      grandchild = Number(await readFile(pidFile, "utf8"));
      assert.ok(grandchild > 0, "the helper proved it started");
      assert.deepEqual([result.code, result.timedOut], [0, false]);
      // discipline-allow: test-wall-clock the bound under test is the 3 s drain after exit, far below the 60 s helper
      assert.ok(Date.now() - started < 30_000, "the result came after the exit drain, not after the helper");
    } finally {
      if (grandchild > 0) {
        try {
          process.kill(grandchild, "SIGKILL");
        } catch {
          // Already gone.
        }
      }
      await rm(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    }
  });

  // Real folders on this machine, so the run's layout uses this OS's paths; the app is a fake runner.
  const here = process.platform === "win32" ? "win32" : process.platform === "darwin" ? "darwin" : "linux";
  const host = { platform: process.platform, machine: "x86_64" };

  async function stage(): Promise<{ root: string; appPath: string; preparedDir: string; exe: string }> {
    const root = await realpath(await mkdtemp(join(tmpdir(), "goat2-prepare-hook-")));
    const appPath = join(root, here === "darwin" ? "GOAT 2 빌드.app" : "GOAT 2 빌드");
    const layout = packagedAppLayout(here as TargetPlatform, appPath, "GOAT 2");
    await mkdir(layout.resourcesDir, { recursive: true });
    return { root, appPath, preparedDir: layout.preparedDir, exe: layout.executable };
  }
  const writeCache = async (preparedDir: string, manifest: string, names: string[]) => {
    await mkdir(preparedDir, { recursive: true });
    for (const name of names) await writeFile(join(preparedDir, name), "cache");
    await writeFile(join(preparedDir, PREPARED_MANIFEST_FILE), manifest);
  };
  const options = (appPath: string, run: WarmRunner) => ({
    platform: here as TargetPlatform, arch: "x64" as const, appPath, exeName: "GOAT 2", versionKey: "0.2.0-abc123",
    chunks: ["a.js", "b.js"], electronVersion: "45.5.0", host, run,
    inheritedEnv: { PATH: "/usr/bin", NODE_OPTIONS: "--inspect", ELECTRON_RUN_AS_NODE: "1", GOAT2_HOST_TOKEN: "t" },
  });
  const manifestHere = (over: Record<string, unknown> = {}) => manifestOf({ runtime: { ...RUNTIME, platform: here }, ...over });

  it("runs the staged executable once with the prepare environment and accepts what it wrote", async () => {
    const { root, appPath, preparedDir, exe } = await stage();
    try {
      await writeCache(preparedDir, "stale", ["deadbeef"]);
      const calls: Array<{ executable: string; args: readonly string[]; env: Record<string, string> }> = [];
      const run: WarmRunner = async (executable, args, opts) => {
        calls.push({ executable, args, env: opts.env });
        assert.deepEqual(await readdir(preparedDir).catch(() => []), [], "an earlier run's folder is gone first");
        await writeCache(preparedDir, manifestHere(), ["0000000a", "0000000b"]);
        return { code: 0, signal: null, timedOut: false, output: "" };
      };
      const result = await prepareBundledCompileCache(options(appPath, run));
      assert.deepEqual(result, { status: "prepared", entries: 2, preparedDir });
      assert.equal(calls.length, 1);
      assert.equal(calls[0]?.executable, exe);
      assert.equal(calls[0]?.env["GOAT2_WARM_COMPILE_CACHE"], "prepare");
      for (const name of ["NODE_OPTIONS", "ELECTRON_RUN_AS_NODE", "GOAT2_HOST_TOKEN"]) assert.equal(calls[0]?.env[name], undefined, name);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  it("starts the run on the app's real path when the stage is reached through a link", async () => {
    const { root, appPath, preparedDir, exe } = await stage();
    const linkedRoot = root + "-link";
    try {
      await symlink(root, linkedRoot, process.platform === "win32" ? "junction" : "dir");
      const executables: string[] = [];
      const run: WarmRunner = async (executable) => {
        executables.push(executable);
        await writeCache(preparedDir, manifestHere(), ["0000000a", "0000000b"]);
        return { code: 0, signal: null, timedOut: false, output: "" };
      };
      const result = await prepareBundledCompileCache(options(linkedRoot + appPath.slice(root.length), run));
      assert.deepEqual(executables, [exe], "the app runs from its real path, as its chunks load from it");
      assert.deepEqual(result, { status: "prepared", entries: 2, preparedDir });
    } finally {
      await rm(linkedRoot, { recursive: true, force: true });
      await rm(root, { recursive: true, force: true });
    }
  });

  it("refuses a stapled app before it touches the bundle", async () => {
    const { root, appPath, preparedDir } = await stage();
    try {
      await writeCache(preparedDir, manifestHere(), ["0000000a", "0000000b"]);
      const { resourcesDir } = packagedAppLayout(here as TargetPlatform, appPath, "GOAT 2");
      await writeFile(join(dirname(resourcesDir), "CodeResources"), "ticket");
      const run: WarmRunner = async () => assert.fail("a stapled app is never run");
      await assert.rejects(prepareBundledCompileCache(options(appPath, run)), /notarization ticket/u);
      assert.deepEqual((await readdir(preparedDir)).sort(), ["0000000a", "0000000b", PREPARED_MANIFEST_FILE].sort(), "the sealed cache is left as it was");
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  it("skips a target this machine cannot run without running anything", async () => {
    const { root, appPath } = await stage();
    try {
      const run: WarmRunner = async () => assert.fail("a cross-arch target is never run");
      const result = await prepareBundledCompileCache({ ...options(appPath, run), arch: "arm64" });
      assert.deepEqual(result, { status: "skipped", reason: "a " + here + "-arm64 app does not run natively on " + process.platform + "-x64" });
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  it("stops packaging when the run fails, times out or leaves an incomplete cache", async () => {
    const { root, appPath, preparedDir } = await stage();
    try {
      const failed: WarmRunner = async (_exe, _args, opts) => {
        const logs = join(opts.env["GOAT2_DATA_DIR"] ?? "", "logs");
        await mkdir(logs, { recursive: true });
        await writeFile(join(logs, "desktop.log"), "t compile cache warm: ready, 2 chunk(s) loaded\nt compile cache not prepared: no cache entry 0000000b for b.js\n");
        return { code: 1, signal: null, timedOut: false, output: "" };
      };
      await assert.rejects(prepareBundledCompileCache(options(appPath, failed)), /the prepare run failed \(exit 1\): .*no cache entry 0000000b for b\.js/u);
      const hung: WarmRunner = async () => ({ code: null, signal: "SIGKILL", timedOut: true, output: "" });
      await assert.rejects(prepareBundledCompileCache({ ...options(appPath, hung), timeoutMs: 5 }), /stopped after 5 ms/u);
      const partial: WarmRunner = async () => {
        await writeCache(preparedDir, manifestHere({ entries: [{ module: "app.asar/dist/a.js", file: "0000000a" }] }), ["0000000a"]);
        return { code: 0, signal: null, timedOut: false, output: "" };
      };
      await assert.rejects(prepareBundledCompileCache(options(appPath, partial)), /not complete: no entry for app\.asar\/dist\/b\.js/u);
      const nothing: WarmRunner = async () => ({ code: 0, signal: null, timedOut: false, output: "" });
      await assert.rejects(prepareBundledCompileCache(options(appPath, nothing)), /wrote no node-compile-cache folder/u);
      // Anything the run writes beside the prepared folder would ship: refused.
      const stray: WarmRunner = async () => {
        await writeCache(preparedDir, manifestHere(), ["0000000a", "0000000b"]);
        await writeFile(join(appPath, "debug.log"), "x");
        return { code: 0, signal: null, timedOut: false, output: "" };
      };
      await assert.rejects(prepareBundledCompileCache(options(appPath, stray)), /changed the app outside node-compile-cache: added debug\.log/u);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  it("verify-release-artifacts accepts no cache or a complete one, and reports a broken one", async () => {
    const { root, appPath, preparedDir } = await stage();
    try {
      const report = () => ({ problems: [] as string[], checks: [] as string[] });
      const check = async (r: { problems: string[]; checks: string[] }) =>
        checkPreparedCompileCache({ platform: here as TargetPlatform, arch: "x64", appPath, version: "0.2.0", shortSha: "abc123", label: "pkg", ...r });
      const none = report();
      await check(none);
      assert.deepEqual(none, { problems: [], checks: ["pkg: no prepared compile cache (the first launch compiles)"] });
      await writeCache(preparedDir, manifestHere(), ["0000000a", "0000000b"]);
      const good = report();
      await check(good);
      assert.deepEqual(good, { problems: [], checks: ["pkg: prepared compile cache (2 entries)"] });
      await rm(join(preparedDir, "0000000b"));
      const broken = report();
      await check(broken);
      assert.deepEqual(broken.problems, ["pkg: prepared compile cache: entry file 0000000b missing or empty"]);

      // When app.asar carries dist/*.js chunks, checkPreparedCompileCache enforces 1:1 chunk coverage and requirePresent.
      const asarStage = join(root, "asar-stage");
      await mkdir(join(asarStage, "dist"), { recursive: true });
      await writeFile(join(asarStage, "package.json"), '{"type":"module","main":"dist/main.js"}\n');
      await writeFile(join(asarStage, "dist", "main.js"), "export {};\n");
      await writeFile(join(asarStage, "dist", "a.js"), "export const a = 1;\n");
      await writeFile(join(asarStage, "dist", "b.js"), "export const b = 2;\n");
      await writeFile(join(asarStage, "dist", "c.js"), "export const c = 3;\n");
      const { resourcesDir } = packagedAppLayout(here as TargetPlatform, appPath, "");
      packDirectoryToAsar(asarStage, join(resourcesDir, "app.asar"));
      await writeCache(preparedDir, manifestHere(), ["0000000a", "0000000b"]);
      const missingChunk = report();
      await check(missingChunk);
      assert.deepEqual(missingChunk.problems, ["pkg: prepared compile cache: no entry for app.asar/dist/c.js"]);

      await rm(preparedDir, { recursive: true, force: true });
      const required = report();
      await checkPreparedCompileCache({ platform: here as TargetPlatform, arch: "x64", appPath, version: "0.2.0", shortSha: "abc123", label: "pkg", requirePresent: true, ...required });
      assert.deepEqual(required.problems, ["pkg: prepared compile cache: missing Contents/Resources/node-compile-cache".replace("Contents/Resources", here === "darwin" ? "Contents/Resources" : "resources")]);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
});

describe("prepare-compile-cache CLI (what scripts/build-dev-app.sh reads)", () => {
  const cli = join(import.meta.dirname, "prepare-compile-cache.ts");
  const runCli = (args: string[]) => spawnSync(process.execPath, [cli, ...args], { encoding: "utf8" });
  const here = process.platform === "win32" ? "win32" : process.platform === "darwin" ? "darwin" : "linux";

  it("exits 2 on bad arguments, and prints the skip line and exits 0 for a target this machine does not run", async () => {
    const missing = runCli([]);
    assert.equal(missing.status, 2, missing.stderr);
    assert.match(missing.stderr, /missing required flag: --platform/u);

    const root = await realpath(await mkdtemp(join(tmpdir(), "goat2-prepare-cli-")));
    try {
      const host = { platform: process.platform, machine: machine() };
      const target = { platform: here as TargetPlatform, arch: nativeArch(machine()) === "arm64" ? ("x64" as const) : ("arm64" as const) };
      const guard = compileCacheWarmGuard(host, target);
      assert.equal(guard.run, false);
      const appPath = join(root, here === "darwin" ? "GOAT 2 빌드.app" : "GOAT 2 빌드");
      const { resourcesDir } = packagedAppLayout(target.platform, appPath, "GOAT 2");
      const asarStage = join(root, "asar-stage");
      await mkdir(join(asarStage, "dist"), { recursive: true });
      await writeFile(join(asarStage, "dist", "main.js"), "export {};\n");
      await writeFile(join(asarStage, "dist", "a.js"), "export const a = 1;\n");
      await mkdir(resourcesDir, { recursive: true });
      packDirectoryToAsar(asarStage, join(resourcesDir, "app.asar"));
      const skipped = runCli(["--platform", target.platform, "--arch", target.arch, "--app", appPath, "--exe", "GOAT 2", "--version", "0.2.0", "--commit", "abc123def456", "--electron-version", "45.5.0"]);
      assert.equal(skipped.status, 0, skipped.stderr);
      assert.equal(skipped.stdout, describePreparedCompileCache({ status: "skipped", reason: guard.run ? "" : guard.reason }) + "\n");
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });

  it("prints the two lines the macOS build matches", async () => {
    const script = await readFile(join(import.meta.dirname, "..", "..", "..", "scripts", "build-dev-app.sh"), "utf8");
    assert.ok(script.includes('"$PREPARE_OUT" == *"prepared compile cache: "*" entries"*'), "build-dev-app.sh matches the prepared line");
    assert.ok(script.includes('"$PREPARE_OUT" == *"prepared compile cache skipped:"*'), "build-dev-app.sh matches the skip line");
    assert.match(describePreparedCompileCache({ status: "prepared", entries: 14, preparedDir: "/app/node-compile-cache" }), /^prepared compile cache: 14 entries /u);
    assert.match(describePreparedCompileCache({ status: "skipped", reason: "a darwin-x64 app does not run natively" }), /^prepared compile cache skipped: /u);
  });
});
