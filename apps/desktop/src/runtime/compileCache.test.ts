import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, posix, win32 } from "node:path";
import { describe, it } from "node:test";
import { pathToFileURL } from "node:url";
import { cleanHostTestEnv } from "../test-fixtures/cleanTestEnv.ts";
import {
  COMPILE_CACHE_DIR_NAME,
  COMPILE_CACHE_MAX_AGE_MS,
  COMPILE_CACHE_READY_FILE,
  BOOT_CHUNKS_FILE,
  COMPILE_CACHE_WARM_CAP_MS,
  parseBootChunks,
  PREPARED_MANIFEST_FILE,
  compileCacheKey,
  compileCacheRoot,
  compileCacheVersionKey,
  compileCacheWarmMode,
  enableMainCompileCache,
  enablePreparingCompileCache,
  finishPreparedCompileCache,
  parsePreparedManifest,
  portableKeyReaches,
  pruneStaleCompileCaches,
  seedPreparedCompileCache,
  warmCompileCache,
  type CompileCacheApi,
  type PreparedFs,
  type PreparedRuntime,
  type PruneFs,
  type SeedFs,
} from "./compileCache.ts";

const DAY = 24 * 60 * 60 * 1000;
const STATUS = { FAILED: 0, ENABLED: 1, ALREADY_ENABLED: 2, DISABLED: 3 } as const;
const RUNTIME: PreparedRuntime = { electron: "45.5.0", node: "v24.22.3", platform: "win32", arch: "x64", v8Tag: 3825254655 };

type EnableArg = Parameters<CompileCacheApi["enableCompileCache"]>[0];

