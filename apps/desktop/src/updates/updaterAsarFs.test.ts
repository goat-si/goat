import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { chmod, cp, lstat, mkdir, mkdtemp, readdir, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, it, type TestContext } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { packDirectoryToAsar } from "../../scripts/pack-app-asar.ts";
import { cleanHostTestEnv } from "../test-fixtures/cleanTestEnv.ts";
import { computeTreeManifestSha256, treeBytes } from "./prepareInPlaceUpdate.ts";
import { loadRawFsPromises } from "./rawFs.ts";
import { SWAP_HELPER_SCRIPT } from "./swapHelperScript.ts";
import * as nodeFsPromises from "node:fs/promises";

// A packaged GOAT holds Contents/Resources/app.asar (macOS) or resources/app.asar (Linux). Electron's main process
// patches node:fs so that archive reads as a folder; the updater hashed it that way while goat2-host, Perl and Python
// hash it as one file, and every in-place update failed with exit 13 before the swap. These tests run the updater's
// tree walkers in a child process with the ASAR hook active (a plain-Node stand-in, and real Electron when installed)
// and check them against the real swap verifiers.

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = join(HERE, "..", "..", "..", "..");
const ASAR_HOOK = join(HERE, "..", "test-fixtures", "electronAsarFsHook.mjs");
const PREPARE_URL = pathToFileURL(join(HERE, "prepareInPlaceUpdate.ts")).href;
const HANDOFF_URL = pathToFileURL(join(HERE, "handoffPreparedUpdate.ts")).href;

const cleanups: Array<() => Promise<void>> = [];
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()?.();
});

