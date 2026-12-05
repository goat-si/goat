#!/usr/bin/env node
// Fetches the runtime a headless GOAT 2 host needs beside goat2-host for one server target and lays it out as the
// server core archive expects (package-platform-release.ts / package-mac-release.ts --server-runtime-dir):
//   <out>/node/bin/node (Windows <out>/node/node.exe) and <out>/node/LICENSE   pinned Node (rt.GOAT2_SERVER_NODE_PINS)
//   <out>/hc (Windows <out>/hc.exe + <out>/conpty/) and <out>/herdr-core/...   pinned herdr-core (rt.GOAT2_HC_PINS)
//   <out>/libonnxruntime.so (Linux) / <out>/onnxruntime.dll (Windows)          pinned Microsoft.ML.OnnxRuntime NuGet
// Every download must match its pinned SHA-256 before anything is extracted. Downloads are kept in --cache-dir.
import { createHash } from "node:crypto";
import { chmod, copyFile, cp, lstat, mkdir, mkdtemp, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as rt from "./release-types.ts";
import type { CommandRunner, CrossArch, PinnedDownload, ReleasePlatform, TargetKey } from "./release-types.ts";

export interface FetchServerRuntimeOptions {
  readonly platform: ReleasePlatform;
  readonly arch: CrossArch;
  readonly outDir: string;
  readonly cacheDir: string;
  readonly repoRoot?: string;
  /** Tests only: replace the pinned downloads (null omits the optional piece). */
  readonly nodePin?: PinnedDownload;
  readonly hcPin?: PinnedDownload | null;
  readonly ortPin?: PinnedDownload | null;
  readonly fetchImpl?: (url: string) => Promise<Uint8Array>;
}

function validateRuntimePlatform(platform: string): ReleasePlatform {
  if (platform === "darwin" || platform === "linux" || platform === "windows") return platform;
  throw new Error(`Invalid runtime platform (expected darwin, linux, or windows): ${JSON.stringify(platform)}`);
}

function runtimeTargetKey(platform: ReleasePlatform, arch: CrossArch): TargetKey {
  if (platform === "darwin") {
    if (arch !== "arm64") throw new Error(`Unsupported darwin arch (expected arm64): ${JSON.stringify(arch)}`);
    return "mac-arm64";
  }
  return rt.targetKeyFor(platform, arch);
}

async function sha256Of(path: string): Promise<string> {
  return createHash("sha256").update(await readFile(path)).digest("hex");
}

async function exists(path: string): Promise<boolean> {
  try {
    await lstat(path);
    return true;
  } catch {
    return false;
  }
}

async function defaultFetch(url: string): Promise<Uint8Array> {
  const res = await fetch(url, { redirect: "follow" });
  if (!res.ok) throw new Error(`download failed (${res.status}): ${url}`);
  return new Uint8Array(await res.arrayBuffer());
}

/** Returns the cached download for pin, fetching it when absent or stale; refuses any file whose SHA-256 differs. */
export async function downloadPinned(
  pin: PinnedDownload,
  cacheDir: string,
  fetchImpl: (url: string) => Promise<Uint8Array> = defaultFetch,
): Promise<string> {
  if (!/^[0-9a-f]{64}$/u.test(pin.sha256)) throw new Error(`invalid pinned SHA-256 for ${pin.url}`);
  const name = basename(new URL(pin.url).pathname);
  if (!/^[A-Za-z0-9._-]+$/u.test(name)) throw new Error(`unsafe download name: ${name}`);
  await mkdir(cacheDir, { recursive: true });
  const target = join(cacheDir, name);
  if ((await exists(target)) && (await sha256Of(target)) === pin.sha256) return target;
  const tmp = await mkdtemp(join(cacheDir, ".download-"));
  try {
    const file = join(tmp, name);
    await writeFile(file, await fetchImpl(pin.url));
    const got = await sha256Of(file);
    if (got !== pin.sha256) throw new Error(`SHA-256 mismatch for ${pin.url}: got ${got}, pinned ${pin.sha256}`);
    await rename(file, target);
    return target;
  } finally {
    await rm(tmp, { recursive: true, force: true });
  }
}

async function extract(archive: string, dest: string, runner: CommandRunner): Promise<void> {
  await mkdir(dest, { recursive: true });
  if (archive.endsWith(".zip") || archive.endsWith(".nupkg")) {
    if (process.platform === "win32") {
      // Windows' own bsdtar reads .zip/.nupkg; GNU tar in Git Bash does not.
      const tar = join(process.env["SystemRoot"] ?? "C:\\Windows", "System32", "tar.exe");
      await rt.requireCommand(runner, tar, ["-xf", archive, "-C", dest]);
    } else {
      await rt.requireCommand(runner, "unzip", ["-qo", archive, "-d", dest]);
    }
  } else {
    await rt.requireCommand(runner, "tar", ["-xzf", archive, "-C", dest]);
  }
}

async function onlyChildDir(dir: string, label: string): Promise<string> {
  const entries = (await readdir(dir, { withFileTypes: true })).filter((e) => !e.name.startsWith("."));
  const only = entries[0];
  if (entries.length !== 1 || only === undefined || !only.isDirectory()) throw new Error(`${label}: expected one top-level folder`);
  return join(dir, only.name);
}

async function copyRegular(src: string, dest: string, label: string): Promise<void> {
  const info = await lstat(src).catch(() => null);
  if (info === null || info.isSymbolicLink() || !info.isFile()) throw new Error(`${label}: missing regular file ${src}`);
  await mkdir(dirname(dest), { recursive: true });
  await copyFile(src, dest);
}

async function copyRegularTree(srcDir: string, destDir: string, label: string): Promise<void> {
  const info = await lstat(srcDir).catch(() => null);
  if (info === null || info.isSymbolicLink() || !info.isDirectory()) throw new Error(`${label}: missing directory ${srcDir}`);
  await mkdir(destDir, { recursive: true });
  await cp(srcDir, destDir, { recursive: true, verbatimSymlinks: true });
}

/** The herdr-core version goat2-host expects (goat2-host-terminal HC_PINNED_VERSION) must be the one shipped. */
export async function assertHcPinMatchesHost(repoRoot: string): Promise<void> {
  const text = await readFile(join(repoRoot, "crates", "goat2-host-terminal", "src", "terminal", "mod.rs"), "utf8");
  const pinned = /^pub const HC_PINNED_VERSION: &str = "([^"]+)";$/mu.exec(text)?.[1];
  if (pinned !== rt.GOAT2_HC_VERSION) {
    throw new Error(`goat2-host pins hc ${String(pinned)}, the server archive ships ${rt.GOAT2_HC_VERSION}`);
  }
}

