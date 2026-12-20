// P14-7: the packaging hook that ships a prepared compile cache (apps/desktop/src/runtime/compileCache.ts) inside a
// desktop package, so the first launch after an install or update reuses V8 code for every lazy main-process chunk.
//
// It runs the staged app once, after its fuses were flipped, with GOAT2_WARM_COMPILE_CACHE=prepare: a normal Electron
// main process (never ELECTRON_RUN_AS_NODE; the RunAsNode fuse stays off and nothing here needs it) that loads every
// lazy chunk from resources/app.asar and writes resources/node-compile-cache. Then it checks what that run wrote.
//
// - Only where the target runs natively: same OS and CPU architecture (os.machine(), so an emulated Node still counts
//   the real CPU). Anything else is skipped with its reason, which the packager prints; nothing is emulated.
// - The run's environment is built from scratch: a scratch data dir, home and temp folder, GOAT2_WARM_COMPILE_CACHE and
//   GOAT2_DATA_DIR, the few system variables the OS needs; never the packager's GOAT2_*, NODE_OPTIONS or
//   ELECTRON_RUN_AS_NODE.
// - Linux: --no-sandbox (a staged chrome-sandbox is not set-uid root) and, with no display, --ozone-platform=headless.
// - A run that fails, times out or leaves an incomplete cache throws: the packager stops.
// - Used by scripts/release/package-platform-release.ts (Linux and Windows) and scripts/build-dev-app.sh (macOS,
//   Stage 2 between pre-sign and final re-sign; docs/design/devlog/2026-12-13-p14-7-compile-cache-packaging-index-refresh.md).
import { spawn } from "node:child_process";
import { lstat, mkdir, mkdtemp, open, readdir, readFile, realpath, rm, stat } from "node:fs/promises";
import { machine, tmpdir } from "node:os";
import { join, posix, resolve, win32 } from "node:path";
import { fileURLToPath } from "node:url";
import {
  BOOT_CHUNKS_FILE,
  COMPILE_CACHE_DIR_NAME,
  PREPARED_DIST_PREFIX,
  PREPARED_MANIFEST_FILE,
  compileCacheVersionKey,
  parseBootChunks,
  parsePreparedManifest,
} from "../src/runtime/compileCache.ts";
import { readAsarHeader } from "./pack-app-asar.ts";

export type TargetPlatform = "darwin" | "linux" | "win32";
export type TargetArch = "x64" | "arm64";

/** The prepare run is stopped after this long (the app caps its own warm run at 60 s). */
export const PREPARE_TIMEOUT_MS = 120_000;

export interface PackagedAppLayout {
  readonly resourcesDir: string;
  readonly executable: string;
  readonly preparedDir: string;
}

/** Where a staged app keeps its resources and executable: <app>/Contents/... on macOS, <dir>/resources elsewhere. */
export function packagedAppLayout(platform: TargetPlatform, appPath: string, exeName: string): PackagedAppLayout {
  const path = platform === "win32" ? win32 : posix;
  const resourcesDir = platform === "darwin" ? path.join(appPath, "Contents", "Resources") : path.join(appPath, "resources");
  const executable = platform === "darwin" ? path.join(appPath, "Contents", "MacOS", exeName) : path.join(appPath, exeName);
  return { resourcesDir, executable, preparedDir: path.join(resourcesDir, COMPILE_CACHE_DIR_NAME) };
}

/** os.machine() as a release arch (null: a CPU no package targets). */
export function nativeArch(machineName: string): TargetArch | null {
  const name = machineName.toLowerCase();
  if (name === "x86_64" || name === "amd64" || name === "x64") return "x64";
  if (name === "aarch64" || name === "arm64" || name.startsWith("armv8")) return "arm64";
  return null;
}

export type WarmGuard = { readonly run: true } | { readonly run: false; readonly reason: string };

/** Runs the prepare step only where the target app runs natively. */
export function compileCacheWarmGuard(
  host: { readonly platform: NodeJS.Platform; readonly machine: string },
  target: { readonly platform: TargetPlatform; readonly arch: TargetArch },
): WarmGuard {
  const wanted = target.platform + "-" + target.arch;
  if (host.platform !== target.platform) return { run: false, reason: "a " + wanted + " app does not run on " + host.platform };
  const arch = nativeArch(host.machine);
  if (arch === null) return { run: false, reason: "unknown CPU " + host.machine };
  if (arch !== target.arch) return { run: false, reason: "a " + wanted + " app does not run natively on " + host.platform + "-" + arch };
  return { run: true };
}