async function tempDir(prefix: string): Promise<string> {
  const dir = await realpath(await mkdtemp(join(tmpdir(), prefix)));
  cleanups.push(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

/** Drops group/other write everywhere (umask 0002 leaves it, and every swap verifier refuses it). */
async function normalizeModes(path: string): Promise<void> {
  const info = await lstat(path);
  if (info.isSymbolicLink()) return;
  await chmod(path, info.mode & 0o755);
  if (info.isDirectory()) for (const name of await readdir(path)) await normalizeModes(join(path, name));
}

/** An installed app and a staged update beside it, both holding a real app.asar archive. */
async function makeAsarUpdate() {
  const root = await tempDir("goat2-asar-");
  const apps = join(root, "apps");
  const target = join(apps, "GOAT 2.app");
  const staged = join(apps, ".GOAT 2.app.goat2-update-new-abc123");
  for (const [tree, version] of [[target, "1.0.0"], [staged, "1.1.0"]] as const) {
    const source = join(root, "asar-source-" + version);
    await mkdir(join(source, "dist", "lib"), { recursive: true });
    await writeFile(join(source, "package.json"), JSON.stringify({ name: "goat2-desktop", version, main: "dist/main.js" }));
    await writeFile(join(source, "dist", "main.js"), "console.log(" + JSON.stringify(version) + ");\n");
    await writeFile(join(source, "dist", "lib", "chunk.js"), "export const v = " + JSON.stringify(version) + ";\n");
    await mkdir(join(tree, "Contents", "MacOS"), { recursive: true });
    await mkdir(join(tree, "Contents", "Resources", "bin"), { recursive: true });
    await writeFile(join(tree, "Contents", "Info.plist"), "<plist>" + version + "</plist>\n");
    await writeFile(join(tree, "Contents", "MacOS", "GOAT 2"), "#!/bin/sh\n", { mode: 0o755 });
    await writeFile(join(tree, "Contents", "Resources", "bin", "goat2-host"), "host " + version + "\n", { mode: 0o755 });
    await symlink("bin/goat2-host", join(tree, "Contents", "Resources", "goat2-host-link"));
    packDirectoryToAsar(source, join(tree, "Contents", "Resources", "app.asar"));
  }
  await normalizeModes(apps);
  const asar = join(staged, "Contents", "Resources", "app.asar");
  // As tar --no-same-permissions under umask 0002 leaves it: clearGroupOtherWrite must fix the archive itself.
  await chmod(asar, 0o664);
  const devIno = async (path: string) => {
    const info = await lstat(path);
    return { dev: info.dev, ino: info.ino };
  };
  // A second copy for the cross-device staging path (rename fails with EXDEV, so the tree is copied, then removed).
  const exdevSource = join(root, "exdev-source", "GOAT 2.app");
  await cp(staged, exdevSource, { recursive: true, verbatimSymlinks: true });
  const exdevTmp = join(apps, ".GOAT 2.app.goat2-update-new-exdev00");
  return { root, apps, target, staged, asar, exdevSource, exdevTmp, stagedDevIno: await devIno(staged), targetDevIno: await devIno(target) };
}

interface DriverResult {
  readonly electron: string | null;
  readonly hookSeesArchiveAsFolder: boolean;
  readonly errors: Record<string, string>;
  readonly manifest?: string;
  readonly contained?: boolean;
  readonly cleared?: boolean;
  readonly bytes?: number;
  readonly covered?: boolean;
  readonly intact?: boolean;
  readonly stagedAcrossDevices?: boolean;
}

const DRIVER = [
  'const [prepare, handoff, fsp] = await Promise.all([import(' + JSON.stringify(PREPARE_URL) + '), import(' + JSON.stringify(HANDOFF_URL) + '), import("node:fs/promises")]);',
  "const input = JSON.parse(process.argv[2]);",
  "const out = { electron: process.versions.electron ?? null, errors: {} };",
  "out.hookSeesArchiveAsFolder = (await fsp.lstat(input.asar)).isDirectory();",
  "async function step(name, run) { try { out[name] = await run(); } catch (error) { out.errors[name] = String(error?.message ?? error); } }",
  'await step("cleared", async () => { await prepare.clearGroupOtherWrite(input.staged); return true; });',
  'await step("manifest", () => prepare.computeTreeManifestSha256(input.staged));',
  'await step("contained", async () => { await prepare.assertTreeContained(input.staged); return true; });',
  'await step("bytes", () => prepare.treeBytes(input.staged));',
  'await step("covered", () => prepare.treeCoveredBy(input.target, input.staged));',
  'await step("intact", () => handoff.verifyPreparedHandleIntact({ ...input.handle, releaseStagingClaim() {} }));',
  'const exdev = Object.assign(new Error("cross-device link not permitted"), { code: "EXDEV" });',
  'const exdevDeps = { rename: async () => { throw exdev; }, freeBytes: async () => Number.MAX_SAFE_INTEGER, execFile: async () => { throw new Error("no tools"); } };',
  'await step("stagedAcrossDevices", async () => { await prepare.stageBesideTarget(input.exdevSource, input.exdevTmp, input.target, "linux", exdevDeps); return true; });',
  'console.log("RESULT " + JSON.stringify(out));',
].join("\n");

function run(file: string, args: readonly string[], env: NodeJS.ProcessEnv): Promise<{ code: number | null; stdout: string; stderr: string }> {
  return new Promise((resolve, reject) => {
    const child = spawn(file, [...args], { stdio: ["ignore", "pipe", "pipe"], env });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: Buffer) => (stdout += chunk.toString("utf8")));
    child.stderr.on("data", (chunk: Buffer) => (stderr += chunk.toString("utf8")));
    child.once("error", reject);
    child.once("close", (code) => resolve({ code, stdout, stderr }));
  });
}