export async function fetchServerRuntime(
  options: FetchServerRuntimeOptions,
  runner: CommandRunner = rt.defaultCommandRunner,
): Promise<void> {
  const platform = validateRuntimePlatform(options.platform);
  const arch = rt.validateCrossArch(options.arch);
  const key = runtimeTargetKey(platform, arch);
  const defaultRepoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
  const nodePin = options.nodePin ?? rt.GOAT2_SERVER_NODE_PINS[key];
  const hcPin = options.hcPin === undefined ? rt.GOAT2_HC_PINS[key] : (options.hcPin ?? undefined);
  const ortRel = rt.serverOrtRelPath(platform);
  const ortPin = options.ortPin === undefined ? (ortRel !== null ? rt.GOAT2_ORT_NUGET_PIN : undefined) : (options.ortPin ?? undefined);
  if (options.hcPin === undefined && hcPin !== undefined) await assertHcPinMatchesHost(options.repoRoot ?? defaultRepoRoot);
  const outDir = resolve(options.outDir);
  const cacheDir = resolve(options.cacheDir);
  const fetchImpl = options.fetchImpl ?? defaultFetch;

  const nodeArchive = await downloadPinned(nodePin, cacheDir, fetchImpl);
  const hcArchive = hcPin === undefined ? null : await downloadPinned(hcPin, cacheDir, fetchImpl);
  const ortArchive = ortPin === undefined ? null : await downloadPinned(ortPin, cacheDir, fetchImpl);

  await rm(outDir, { recursive: true, force: true });
  await mkdir(outDir, { recursive: true });
  const work = await mkdtemp(join(tmpdir(), "goat2-server-runtime-"));
  try {
    await extract(nodeArchive, join(work, "node"), runner);
    const nodeRoot = await onlyChildDir(join(work, "node"), basename(nodeArchive));
    const nodeSrc = platform === "windows" ? join(nodeRoot, "node.exe") : join(nodeRoot, "bin", "node");
    const nodeDest = join(outDir, rt.serverNodeRelPath(platform));
    await copyRegular(nodeSrc, nodeDest, "Node");
    await copyRegular(join(nodeRoot, "LICENSE"), join(outDir, "node", "LICENSE"), "Node");
    if (platform !== "windows") await chmod(nodeDest, 0o755);

    if (hcArchive !== null) {
      await extract(hcArchive, join(work, "hc"), runner);
      if (platform === "windows") {
        await copyRegular(join(work, "hc", "herdr-core.exe"), join(outDir, "hc.exe"), "herdr-core");
        await copyRegularTree(join(work, "hc", "conpty"), join(outDir, "conpty"), "herdr-core conpty");
        await copyRegular(join(work, "hc", "LICENSE"), join(outDir, "herdr-core", "LICENSE"), "herdr-core");
        await copyRegularTree(join(work, "hc", "THIRD-PARTY-NOTICES"), join(outDir, "herdr-core", "THIRD-PARTY-NOTICES"), "herdr-core notices");
      } else {
        await copyRegular(join(work, "hc", "herdr-core"), join(outDir, "hc"), "herdr-core");
        await chmod(join(outDir, "hc"), 0o755);
        for (const notice of ["LICENSE", "THIRD-PARTY-NOTICES"] as const) {
          await copyRegular(join(work, "hc", notice), join(outDir, "herdr-core", notice), "herdr-core");
        }
      }
    }

    if (ortArchive !== null && ortRel !== null) {
      await extract(ortArchive, join(work, "ort"), runner);
      const rid = platform === "linux" ? `linux-${arch}` : `win-${arch}`;
      const ortSrc = join(work, "ort", "runtimes", rid, "native", ortRel);
      const ortDest = join(outDir, ortRel);
      await copyRegular(ortSrc, ortDest, `ONNX Runtime (${rid})`);
      if (platform === "linux") await chmod(ortDest, 0o755);
    }
  } finally {
    await rm(work, { recursive: true, force: true });
  }
}