const SYSTEM_VARIABLES: Readonly<Record<TargetPlatform, readonly string[]>> = {
  win32: ["SystemRoot", "windir", "SystemDrive", "ComSpec", "PATHEXT", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS", "OS"],
  linux: ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "LANG", "LC_ALL"],
  darwin: ["LANG"],
};

/** The prepare run's whole environment (nothing else is inherited). */
export function warmEnvironment(
  platform: TargetPlatform,
  scratchDir: string,
  inherited: Readonly<Record<string, string | undefined>>,
): Record<string, string> {
  const path = platform === "win32" ? win32 : posix;
  const env: Record<string, string> = {};
  const pathValue = inherited["PATH"] ?? inherited["Path"];
  if (pathValue !== undefined) env["PATH"] = pathValue;
  for (const name of SYSTEM_VARIABLES[platform]) {
    const value = inherited[name];
    if (value !== undefined && value !== "") env[name] = value;
  }
  const home = path.join(scratchDir, "home");
  const temp = path.join(scratchDir, "tmp");
  if (platform === "win32") {
    Object.assign(env, { USERPROFILE: home, APPDATA: path.join(home, "AppData", "Roaming"), LOCALAPPDATA: path.join(home, "AppData", "Local"), TEMP: temp, TMP: temp });
  } else if (platform === "darwin") {
    // Cocoa/CoreFoundation look up ~/Library from the account record unless CFFIXED_USER_HOME is set.
    Object.assign(env, { HOME: home, CFFIXED_USER_HOME: home, TMPDIR: temp });
  } else {
    Object.assign(env, { HOME: home, TMPDIR: temp });
  }
  env["GOAT2_DATA_DIR"] = path.join(scratchDir, "data");
  env["GOAT2_WARM_COMPILE_CACHE"] = "prepare";
  return env;
}

/** Electron switches for the prepare run: no GPU; on Linux no set-uid sandbox and, without a display, no display. */
export function warmArguments(platform: TargetPlatform, env: Readonly<Record<string, string | undefined>>): string[] {
  if (platform !== "linux") return ["--disable-gpu"];
  const display = (env["DISPLAY"] ?? "") !== "" || (env["WAYLAND_DISPLAY"] ?? "") !== "";
  return ["--no-sandbox", "--disable-gpu", ...(display ? [] : ["--ozone-platform=headless"])];
}

export interface PreparedListingEntry {
  readonly name: string;
  readonly kind: "file" | "dir" | "other";
  readonly size: number;
}

/** What a prepared cache must hold. chunks null: not checked (a verifier that cannot list app.asar). */
export interface PreparedExpectation {
  readonly platform: TargetPlatform;
  readonly arch: TargetArch;
  readonly versionKey: string;
  readonly electron: string | null;
  readonly chunks: readonly string[] | null;
}

/** Every problem with a prepared cache folder's contents ([] = a complete cache for this package). */
export function verifyPreparedCompileCache(listing: readonly PreparedListingEntry[], manifestText: string | null, expected: PreparedExpectation): string[] {
  if (manifestText === null) return ["no " + PREPARED_MANIFEST_FILE];
  const manifest = parsePreparedManifest(manifestText);
  if (typeof manifest === "string") return [manifest];
  const issues: string[] = [];
  const { runtime } = manifest;
  if (runtime.platform !== expected.platform || runtime.arch !== expected.arch) {
    issues.push("made on " + runtime.platform + "-" + runtime.arch + ", package is " + expected.platform + "-" + expected.arch);
  }
  if (expected.electron !== null && runtime.electron !== expected.electron) issues.push("made by Electron " + runtime.electron + ", package ships " + expected.electron);
  if (manifest.versionKey !== expected.versionKey) issues.push("made for " + manifest.versionKey + ", package is " + expected.versionKey);
  if (expected.chunks !== null) {
    const modules = new Set(manifest.entries.map((entry) => entry.module));
    const wanted = new Set(expected.chunks.map((chunk) => PREPARED_DIST_PREFIX + chunk));
    const missing = [...wanted].filter((module) => !modules.has(module));
    const extra = [...modules].filter((module) => !wanted.has(module));
    if (missing.length > 0) issues.push("no entry for " + missing.join(", "));
    if (extra.length > 0) issues.push("entries for chunks the package lacks: " + extra.join(", "));
  }
  const byName = new Map(listing.map((entry) => [entry.name, entry]));
  for (const entry of manifest.entries) {
    const file = byName.get(entry.file);
    if (file === undefined || file.kind !== "file" || file.size === 0) issues.push("entry file " + entry.file + " missing or empty");
  }
  const shipped = new Set([PREPARED_MANIFEST_FILE, ...manifest.entries.map((entry) => entry.file)]);
  const stray = listing.filter((entry) => !shipped.has(entry.name)).map((entry) => entry.name + (entry.kind === "dir" ? "/" : ""));
  if (stray.length > 0) issues.push("unlisted files: " + stray.join(", "));
  return issues;
}