/** Runs the updater's walkers on the staged update inside a child whose node:fs has the ASAR hook. */
async function runWalkersUnderAsarHook(
  fixture: Awaited<ReturnType<typeof makeAsarUpdate>>,
  runtime: { readonly file: string; readonly args: readonly string[]; readonly env: NodeJS.ProcessEnv },
  expectedManifest: string,
): Promise<DriverResult> {
  const driver = join(fixture.root, "driver.mjs");
  await writeFile(driver, DRIVER);
  const input = {
    asar: fixture.asar,
    staged: fixture.staged,
    target: fixture.target,
    exdevSource: fixture.exdevSource,
    exdevTmp: fixture.exdevTmp,
    handle: {
      method: "linux-tarball",
      stagedPath: fixture.staged,
      stagedDevIno: fixture.stagedDevIno,
      targetPath: fixture.target,
      targetDevIno: fixture.targetDevIno,
      expectedTreeManifestSha256: expectedManifest,
    },
  };
  const result = await run(runtime.file, [...runtime.args, driver, JSON.stringify(input)], runtime.env);
  const line = result.stdout.split("\n").find((l) => l.startsWith("RESULT "));
  assert.ok(line, "driver printed no result (exit " + String(result.code) + "): " + result.stderr.slice(0, 2000));
  return JSON.parse(line.slice("RESULT ".length)) as DriverResult;
}

function findGoat2HostBin(): string | null {
  for (const profile of ["debug", "release"]) {
    const candidate = join(REPO, "target", profile, "goat2-host");
    if (existsSync(candidate)) return candidate;
  }
  return null;
}

function findElectronBin(): string | null {
  if (process.env.ELECTRON_SKIP_BINARY_DOWNLOAD === "1") return null;
  try {
    const electronDir = dirname(createRequire(import.meta.url).resolve("electron/package.json"));
    const pathTxt = join(electronDir, "path.txt");
    if (!existsSync(pathTxt)) return null;
    const rel = readFileSync(pathTxt, "utf8").trim();
    if (!rel) return null;
    const bin = join(electronDir, "dist", rel);
    return existsSync(bin) ? bin : null;
  } catch {
    return null;
  }
}

/** Runs SWAP_HELPER_SCRIPT (no bundled goat2-host: Perl on macOS, Python on Linux) on the fixture. */
async function runSwapHelper(fixture: Awaited<ReturnType<typeof makeAsarUpdate>>, manifest: string, swapBin = "") {
  const staging = join(fixture.root, "staging");
  await mkdir(staging, { recursive: true, mode: 0o700 });
  const logPath = join(fixture.root, "install-helper.log");
  const result = await run(
    "/bin/sh",
    [
      "-c", SWAP_HELPER_SCRIPT, "goat2-update-helper",
      "99999999", fixture.target, fixture.staged, fixture.staged, join(fixture.apps, ".GOAT 2.app.goat2-update-old-abc123"),
      staging, logPath, "exec", "/usr/bin/true", "1", "delete", "foreground", "", "", "", "", manifest, swapBin,
      fixture.root, "", fixture.stagedDevIno.dev + ":" + fixture.stagedDevIno.ino,
      fixture.targetDevIno.dev + ":" + fixture.targetDevIno.ino,
    ],
    { PATH: "/usr/bin:/bin" },
  );
  return { code: result.code, log: await readFile(logPath, "utf8").catch(() => "") };
}