function readValue(argv: readonly string[], i: number, flag: string): string {
  const value = argv[i];
  if (value === undefined || value.startsWith("--")) throw new Error(`${flag} requires a value.`);
  return value;
}

export function parseFetchServerRuntimeArgs(argv: readonly string[]): FetchServerRuntimeOptions {
  let platform = "";
  let arch = "";
  let outDir = "";
  let cacheDir = "";
  let repoRoot: string | undefined;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i] ?? "";
    if (arg === "--platform") platform = readValue(argv, ++i, arg);
    else if (arg === "--arch") arch = readValue(argv, ++i, arg);
    else if (arg === "--out") outDir = readValue(argv, ++i, arg);
    else if (arg === "--cache-dir") cacheDir = readValue(argv, ++i, arg);
    else if (arg === "--repo-root") repoRoot = readValue(argv, ++i, arg);
    else throw new Error(`Unknown option: ${arg}`);
  }
  if (!platform || !arch || !outDir || !cacheDir) throw new Error("required: --platform --arch --out --cache-dir");
  return {
    platform: validateRuntimePlatform(platform),
    arch: rt.validateCrossArch(arch),
    outDir,
    cacheDir,
    ...(repoRoot !== undefined ? { repoRoot } : {}),
  };
}

if (rt.isMainModule(import.meta.url)) {
  try {
    const options = parseFetchServerRuntimeArgs(process.argv.slice(2));
    await fetchServerRuntime(options);
    process.stdout.write(`Server runtime for ${options.platform}-${options.arch} in ${resolve(options.outDir)}\n`);
  } catch (error) {
    process.stderr.write(`fetch-server-runtime: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