/** The prepared folder's listing and manifest text (null: no folder). */
export async function readPreparedCompileCache(preparedDir: string): Promise<{ readonly listing: PreparedListingEntry[]; readonly manifestText: string | null } | null> {
  const names = await readdir(preparedDir, { withFileTypes: true }).catch(() => null);
  if (names === null) return null;
  const listing: PreparedListingEntry[] = [];
  for (const entry of names) {
    const kind = entry.isSymbolicLink() ? "other" : entry.isFile() ? "file" : entry.isDirectory() ? "dir" : "other";
    const size = kind === "file" ? (await stat(join(preparedDir, entry.name))).size : 0;
    listing.push({ name: entry.name, kind, size });
  }
  const manifestText = await readFile(join(preparedDir, PREPARED_MANIFEST_FILE), "utf8").catch(() => null);
  return { listing, manifestText };
}

export type AsarDistChunksResult =
  | { readonly status: "chunks"; readonly chunks: readonly string[] }
  | { readonly status: "no-dist" }
  | { readonly status: "missing" }
  | { readonly status: "error"; readonly message: string };

const MAX_BOOT_CHUNKS_BYTES = 64 * 1024;

async function readAsarEntryUtf8(asarPath: string, headerSize: number, offset: string, size: number): Promise<string> {
  const byteOffset = Number(offset);
  if (!Number.isSafeInteger(byteOffset) || byteOffset < 0 || !Number.isSafeInteger(size) || size < 0 || size > MAX_BOOT_CHUNKS_BYTES) {
    throw new Error("invalid " + BOOT_CHUNKS_FILE + " entry bounds in app.asar");
  }
  const fh = await open(asarPath, "r");
  try {
    const buf = Buffer.alloc(size);
    const { bytesRead } = await fh.read(buf, 0, size, headerSize + byteOffset);
    if (bytesRead !== size) throw new Error("truncated " + BOOT_CHUNKS_FILE + " in app.asar");
    return buf.toString("utf8");
  } finally {
    await fh.close();
  }
}

/** Reads the direct lazy dist/*.js chunks (excluding main.js and any static boot chunks in boot-chunks.json) from app.asar. */
export async function asarDistChunks(asarPath: string): Promise<AsarDistChunksResult> {
  const present = await stat(asarPath).then((st) => st.isFile(), () => false);
  if (!present) return { status: "missing" };
  try {
    const { header, headerSize } = readAsarHeader(asarPath);
    const distNode = header.files["dist"];
    if (distNode === undefined || !("files" in distNode)) return { status: "no-dist" };
    const skip = new Set<string>(["main.js"]);
    const bootNode = distNode.files[BOOT_CHUNKS_FILE];
    if (bootNode !== undefined && !("files" in bootNode)) {
      if (bootNode.offset === undefined) return { status: "error", message: BOOT_CHUNKS_FILE + " is unpacked or has no offset in app.asar" };
      const text = await readAsarEntryUtf8(asarPath, headerSize, bootNode.offset, bootNode.size);
      const parsed = parseBootChunks(text);
      if (parsed === null) return { status: "error", message: "invalid " + BOOT_CHUNKS_FILE + " in app.asar" };
      for (const name of parsed) skip.add(name);
    }
    const chunks = Object.entries(distNode.files)
      .filter(([name, node]) => !("files" in node) && name.endsWith(".js") && !skip.has(name))
      .map(([name]) => name)
      .sort();
    return chunks.length > 0 ? { status: "chunks", chunks } : { status: "no-dist" };
  } catch (error) {
    return { status: "error", message: error instanceof Error ? error.message : String(error) };
  }
}

export interface WarmRunResult {
  readonly code: number | null;
  readonly signal: string | null;
  readonly timedOut: boolean;
  /** The end of what the run printed. */
  readonly output: string;
}

export type WarmRunner = (executable: string, args: readonly string[], options: { readonly env: Record<string, string>; readonly timeoutMs: number }) => Promise<WarmRunResult>;