async function assertWalkersSeeArchiveAsFile(
  t: TestContext,
  runtime: { readonly file: string; readonly args: readonly string[]; readonly env: NodeJS.ProcessEnv },
  expectedElectron: string,
): Promise<void> {
  if (process.platform === "win32") return t.skip("the in-place swap helper is POSIX only");
  const fixture = await makeAsarUpdate();
  // The test process is plain Node with no ASAR hook: this is the real on-disk view.
  const expectedManifest = await computeTreeManifestSha256(fixture.staged);
  const expectedBytes = await treeBytes(fixture.staged);

  const out = await runWalkersUnderAsarHook(fixture, runtime, expectedManifest);
  assert.equal(out.electron, expectedElectron);
  assert.equal(out.hookSeesArchiveAsFolder, true, "node:fs in the child must read app.asar as a folder");
  // One comparison, so a regression shows every walker that entered the archive.
  assert.deepEqual(
    {
      errors: out.errors,
      cleared: out.cleared,
      asarMode: (await lstat(fixture.asar)).mode & 0o777,
      manifest: out.manifest,
      contained: out.contained,
      bytes: out.bytes,
      covered: out.covered,
      intact: out.intact,
      stagedAcrossDevices: out.stagedAcrossDevices,
      exdevSourceLeft: existsSync(fixture.exdevSource),
      exdevCopyManifest: await computeTreeManifestSha256(fixture.exdevTmp).catch((error: unknown) => String(error)),
    },
    {
      errors: {},
      cleared: true,
      asarMode: 0o644,
      manifest: expectedManifest,
      contained: true,
      bytes: expectedBytes,
      covered: true,
      intact: true,
      stagedAcrossDevices: true,
      exdevSourceLeft: false,
      exdevCopyManifest: expectedManifest,
    },
  );

  // The manifest the app computed is the one the real verifiers compute with plain syscalls.
  const hostBin = findGoat2HostBin();
  if (hostBin !== null) {
    const devIno = fixture.stagedDevIno.dev + ":" + fixture.stagedDevIno.ino;
    const verify = (manifest: string) =>
      run(hostBin, ["--internal-verify-manifest", fixture.staged, fixture.target, devIno, manifest], cleanHostTestEnv());
    assert.equal((await verify(out.manifest as string)).code, 0, "goat2-host --internal-verify-manifest refused the app's manifest");
    assert.equal((await verify("0".repeat(64))).code, 13);
  } else {
    t.diagnostic("NOT RUN: goat2-host --internal-verify-manifest (build it with cargo build -p goat2-host)");
  }
  const swap = await runSwapHelper(fixture, out.manifest as string);
  assert.equal(swap.code, 0, swap.log);
  assert.match(swap.log, /update swapped in atomically/);
  assert.equal(await readFile(join(fixture.target, "Contents", "Info.plist"), "utf8"), "<plist>1.1.0</plist>\n");
}

describe("updater tree walkers under Electron's ASAR fs hook", () => {
  it("uses original-fs inside Electron and refuses to fall back to the patched node:fs", () => {
    const unpatched = { lstat: async () => undefined } as unknown as typeof nodeFsPromises;
    const asked: string[] = [];
    const load = (id: string) => {
      asked.push(id);
      return { promises: unpatched };
    };
    assert.equal(loadRawFsPromises("45.5.0", load), unpatched);
    assert.deepEqual(asked, ["original-fs"]);
    assert.equal(loadRawFsPromises(undefined, load), nodeFsPromises);
    assert.deepEqual(asked, ["original-fs"], "plain Node needs no original-fs");
    assert.throws(() => loadRawFsPromises("45.5.0", () => ({})), /original-fs/);
  });

  it("hash, check, chmod and measure app.asar as one file (plain-Node ASAR hook)", async (t) => {
    await assertWalkersSeeArchiveAsFile(
      t,
      { file: process.execPath, args: ["--import", pathToFileURL(ASAR_HOOK).href], env: cleanHostTestEnv() },
      "0.0.0-asar-hook-test",
    );
  });

  it("hash, check, chmod and measure app.asar as one file (real Electron)", async (t) => {
    const electron = findElectronBin();
    if (electron === null) return t.skip("the Electron binary is not installed in apps/desktop/node_modules/electron");
    const version = (createRequire(import.meta.url)("electron/package.json") as { readonly version: string }).version;
    await assertWalkersSeeArchiveAsFile(t, { file: electron, args: [], env: cleanHostTestEnv({ ELECTRON_RUN_AS_NODE: "1" }) }, version);
  });

  it("the swap helper names the verifier exit code when integrity fails", async (t) => {
    if (process.platform === "win32") return t.skip("the in-place swap helper is POSIX only");
    const fixture = await makeAsarUpdate();
    await chmod(fixture.asar, 0o644);
    const swap = await runSwapHelper(fixture, "0".repeat(64));
    assert.equal(swap.code, 1);
    assert.match(swap.log, /pre-swap TOCTOU or signed-tree integrity check failed \(code 13\); installed app left unchanged/);
    assert.equal(await readFile(join(fixture.target, "Contents", "Info.plist"), "utf8"), "<plist>1.0.0</plist>\n");
  });
});