function fakeApi(result: { status: number; directory?: string; message?: string } | Error) {
  const enabled: EnableArg[] = [];
  let flushed = 0;
  let directory: string | undefined;
  const api: CompileCacheApi = {
    constants: { compileCacheStatus: STATUS },
    enableCompileCache: (options?: EnableArg) => {
      enabled.push(options);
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
    assert.equal(compileCacheRoot({ ...input, platform: "darwin" }), join("/Users/me", "Library", "Caches", "si.goat.goat2.nightly", "node-compile-cache"));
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

  it("enables a portable cache in the version folder when NODE_COMPILE_CACHE is not set", () => {
    const fake = fakeApi({ status: STATUS.ENABLED, directory: "/c/0.0.1/v24" });
    const outcome = enableMainCompileCache({ api: fake.api, env: {}, root: "/c", versionKey: "0.0.1" });
    assert.deepEqual(fake.enabled, [{ directory: join("/c", "0.0.1"), portable: true }]);
    assert.deepEqual(outcome, { source: "app", status: "enabled", directory: "/c/0.0.1/v24", versionDir: join("/c", "0.0.1") });
  });

  it("passes NODE_COMPILE_CACHE through: Node picks the person's folder, the app names none", () => {
    const fake = fakeApi({ status: STATUS.ALREADY_ENABLED, directory: "/mine/v24" });
    const outcome = enableMainCompileCache({ api: fake.api, env: { NODE_COMPILE_CACHE: "/mine" }, root: "/c", versionKey: "0.0.1" });
    assert.deepEqual(fake.enabled, [undefined]);
    assert.deepEqual(outcome, { source: "env", status: "already-enabled", directory: "/mine/v24", versionDir: null });
    const empty = fakeApi({ status: STATUS.ENABLED, directory: "/c/0.0.1/v24" });
    enableMainCompileCache({ api: empty.api, env: { NODE_COMPILE_CACHE: "" }, root: "/c", versionKey: "0.0.1" });
    assert.deepEqual(empty.enabled, [{ directory: join("/c", "0.0.1"), portable: true }], "an empty NODE_COMPILE_CACHE is not set");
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

  it("warms the per-user cache with GOAT2_WARM_COMPILE_CACHE=1 and prepares the shipped one with =prepare", () => {
    assert.equal(compileCacheWarmMode({ GOAT2_WARM_COMPILE_CACHE: "1" }), "user");
    assert.equal(compileCacheWarmMode({ GOAT2_WARM_COMPILE_CACHE: "prepare" }), "prepare");
    assert.equal(compileCacheWarmMode({ GOAT2_WARM_COMPILE_CACHE: "true" }), null);
    assert.equal(compileCacheWarmMode({}), null);
  });

  it("prepares into <resources>/node-compile-cache on all 3 OSes, refusing unpackaged, already-prepared, and stapled bundles", () => {
    const fake = fakeApi({ status: STATUS.ENABLED, directory: "/r/node-compile-cache" });
    const prepare = (over: { resourcesDir?: string | null; exists?: (path: string) => boolean } = {}) =>
      enablePreparingCompileCache({
        api: fake.api,
        resourcesDir: over.resourcesDir === undefined ? join("/app", "Contents", "Resources") : over.resourcesDir,
        exists: over.exists ?? (() => false),
      });
    const outcome = prepare();
    assert.deepEqual(fake.enabled, [{ directory: join("/app", "Contents", "Resources", COMPILE_CACHE_DIR_NAME), portable: true }]);
    assert.deepEqual([outcome.source, outcome.status, outcome.versionDir], ["prepare", "enabled", null]);
    assert.deepEqual([prepare({ resourcesDir: null }).status, prepare({ resourcesDir: null }).message], ["failed", "a prepare run needs a packaged app"]);
    // An installed app already has one: preparing again would rewrite files users' caches link to.
    assert.match(prepare({ exists: (p) => p.endsWith(COMPILE_CACHE_DIR_NAME) }).message ?? "", /already has a prepared cache/u);
    // A notarized macOS bundle carries Contents/CodeResources: never prepare an already-shipped bundle.
    assert.match(prepare({ exists: (p) => p === join("/app", "Contents", "CodeResources") }).message ?? "", /notarization ticket/u);
    // Every signed bundle has Contents/_CodeSignature/CodeResources: Stage 2 runs on a signed app.
    assert.equal(prepare({ exists: (p) => p === join("/app", "Contents", "_CodeSignature", "CodeResources") }).status, "enabled");
    assert.equal(fake.enabled.length, 2);
  });
});

describe("prepared compile cache manifest", () => {
  const entry = (module: string, file: string) => ({ module, file });
  const manifest = (over: Record<string, unknown> = {}) =>
    JSON.stringify({ format: 1, versionKey: "1.0.0-abc", runtime: RUNTIME, entries: [entry("app.asar/dist/main-a.js", "0123abcd")], ...over });

  it("reads a well-formed manifest", () => {
    assert.deepEqual(parsePreparedManifest(manifest()), {
      format: 1, versionKey: "1.0.0-abc", runtime: RUNTIME, entries: [{ module: "app.asar/dist/main-a.js", file: "0123abcd" }],
    });
  });

  it("refuses anything that could name a path outside the prepared folder or the dist chunks", () => {
    const refused: Array<[string, string]> = [
      ["not json", "manifest.json is not JSON"],
      [manifest({ format: 2 }), "unknown manifest format"],
      [manifest({ versionKey: "../x" }), "bad versionKey"],
      [manifest({ runtime: { ...RUNTIME, v8Tag: "1" } }), "bad runtime"],
      [manifest({ entries: [] }), "no entries"],
      [manifest({ entries: [entry("app.asar/dist/../main.js", "0123abcd")] }), "bad entry module"],
      [manifest({ entries: [entry("app.asar/dist/sub/x.js", "0123abcd")] }), "bad entry module"],
      [manifest({ entries: [entry("app.asar/dist/x.cjs", "0123abcd")] }), "bad entry module"],
      [manifest({ entries: [entry("app.asar/dist/x.js", "../../etc")] }), "bad entry file"],
      [manifest({ entries: [entry("app.asar/dist/x.js", "0123ABCD")] }), "bad entry file"],
      [manifest({ entries: [entry("app.asar/dist/x.js", "0123abcd"), entry("app.asar/dist/y.js", "0123abcd")] }), "duplicate entry"],
    ];
    for (const [text, reason] of refused) assert.equal(parsePreparedManifest(text), reason, text);
  });
});

describe("seeding from a prepared compile cache", () => {
  const prepared = join("/app", "resources", COMPILE_CACHE_DIR_NAME);
  const dist = join("/app", "resources", "app.asar", "dist");
  const active = join("/cache", "1.0.0-abc", "v24.22.3-x64-e400b4ff");
  const manifestText = JSON.stringify({
    format: 1, versionKey: "1.0.0-abc", runtime: RUNTIME,
    entries: [{ module: "app.asar/dist/a.js", file: "0000000a" }, { module: "app.asar/dist/b.js", file: "0000000b" }],
  });
  const keyOf = (chunk: string) => join(active, compileCacheKey(active, join(dist, chunk)));

  function fakeSeedFs(opts: { manifest?: string; present?: string[]; notRegular?: string[]; linkFails?: boolean; copyFails?: boolean } = {}) {
    const ops: Array<[string, string, string]> = [];
    const fs: SeedFs = {
      readFile: (path) => {
        if (path !== join(prepared, PREPARED_MANIFEST_FILE) || opts.manifest === undefined) throw new Error("ENOENT " + path);
        return opts.manifest;
      },
      exists: (path) => (opts.present ?? []).includes(path),
      isRegularFile: (path) => !(opts.notRegular ?? []).includes(path),
      link: (target, path) => {
        if (opts.linkFails === true) throw new Error("EXDEV");
        ops.push(["link", target, path]);
      },
      copy: (source, path) => {
        if (opts.copyFails === true) throw new Error("EACCES");
        ops.push(["copy", source, path]);
      },
    };
    return { fs, ops };
  }
  const seed = (fs: SeedFs, over: { runtime?: PreparedRuntime; versionKey?: string } = {}) =>
    seedPreparedCompileCache({ preparedDir: prepared, activeDir: active, distDir: dist, runtime: over.runtime ?? RUNTIME, versionKey: over.versionKey ?? "1.0.0-abc", fs });

  it("links each missing entry to the shipped file and leaves entries the cache already has", () => {
    const { fs, ops } = fakeSeedFs({ manifest: manifestText, present: [keyOf("b.js")] });
    assert.deepEqual(seed(fs), { linked: 1, copied: 0, present: 1, failed: 0 });
    assert.deepEqual(ops, [["link", join(prepared, "0000000a"), keyOf("a.js")]]);
  });

  it("copies when no link can be made (another volume), and counts an entry it could not place", () => {
    const copied = fakeSeedFs({ manifest: manifestText, linkFails: true });
    assert.deepEqual(seed(copied.fs), { linked: 0, copied: 2, present: 0, failed: 0 });
    assert.deepEqual(copied.ops.map(([op, , path]) => [op, path]), [["copy", keyOf("a.js")], ["copy", keyOf("b.js")]]);
    const neither = fakeSeedFs({ manifest: manifestText, linkFails: true, copyFails: true });
    assert.deepEqual(seed(neither.fs), { linked: 0, copied: 0, present: 0, failed: 2 });
  });

  it("never writes inside the shipped folder: every link or copy lands in the per-user cache", () => {
    const { fs, ops } = fakeSeedFs({ manifest: manifestText });
    seed(fs);
    for (const [, , path] of ops) assert.ok(path.startsWith(join(active, "x").slice(0, -1)), path);
    assert.ok(ops.every(([, target]) => target.startsWith(prepared)));
  });

  it("seeds nothing from a cache made by another runtime or build, or none at all", () => {
    for (const field of ["electron", "node", "platform", "arch", "v8Tag"] as const) {
      const { fs, ops } = fakeSeedFs({ manifest: manifestText });
      const other = { ...RUNTIME, [field]: field === "v8Tag" ? 1 : "other" };
      const outcome = seed(fs, { runtime: other });
      assert.equal(outcome.linked + outcome.copied, 0, field);
      assert.match(outcome.skipped ?? "", /^made for Electron 45\.5\.0/u, field);
      assert.deepEqual(ops, []);
    }
    assert.deepEqual(seed(fakeSeedFs({ manifest: manifestText }).fs, { versionKey: "1.0.1-def" }).skipped, "made for 1.0.0-abc");
    assert.equal(seed(fakeSeedFs().fs).skipped, "none shipped");
    assert.equal(seed(fakeSeedFs({ manifest: "{" }).fs).skipped, "manifest.json is not JSON");
  });

  it("links or copies only a plain shipped file, never a link or folder put at its name", () => {
    const { fs, ops } = fakeSeedFs({ manifest: manifestText, notRegular: [join(prepared, "0000000b")] });
    assert.deepEqual(seed(fs), { linked: 1, copied: 0, present: 0, failed: 1 });
    assert.deepEqual(ops, [["link", join(prepared, "0000000a"), keyOf("a.js")]]);
  });

  it("knows Node keys nothing relative across Windows drives", () => {
    assert.equal(portableKeyReaches("C:\\Users\\me\\cache\\v24", "C:\\Program Files\\GOAT 2\\resources\\app.asar\\dist", win32), true);
    assert.equal(portableKeyReaches("D:\\data\\cache\\v24", "C:\\Program Files\\GOAT 2\\resources\\app.asar\\dist", win32), false);
    assert.equal(portableKeyReaches("/home/me/.goat2/cache/v24", "/opt/goat2/resources/app.asar/dist", posix), true);
  });
});

describe("finishing a prepared compile cache", () => {
  const resources = join("/stage", "app", "resources");
  const dist = join(resources, "app.asar", "dist");
  const active = join(resources, COMPILE_CACHE_DIR_NAME, "v24.22.3-x64-e400b4ff");
  function fakePreparedFs(present: (path: string) => boolean) {
    const ops: string[] = [];
    const fs: PreparedFs = {
      exists: async (path) => present(path),
      copyFile: async (source, destination) => void ops.push("copy " + source + " -> " + destination),
      writeFile: async (path, text) => void ops.push("write " + path + " " + text.length),
      removeTree: async (path) => void ops.push("rm " + path),
    };
    return { fs, ops };
  }
  const finish = (fs: PreparedFs, over: { distDir?: string; chunks?: string[]; activeDir?: string } = {}) =>
    finishPreparedCompileCache({ activeDir: over.activeDir ?? active, resourcesDir: resources, distDir: over.distDir ?? dist, chunks: over.chunks ?? ["b.js", "a.js"], runtime: RUNTIME, versionKey: "1.0.0-abc", fs });

  it("copies every chunk's entry up, removes Node's subfolder, and writes manifest.json last", async () => {
    const { fs, ops } = fakePreparedFs(() => true);
    assert.deepEqual(await finish(fs), { ok: true, entries: 2 });
    const prepared = join(resources, COMPILE_CACHE_DIR_NAME);
    const a = compileCacheKey(active, join(dist, "a.js"));
    const b = compileCacheKey(active, join(dist, "b.js"));
    assert.deepEqual(ops.slice(0, 3), [
      "copy " + join(active, a) + " -> " + join(prepared, a),
      "copy " + join(active, b) + " -> " + join(prepared, b),
      "rm " + active,
    ]);
    assert.match(ops[3] ?? "", new RegExp("^write " + join(prepared, PREPARED_MANIFEST_FILE).replaceAll("\\", "\\\\") + " "));
    assert.equal(ops.length, 4);
  });

  it("refuses when a chunk has no entry under the computed name (Node's key format changed)", async () => {
    const missing = compileCacheKey(active, join(dist, "b.js"));
    const { fs, ops } = fakePreparedFs((path) => !path.endsWith(missing));
    const outcome = await finish(fs);
    assert.equal(outcome.ok, false);
    assert.match(outcome.ok ? "" : outcome.reason, /no cache entry [0-9a-f]{8} for b\.js/u);
    assert.ok(!ops.some((op) => op.startsWith("write ")), "no manifest for an incomplete cache");
  });

  it("refuses chunks not loaded from <resources>/app.asar/dist, and an empty run", async () => {
    const { fs, ops } = fakePreparedFs(() => true);
    assert.deepEqual(await finish(fs, { distDir: join("/elsewhere", "dist") }), { ok: false, reason: "the chunks are not loaded from app.asar/dist/" });
    assert.deepEqual(await finish(fs, { chunks: [] }), { ok: false, reason: "no chunk was loaded" });
    // Node's folder is removed at the end: one outside <resources>/node-compile-cache is never touched.
    for (const activeDir of [join(resources, "elsewhere"), resources, join(resources, COMPILE_CACHE_DIR_NAME, "a", "b")]) {
      assert.deepEqual(await finish(fs, { activeDir }), { ok: false, reason: "the cache folder is not inside " + join(resources, COMPILE_CACHE_DIR_NAME) });
    }
    assert.deepEqual(ops, []);
  });
});

describe("prepared compile cache on Node itself", () => {
  // Real Node runs (this test's own runtime): a prepare run in a layout like a packaged app's resources, then a launch
  // that seeds its per-user cache and loads the chunk. Children get a scrubbed environment.
  const moduleUrl = pathToFileURL(join(import.meta.dirname, "compileCache.ts")).href;
  const TEST_RUNTIME = { electron: "test", node: process.version, platform: process.platform, arch: process.arch, v8Tag: 7 };
  const run = (script: string, args: string[]) => {
    const out = spawnSync(process.execPath, ["--input-type=module", "-e", script, "--", ...args], { encoding: "utf8", env: cleanHostTestEnv({ NODE_COMPILE_CACHE: undefined, NODE_OPTIONS: undefined }) });
    assert.equal(out.status, 0, out.stderr);
    return JSON.parse(out.stdout.trim().split("\n").at(-1) ?? "null") as Record<string, unknown>;
  };
  const prepareScript = [
    "import * as m from 'node:module'; import { join } from 'node:path'; import { pathToFileURL } from 'node:url';",
    "const [resources, chunk, url, runtime] = process.argv.slice(1); const cc = await import(url);",
    "m.enableCompileCache({ directory: join(resources, 'node-compile-cache'), portable: true });",
    "const dist = join(resources, 'app.asar', 'dist'); await import(pathToFileURL(join(dist, chunk)).href); m.flushCompileCache();",
    "const res = await cc.finishPreparedCompileCache({ activeDir: m.getCompileCacheDir(), resourcesDir: resources, distDir: dist, chunks: [chunk], runtime: JSON.parse(runtime), versionKey: '1.0.0-test', fs: cc.nodePreparedFs });",
    "console.log(JSON.stringify(res));",
  ].join("\n");
  const launchScript = [
    "import * as m from 'node:module'; import { join } from 'node:path'; import { pathToFileURL } from 'node:url';",
    "const [userRoot, resources, chunk, url, runtime, seedOn] = process.argv.slice(1); const cc = await import(url);",
    "m.enableCompileCache({ directory: join(userRoot, '1.0.0-test'), portable: true }); const active = m.getCompileCacheDir();",
    "const dist = join(resources, 'app.asar', 'dist');",
    "const seed = seedOn === '1' ? cc.seedPreparedCompileCache({ preparedDir: join(resources, 'node-compile-cache'), activeDir: active, distDir: dist, runtime: JSON.parse(runtime), versionKey: '1.0.0-test', fs: cc.nodeSeedFs(process.platform) }) : null;",
    "await import(pathToFileURL(join(dist, chunk)).href); m.flushCompileCache();",
    "console.log(JSON.stringify({ active, seed }));",
  ].join("\n");

  it("a launch uses the shipped entry as it is and never writes the shipped file", () => {
    // Resolved: macOS tmpdir() is under /var, a link to /private/var, and Node keys an entry by the chunk's real path
    // relative to the cache folder, so a /var path here would name an entry Node never wrote.
    const root = realpathSync(mkdtempSync(join(tmpdir(), "goat2-prepared-cache-")));
    try {
      const resources = join(root, "GOAT 2 \u00e9", "resources");
      const dist = join(resources, "app.asar", "dist");
      mkdirSync(dist, { recursive: true });
      writeFileSync(join(resources, "app.asar", "package.json"), '{"type":"module"}\n');
      const chunk = "mainSubsystems-x1.js";
      writeFileSync(join(dist, chunk), "export function twice(n) { return n * 2; }\nexport const table = Array.from({ length: 64 }, (_, i) => twice(i));\n");
      const runtime = JSON.stringify(TEST_RUNTIME);

      assert.deepEqual(run(prepareScript, [resources, chunk, moduleUrl, runtime]), { ok: true, entries: 1 });
      const preparedDir = join(resources, COMPILE_CACHE_DIR_NAME);
      const manifest = parsePreparedManifest(readFileSync(join(preparedDir, PREPARED_MANIFEST_FILE), "utf8"));
      assert.ok(typeof manifest !== "string", String(manifest));
      const shipped = join(preparedDir, manifest.entries[0]?.file ?? "");
      assert.deepEqual(readdirSync(preparedDir).sort(), [manifest.entries[0]?.file, PREPARED_MANIFEST_FILE].sort(), "only the entries and the manifest ship");
      const shippedBytes = readFileSync(shipped);

      // Without seeding, Node compiles and writes its own entry exactly where compileCacheKey says.
      const plain = run(launchScript, [join(root, "plain"), resources, chunk, moduleUrl, runtime, "0"]);
      const plainEntry = join(String(plain["active"]), compileCacheKey(String(plain["active"]), join(dist, chunk)));
      assert.notEqual(statSync(plainEntry).ino, statSync(shipped).ino);

      // Seeded: the entry is the shipped file, Node loads the chunk from it and leaves it (a miss would replace it).
      const seeded = run(launchScript, [join(root, "seeded"), resources, chunk, moduleUrl, runtime, "1"]);
      const seed = seeded["seed"] as { linked: number; copied: number };
      assert.equal(seed.linked + seed.copied, 1);
      const active = String(seeded["active"]);
      const entry = join(active, compileCacheKey(active, join(dist, chunk)));
      if (seed.linked === 1) assert.equal(statSync(entry).ino, statSync(shipped).ino, "the entry still is the shipped file");
      assert.deepEqual(readdirSync(active).filter((name) => /^[0-9a-f]{8}$/u.test(name)), [compileCacheKey(active, join(dist, chunk))], "Node wrote no entry of its own");
      assert.deepEqual(readFileSync(shipped), shippedBytes, "the shipped file is unchanged");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("seeds ~/Library/Caches/<bundleId>/node-compile-cache from a read-only macOS .app with spaces/non-ASCII and writes .ready on GOAT2_WARM_COMPILE_CACHE=1 without writing a byte to the bundle", () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "goat2-mac-ro-cache-")));
    const setTreeMode = (dir: string, dirMode: number, fileMode: number) => {
      const walk = (current: string) => {
        for (const entry of readdirSync(current, { withFileTypes: true })) {
          const full = join(current, entry.name);
          if (entry.isDirectory()) {
            chmodSync(full, 0o755);
            walk(full);
            chmodSync(full, dirMode);
          } else if (entry.isFile()) {
            chmodSync(full, fileMode);
          }
        }
      };
      chmodSync(dir, 0o755);
      walk(dir);
      chmodSync(dir, dirMode);
    };
    const snapshotTree = (dir: string): Record<string, string> => {
      const out: Record<string, string> = {};
      const walk = (current: string, rel: string) => {
        for (const entry of readdirSync(current, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
          const child = rel === "" ? entry.name : rel + "/" + entry.name;
          const full = join(current, entry.name);
          if (entry.isDirectory()) walk(full, child);
          else out[child] = readFileSync(full).toString("hex");
        }
      };
      walk(dir, "");
      return out;
    };
    const appDir = join(root, "GOAT 2 (Nightly) \ube4c\ub4dc \u00e9.app");
    try {
      const resources = join(appDir, "Contents", "Resources");
      const dist = join(resources, "app.asar", "dist");
      mkdirSync(dist, { recursive: true });
      writeFileSync(join(resources, "app.asar", "package.json"), '{"type":"module"}\n');
      const chunk = "mainSubsystems-mac1.js";
      writeFileSync(join(dist, chunk), "export function triple(n) { return n * 3; }\nexport const values = Array.from({ length: 64 }, (_, i) => triple(i));\n");
      const runtime = JSON.stringify(TEST_RUNTIME);

      // Prepare via enablePreparingCompileCache (simulating Stage 2 on a macOS .app layout).
      const macPrepareScript = [
        "process.umask(0o077);",
        "import * as m from 'node:module'; import { existsSync } from 'node:fs'; import { join } from 'node:path'; import { pathToFileURL } from 'node:url';",
        "const [resources, chunk, url, runtime] = process.argv.slice(1); const cc = await import(url);",
        "const outcome = cc.enablePreparingCompileCache({ api: m, resourcesDir: resources, exists: existsSync });",
        "if (outcome.status !== 'enabled') throw new Error('prepare refused: ' + outcome.message);",
        "const dist = join(resources, 'app.asar', 'dist'); await import(pathToFileURL(join(dist, chunk)).href); m.flushCompileCache();",
        "const res = await cc.finishPreparedCompileCache({ activeDir: m.getCompileCacheDir(), resourcesDir: resources, distDir: dist, chunks: [chunk], runtime: JSON.parse(runtime), versionKey: '1.0.0-test', fs: cc.nodePreparedFs });",
        "console.log(JSON.stringify(res));",
      ].join("\n");
      assert.deepEqual(run(macPrepareScript, [resources, chunk, moduleUrl, runtime]), { ok: true, entries: 1 });

      const preparedDir = join(resources, COMPILE_CACHE_DIR_NAME);
      const manifest = parsePreparedManifest(readFileSync(join(preparedDir, PREPARED_MANIFEST_FILE), "utf8"));
      assert.ok(typeof manifest !== "string", String(manifest));
      const shipped = join(preparedDir, manifest.entries[0]?.file ?? "");
      // Node writes its entries 0600 and the packager above runs with umask 077: whatever ships must still be
      // readable by every account on the Mac.
      if (process.platform !== "win32") {
        assert.equal(statSync(shipped).mode & 0o777, 0o644, "the shipped entry is world-readable");
        assert.equal(statSync(join(preparedDir, PREPARED_MANIFEST_FILE)).mode & 0o777, 0o644, "manifest.json is world-readable");
        assert.equal(statSync(preparedDir).mode & 0o777, 0o755, "the prepared folder is world-readable");
      }
      const beforeBundle = snapshotTree(appDir);

      // Simulate a signed, read-only .app bundle on macOS (restored in finally).
      setTreeMode(appDir, 0o555, 0o444);

      const fakeHome = join(root, "Jun Ho \uc0ac\uc6a9\uc790");
      const macCacheRoot = compileCacheRoot({
        platform: "darwin",
        homeDir: fakeHome,
        bundleId: "si.goat.goat2.nightly",
        userDataDir: join(root, "ignored-user-data"),
      });
      assert.equal(macCacheRoot, join(fakeHome, "Library", "Caches", "si.goat.goat2.nightly", COMPILE_CACHE_DIR_NAME));

      const warmUserScript = [
        "import * as m from 'node:module'; import { readdir, rm, writeFile } from 'node:fs/promises'; import { join } from 'node:path'; import { pathToFileURL } from 'node:url';",
        "const [cacheRoot, resources, url, runtime] = process.argv.slice(1); const cc = await import(url);",
        "if (cc.compileCacheWarmMode({ GOAT2_WARM_COMPILE_CACHE: '1' }) !== 'user') throw new Error('bad warm mode');",
        "const enabled = cc.enableMainCompileCache({ api: m, env: {}, root: cacheRoot, versionKey: '1.0.0-test' });",
        "if (enabled.status !== 'enabled') throw new Error('enable failed: ' + enabled.message);",
        "const active = m.getCompileCacheDir(); const dist = join(resources, 'app.asar', 'dist');",
        "const seed = cc.seedPreparedCompileCache({ preparedDir: join(resources, 'node-compile-cache'), activeDir: active, distDir: dist, runtime: JSON.parse(runtime), versionKey: '1.0.0-test', fs: cc.nodeSeedFs(process.platform) });",
        "const warm = await cc.warmCompileCache({ api: m, distDir: dist, entryFile: 'main.js', listDir: (d) => readdir(d), importChunk: (p) => import(pathToFileURL(p).href), writeFile: (p, t) => writeFile(p, t), removeFile: (p) => rm(p, { force: true }), clock: { now: () => performance.now(), setTimer: () => 0, clearTimer: () => undefined }, capMs: cc.COMPILE_CACHE_WARM_CAP_MS });",
        "console.log(JSON.stringify({ active, seed, warm }));",
      ].join("\n");
      const warmOut = run(warmUserScript, [macCacheRoot, resources, moduleUrl, runtime]);
      const seed = warmOut["seed"] as { linked: number; copied: number; present: number; failed: number };
      const warm = warmOut["warm"] as { ready: boolean; loaded: string[]; failed: string[] };
      const active = String(warmOut["active"]);
      assert.equal(seed.linked + seed.copied, 1);
      assert.equal(seed.failed, 0);
      assert.equal(warm.ready, true);
      assert.deepEqual(warm.loaded, [chunk]);
      assert.deepEqual(warm.failed, []);

      // Verify seeded entry and .ready live under ~/Library/Caches/<bundleId>/node-compile-cache/<version>/<runtime>.
      assert.ok(active.startsWith(join(macCacheRoot, "1.0.0-test")), active);
      const entry = join(active, compileCacheKey(active, join(dist, chunk)));
      if (process.platform !== "win32") {
        assert.equal(lstatSync(entry).isSymbolicLink(), true, "POSIX seeds a symlink into ~/Library/Caches");
        assert.equal(realpathSync(entry), realpathSync(shipped));
      }
      if (seed.linked === 1) assert.equal(statSync(entry).ino, statSync(shipped).ino);
      const ready = JSON.parse(readFileSync(join(active, COMPILE_CACHE_READY_FILE), "utf8")) as { loaded: string[] };
      assert.deepEqual(ready.loaded, [chunk]);

      // Zero bytes written into the read-only .app bundle (including no .ready inside Contents/Resources/node-compile-cache).
      assert.deepEqual(snapshotTree(appDir), beforeBundle, "0 bytes written into the signed .app bundle");
    } finally {
      try {
        setTreeMode(appDir, 0o755, 0o644);
      } catch {
        // Directory may not have been created yet.
      }
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("a packaging run through a linked resources folder prepares under the real path its chunks load from", () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "goat2-prepare-link-")));
    try {
      const resources = join(root, "real", "resources");
      const dist = join(resources, "app.asar", "dist");
      mkdirSync(dist, { recursive: true });
      writeFileSync(join(resources, "app.asar", "package.json"), '{"type":"module"}\n');
      writeFileSync(join(dist, "main.js"), "export {};\n");
      writeFileSync(join(dist, "linked-chunk.js"), "export const four = 2 + 2;\n");
      const linked = join(root, "linked");
      symlinkSync(join(root, "real"), linked, process.platform === "win32" ? "junction" : "dir");
      const script = [
        "import { join } from 'node:path';",
        "const [linkedResources, realDist, home, url] = process.argv.slice(1); const cc = await import(url);",
        "const cache = cc.startMainCompileCache({ platform: process.platform, homeDir: home, bundleId: 'si.goat.goat2.test', userDataDir: join(home, 'data'), version: '1.0.0', commit: 'abc123def456', env: { GOAT2_WARM_COMPILE_CACHE: 'prepare' }, resourcesDir: linkedResources, distDir: realDist });",
        "const logs = []; const code = await cache.warm(realDist, (line) => logs.push(line));",
        "console.log(JSON.stringify({ code, logs }));",
      ].join("\n");
      // process.resourcesPath may name a link (/var -> /private/var, a Windows junction); the ESM loader hands the
      // chunks their real path, so the prepare run must look for them under the real resources folder.
      const out = run(script, [join(linked, "resources"), dist, join(root, "home"), moduleUrl]);
      assert.equal(out["code"], 0, JSON.stringify(out["logs"]));
      // Plain Node has no Electron version, so read the manifest as JSON (parsePreparedManifest wants a full runtime).
      const manifest = JSON.parse(readFileSync(join(resources, COMPILE_CACHE_DIR_NAME, PREPARED_MANIFEST_FILE), "utf8")) as { entries: Array<{ module: string }> };
      assert.deepEqual(manifest.entries.map((entry) => entry.module), ["app.asar/dist/linked-chunk.js"]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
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

  it("skips static boot sibling chunks listed in bootFiles (loaded before enableCompileCache)", async () => {
    const fake = fakeApi({ status: STATUS.ENABLED });
    fake.setDir("/cache/v24");
    const imported: string[] = [];
    const outcome = await warmCompileCache({
      api: fake.api,
      distDir: "/app/dist",
      entryFile: "main.js",
      bootFiles: ["main.js", "rolldown-runtime-abc.js", "desktopText-xyz.js"],
      listDir: async () => ["main.js", "rolldown-runtime-abc.js", "desktopText-xyz.js", "lazy-a.js", "preload.cjs"],
      importChunk: async (path) => {
        imported.push(path);
      },
      writeFile: async () => undefined,
      removeFile: async () => undefined,
      clock: fakeClock(),
      capMs: COMPILE_CACHE_WARM_CAP_MS,
    });
    assert.equal(outcome.ready, true);
    assert.deepEqual(outcome.loaded, ["lazy-a.js"]);
    assert.deepEqual(imported, [join("/app/dist", "lazy-a.js")]);
    assert.equal(BOOT_CHUNKS_FILE, "boot-chunks.json");
    assert.deepEqual(parseBootChunks(JSON.stringify(["main.js", "rolldown-runtime-abc.js"])), ["main.js", "rolldown-runtime-abc.js"]);
    assert.equal(parseBootChunks("not json"), null);
    assert.equal(parseBootChunks(JSON.stringify(["../escape.js"])), null);
    assert.equal(parseBootChunks(JSON.stringify(["not-js.txt"])), null);
  });
});