const OUTPUT_TAIL = 8 * 1024;
/** After the app exited (or was killed at the cap), how long a helper still holding its output may delay the result. */
const EXIT_DRAIN_MS = 3_000;

/**
 * Starts the app with exactly env (nothing inherited) and stops it at timeoutMs. Resolves once its output closed, or at
 * most EXIT_DRAIN_MS after it exited: a leftover helper holding the pipes never keeps packaging waiting.
 */
export const spawnWarmRun: WarmRunner = (executable, args, options) =>
  new Promise((resolve) => {
    let output = "";
    const keep = (chunk: Buffer) => {
      output = (output + chunk.toString("utf8")).slice(-OUTPUT_TAIL);
    };
    const child = spawn(executable, [...args], { env: options.env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    let timedOut = false;
    let drain: ReturnType<typeof setTimeout> | null = null;
    let settled = false;
    const finish = (result: WarmRunResult) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (drain !== null) clearTimeout(drain);
      resolve(result);
    };
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill("SIGKILL");
      // The kill may not end what holds the pipes: the result does not wait for them past the drain.
      drain = setTimeout(() => finish({ code: null, signal: "SIGKILL", timedOut, output }), EXIT_DRAIN_MS);
    }, options.timeoutMs);
    child.stdout.on("data", keep);
    child.stderr.on("data", keep);
    child.on("error", (error) => finish({ code: null, signal: null, timedOut, output: output + String(error) }));
    child.on("exit", (code, signal) => {
      if (drain !== null) clearTimeout(drain);
      drain = setTimeout(() => finish({ code, signal, timedOut, output }), EXIT_DRAIN_MS);
    });
    child.on("close", (code, signal) => finish({ code, signal, timedOut, output }));
  });

/** Every path under root (folders with a trailing slash) with its size and mtime, except the prepared cache folder. */
export async function snapshotAppTree(root: string, preparedRel: string): Promise<Map<string, string>> {
  const out = new Map<string, string>();
  const walk = async (rel: string): Promise<void> => {
    for (const entry of await readdir(join(root, rel), { withFileTypes: true })) {
      const child = rel === "" ? entry.name : rel + "/" + entry.name;
      if (child === preparedRel) continue;
      const info = await lstat(join(root, child));
      if (entry.isDirectory() && !entry.isSymbolicLink()) {
        out.set(child + "/", "dir");
        await walk(child);
      } else {
        out.set(child, info.size + ":" + info.mtimeMs);
      }
    }
  };
  await walk("");
  return out;
}

/** What changed between two snapshots: added, removed or rewritten paths. */
export function appTreeChanges(before: ReadonlyMap<string, string>, after: ReadonlyMap<string, string>): string[] {
  const changes: string[] = [];
  for (const [path, stamp] of after) {
    const was = before.get(path);
    if (was === undefined) changes.push("added " + path);
    else if (was !== stamp) changes.push("rewrote " + path);
  }
  for (const path of before.keys()) if (!after.has(path)) changes.push("removed " + path);
  return changes.sort();
}

export type PreparedCompileCacheResult =
  | { readonly status: "prepared"; readonly entries: number; readonly preparedDir: string }
  | { readonly status: "skipped"; readonly reason: string };

export function describePreparedCompileCache(result: PreparedCompileCacheResult): string {
  return result.status === "prepared"
    ? "prepared compile cache: " + result.entries + " entries in " + result.preparedDir
    : "prepared compile cache skipped: " + result.reason;
}

/**
 * Fills <resources>/node-compile-cache of the staged, fused app at appPath by running it once, then checks it against
 * the chunks it must cover. Skipped (with the reason) where the target does not run natively; throws on any failure.
 */
export async function prepareBundledCompileCache(options: {
  readonly platform: TargetPlatform;
  readonly arch: TargetArch;
  readonly appPath: string;
  readonly exeName: string;
  readonly versionKey: string;
  readonly chunks: readonly string[];
  readonly electronVersion: string;
  readonly host?: { readonly platform: NodeJS.Platform; readonly machine: string };
  readonly run?: WarmRunner;
  readonly inheritedEnv?: Readonly<Record<string, string | undefined>>;
  readonly timeoutMs?: number;
}): Promise<PreparedCompileCacheResult> {
  const guard = compileCacheWarmGuard(options.host ?? { platform: process.platform, machine: machine() }, options);
  if (!guard.run) return { status: "skipped", reason: guard.reason };
  if (options.chunks.length === 0) throw new Error("no lazy chunks to prepare a compile cache for");
  // Always resolve the staged app path so macOS /var -> /private/var symlinks match Electron's module paths.
  const appPath = await realpath(options.appPath).catch(() => resolve(options.appPath));
  const layout = packagedAppLayout(options.platform, appPath, options.exeName);
  const pathApi = options.platform === "win32" ? win32 : posix;
  // A stapled bundle has shipped: removing its sealed cache below would break its signature.
  const ticket = pathApi.join(pathApi.dirname(layout.resourcesDir), "CodeResources");
  if (await stat(ticket).then(() => true, () => false)) throw new Error("the app carries a notarization ticket (" + ticket + "): a shipped bundle is never prepared");
  // A kept stage may hold an earlier run's folder: this run starts from nothing.
  await rm(layout.preparedDir, { recursive: true, force: true });
  // Nothing but the prepared folder may change in the app: whatever else the run wrote would ship.
  const preparedRel = pathApi.relative(appPath, layout.preparedDir).split(pathApi.sep).join("/");
  const before = await snapshotAppTree(appPath, preparedRel);
  const scratch = await mkdtemp(join(tmpdir(), "goat2-compile-cache-"));
  let result: WarmRunResult;
  let desktopLog = "";
  try {
    const env = warmEnvironment(options.platform, scratch, options.inheritedEnv ?? process.env);
    for (const dir of [env["HOME"], env["USERPROFILE"], env["APPDATA"], env["LOCALAPPDATA"], env["TMPDIR"], env["TEMP"]]) {
      if (dir !== undefined) await mkdir(dir, { recursive: true });
    }
    result = await (options.run ?? spawnWarmRun)(layout.executable, warmArguments(options.platform, env), { env, timeoutMs: options.timeoutMs ?? PREPARE_TIMEOUT_MS });
    desktopLog = (await readFile(join(env["GOAT2_DATA_DIR"] ?? scratch, "logs", "desktop.log"), "utf8").catch(() => "")).slice(-OUTPUT_TAIL);
  } finally {
    // Electron's helper processes can hold the scratch folder for a moment after the app exits.
    await rm(scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }).catch(() => undefined);
  }
  const lines = (text: string) => text.split(/\r?\n/u).filter((line) => line.includes("compile cache")).slice(-4).join(" | ");
  if (result.code !== 0) {
    const how = result.timedOut ? "stopped after " + (options.timeoutMs ?? PREPARE_TIMEOUT_MS) + " ms" : result.code === null ? "ended by " + String(result.signal) : "exit " + result.code;
    throw new Error("the prepare run failed (" + how + "): " + (lines(desktopLog) || result.output.trim().slice(-2000)));
  }
  const changed = appTreeChanges(before, await snapshotAppTree(appPath, preparedRel));
  if (changed.length > 0) throw new Error("the prepare run changed the app outside " + COMPILE_CACHE_DIR_NAME + ": " + changed.slice(0, 10).join(", "));
  const read = await readPreparedCompileCache(layout.preparedDir);
  const issues = read === null
    ? ["the prepare run wrote no " + COMPILE_CACHE_DIR_NAME + " folder"]
    : verifyPreparedCompileCache(read.listing, read.manifestText, { platform: options.platform, arch: options.arch, versionKey: options.versionKey, electron: options.electronVersion, chunks: options.chunks });
  if (issues.length > 0) throw new Error("the prepared compile cache is not complete: " + issues.join("; "));
  return { status: "prepared", entries: options.chunks.length, preparedDir: layout.preparedDir };
}

/** verify-release-artifacts & package-mac-release: checks the prepared cache a shipped desktop app carries. */
export async function checkPreparedCompileCache(params: {
  readonly platform: TargetPlatform;
  readonly arch: TargetArch;
  readonly appPath: string;
  readonly version: string;
  readonly shortSha: string;
  readonly label: string;
  readonly problems: string[];
  readonly checks: string[];
  readonly requirePresent?: boolean;
}): Promise<void> {
  const { resourcesDir, preparedDir } = packagedAppLayout(params.platform, params.appPath, "");
  const read = await readPreparedCompileCache(preparedDir);
  if (read === null) {
    if (params.requirePresent === true) {
      const relDir = params.platform === "darwin" ? "Contents/Resources/" + COMPILE_CACHE_DIR_NAME : "resources/" + COMPILE_CACHE_DIR_NAME;
      params.problems.push(params.label + ": prepared compile cache: missing " + relDir);
    } else {
      params.checks.push(params.label + ": no prepared compile cache (the first launch compiles)");
    }
    return;
  }
  const asarChunks = await asarDistChunks(join(resourcesDir, "app.asar"));
  if (asarChunks.status === "error") {
    params.problems.push(params.label + ": prepared compile cache: app.asar unreadable: " + asarChunks.message);
    return;
  }
  const versionKey = compileCacheVersionKey(params.version, params.shortSha);
  const issues = verifyPreparedCompileCache(read.listing, read.manifestText, {
    platform: params.platform,
    arch: params.arch,
    versionKey,
    electron: null,
    chunks: asarChunks.status === "chunks" ? asarChunks.chunks : null,
  });
  if (issues.length > 0) for (const issue of issues) params.problems.push(params.label + ": prepared compile cache: " + issue);
  else params.checks.push(params.label + ": prepared compile cache (" + (read.listing.length - 1) + " entries)");
}

export interface PrepareCliArgs {
  readonly platform: TargetPlatform;
  readonly arch: TargetArch;
  readonly appPath: string;
  readonly exeName: string;
  readonly version: string;
  readonly commit: string;
  readonly electronVersion: string;
  readonly timeoutMs?: number;
}

export function parsePrepareArgs(argv: readonly string[]): PrepareCliArgs {
  let platform: TargetPlatform | undefined;
  let arch: TargetArch | undefined;
  let appPath: string | undefined;
  let exeName: string | undefined;
  let version: string | undefined;
  let commit: string | undefined;
  let electronVersion: string | undefined;
  let timeoutMs: number | undefined;
  const valueOf = (i: number, flag: string): string => {
    const val = argv[i];
    if (val === undefined || val.startsWith("--")) throw new Error(flag + " requires a value");
    return val;
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--platform") {
      const val = valueOf(++i, arg);
      if (val !== "darwin" && val !== "linux" && val !== "win32") throw new Error("--platform must be darwin, linux or win32");
      platform = val;
    } else if (arg === "--arch") {
      const val = valueOf(++i, arg);
      if (val !== "x64" && val !== "arm64") throw new Error("--arch must be x64 or arm64");
      arch = val;
    } else if (arg === "--app") appPath = valueOf(++i, arg);
    else if (arg === "--exe") exeName = valueOf(++i, arg);
    else if (arg === "--version") version = valueOf(++i, arg);
    else if (arg === "--commit") commit = valueOf(++i, arg);
    else if (arg === "--electron-version") electronVersion = valueOf(++i, arg);
    else if (arg === "--timeout-ms") {
      const raw = Number(valueOf(++i, arg));
      if (!Number.isInteger(raw) || raw <= 0) throw new Error("--timeout-ms must be a positive integer");
      timeoutMs = raw;
    } else {
      throw new Error("unknown argument: " + String(arg));
    }
  }
  if (!platform) throw new Error("missing required flag: --platform");
  if (!arch) throw new Error("missing required flag: --arch");
  if (!appPath) throw new Error("missing required flag: --app");
  if (!exeName) throw new Error("missing required flag: --exe");
  if (!version) throw new Error("missing required flag: --version");
  if (!commit) throw new Error("missing required flag: --commit");
  if (!electronVersion) throw new Error("missing required flag: --electron-version");
  return { platform, arch, appPath, exeName, version, commit, electronVersion, ...(timeoutMs !== undefined ? { timeoutMs } : {}) };
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

if (isMainModule()) {
  let args: PrepareCliArgs;
  try {
    args = parsePrepareArgs(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`prepare-compile-cache: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(2);
  }
  try {
    const layout = packagedAppLayout(args.platform, args.appPath, args.exeName);
    const asar = await asarDistChunks(join(layout.resourcesDir, "app.asar"));
    if (asar.status === "missing") throw new Error("app.asar not found at " + join(layout.resourcesDir, "app.asar"));
    if (asar.status === "error") throw new Error("app.asar unreadable: " + asar.message);
    if (asar.status === "no-dist") throw new Error("app.asar contains no lazy dist/*.js chunks");
    const result = await prepareBundledCompileCache({
      platform: args.platform,
      arch: args.arch,
      appPath: args.appPath,
      exeName: args.exeName,
      versionKey: compileCacheVersionKey(args.version, args.commit),
      chunks: asar.chunks,
      electronVersion: args.electronVersion,
      ...(args.timeoutMs !== undefined ? { timeoutMs: args.timeoutMs } : {}),
    });
    process.stdout.write(describePreparedCompileCache(result) + "\n");
  } catch (error) {
    process.stderr.write(`prepare-compile-cache: ${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  }
}
