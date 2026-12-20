// Perf-R1 and P14-7: Node's module compile cache for the Electron main process (docs/design/devlog/2026-12-11-perf-r1-desktop-reclaim-compile-cache.md,
// docs/design/devlog/2026-12-13-p14-7-compile-cache-packaging-index-refresh.md).
//
// main.ts enables it right after the app's paths are set and before it starts import("./mainSubsystems.ts"), so V8's
// code cache for every lazily loaded main-process chunk (the subsystems, request-time modules) is written once and
// reused by later launches instead of compiling those chunks again. The boot chunk itself (dist/main.js) is already
// compiled when main.ts runs; NODE_COMPILE_CACHE set at launch covers it too.
//
// - Where: ~/Library/Caches/<bundleId>/node-compile-cache/<version> on macOS (a cache the OS may purge), and
//   <userData>/node-compile-cache/<version> elsewhere. Node adds its own subfolder per Node version, arch and V8 flags.
//   Portable mode: an entry is keyed by the chunk's path relative to that subfolder, so a prepared cache can seed it.
// - Prepared cache (P14-7, as GOAT 1 scripts/lib/server-compile-cache.ts @916b5ccc1b2): a packaged app may carry
//   <resources>/node-compile-cache (manifest.json and one file per lazy chunk), made at packaging time by the packaged
//   app itself (GOAT2_WARM_COMPILE_CACHE=prepare, apps/desktop/scripts/prepare-compile-cache.ts). When its runtime
//   (Electron, Node, platform, arch, V8 cache tag) and version key are this app's, each missing per-user entry is linked
//   to the shipped file (copied when no link can be made). Node writes a cache file to a temporary name and renames it
//   over the entry, so a shipped file is only ever read: a signed bundle or an install folder is never written.
// - NODE_COMPILE_CACHE already set: the person's folder wins; the app calls enableCompileCache() without a folder and
//   seeds nothing.
// - After the first window painted, folders of other versions unused for 7 days are removed (asynchronously).
// - GOAT2_WARM_COMPILE_CACHE=1: load every lazy chunk in dist, flush the cache, write .ready into the cache folder and
//   exit. =prepare (packaged app only): the same into <resources>/node-compile-cache, then lay it out as a prepared
//   cache. Capped at 60 s. No window, tray or host starts.
import * as nodeModule from "node:module";
import { constants as fsConstants, copyFileSync, existsSync, linkSync, lstatSync, readFileSync, realpathSync, symlinkSync } from "node:fs";
import { chmod, copyFile, readdir, readFile, rm, stat, utimes, writeFile } from "node:fs/promises";
import * as nodePath from "node:path";
import { dirname, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
import { cachedDataVersionTag } from "node:v8";
import { crc32 } from "node:zlib";

export const COMPILE_CACHE_DIR_NAME = "node-compile-cache";
export const COMPILE_CACHE_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;
export const COMPILE_CACHE_WARM_CAP_MS = 60_000;
export const BOOT_CHUNKS_FILE = "boot-chunks.json";

/** Parses dist/boot-chunks.json (entry + static sibling chunks loaded before main.ts runs). */
export function parseBootChunks(text: string): readonly string[] | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return null;
  }
  if (!Array.isArray(parsed)) return null;
  const out: string[] = [];
  for (const item of parsed) {
    if (
      typeof item !== "string" ||
      !item.endsWith(".js") ||
      item.includes("/") ||
      item.includes("\\") ||
      item === "." ||
      item === ".."
    ) {
      return null;
    }
    out.push(item);
  }
  return out;
}
export const COMPILE_CACHE_READY_FILE = ".ready";
/** In <resources>/node-compile-cache: the prepared cache's description. */
export const PREPARED_MANIFEST_FILE = "manifest.json";
/** Where every main-process chunk is loaded from in a packaged app, relative to its resources folder. */
export const PREPARED_DIST_PREFIX = "app.asar/dist/";
const PREPARED_MODULE = /^app\.asar\/dist\/[^/\\]+\.js$/u;
/** Node names a cache file after its key: eight lowercase hex digits. */
const CACHE_FILE = /^[0-9a-f]{8}$/u;
/** Node's CachedCodeType for an ES module (src/compile_cache.h: kESM = 1); every dist chunk is one. */
const ESM_CACHE_TYPE = 1;

/** The part of node:module this uses (Node 24.12+ for portable). */
export interface CompileCacheApi {
  enableCompileCache(options?: string | { readonly directory?: string; readonly portable?: boolean }): {
    readonly status: number;
    readonly message?: string;
    readonly directory?: string;
  };
  flushCompileCache(): void;
  getCompileCacheDir(): string | undefined;
  readonly constants: {
    readonly compileCacheStatus: { readonly FAILED: number; readonly ENABLED: number; readonly ALREADY_ENABLED: number; readonly DISABLED: number };
  };
}

export interface CompileCacheOutcome {
  /** app: the app chose the version folder; env: NODE_COMPILE_CACHE chose it; prepare: the packaging run's folder. */
  readonly source: "app" | "env" | "prepare";
  /** skipped: an AppImage, whose mount path (part of every cache key) changes at each launch. */
  readonly status: "enabled" | "already-enabled" | "disabled" | "skipped" | "failed";
  /** The folder Node writes to (with its own runtime subfolder), when the cache is on. */
  readonly directory: string | null;
  /** <root>/<version>, the folder pruning keeps; null when NODE_COMPILE_CACHE or a packaging run chose the folder. */
  readonly versionDir: string | null;
  readonly message?: string;
}

export type CompileCacheWarmMode = "user" | "prepare";

/** What a prepared cache was made with; Node reads an entry only with all of it the same. */
export interface PreparedRuntime {
  readonly electron: string;
  readonly node: string;
  readonly platform: string;
  readonly arch: string;
  /** v8.cachedDataVersionTag(): the V8 version and flags, part of Node's cache subfolder name. */
  readonly v8Tag: number;
}

export interface PreparedEntry {
  /** app.asar/dist/<chunk>.js */
  readonly module: string;
  /** The cache file in the prepared folder. */
  readonly file: string;
}

export interface PreparedManifest {
  readonly format: 1;
  readonly versionKey: string;
  readonly runtime: PreparedRuntime;
  readonly entries: readonly PreparedEntry[];
}

const SAFE_KEY = /^[A-Za-z0-9._-]+$/u;
/** Set by the AppImage runtime to the image's path. */
const APPIMAGE_ENV = "APPIMAGE";
/** desktop.log detail of a prepare run outside a packaged app (never shown in the UI). */
const PREPARE_NEEDS_PACKAGED_APP = "a prepare run needs a packaged app";
/** desktop.log details of the prepare refusals below. */
const PREPARE_ALREADY_PREPARED = "the app already has a prepared cache (packaging removes it first)";
const PREPARE_STAPLED_APP = "the app carries a notarization ticket (cannot prepare an already-shipped bundle)";
/** Seed skip reason: the per-user cache and the app are on different drives. */
export const PREPARED_OTHER_VOLUME = "the cache and the app are on different drives";

export function compileCacheRoot(input: { readonly platform: NodeJS.Platform; readonly homeDir: string; readonly bundleId: string; readonly userDataDir: string }): string {
  return input.platform === "darwin"
    ? join(input.homeDir, "Library", "Caches", input.bundleId, COMPILE_CACHE_DIR_NAME)
    : join(input.userDataDir, COMPILE_CACHE_DIR_NAME);
}

/** <version>-<commit> as one file-safe folder name (at most 80 characters). */
export function compileCacheVersionKey(version: string, commit: string): string {
  const raw = commit !== "" && commit !== "unknown" ? version + "-" + commit : version;
  const key = raw.replace(/[^A-Za-z0-9._-]+/gu, "_").slice(0, 80);
  return key === "" || key === "." || key === ".." ? "unversioned" : key;
}

/** GOAT2_WARM_COMPILE_CACHE: 1 fills the per-user cache, prepare the packaged app's prepared cache. */
export function compileCacheWarmMode(env: Readonly<Record<string, string | undefined>>): CompileCacheWarmMode | null {
  const value = env["GOAT2_WARM_COMPILE_CACHE"];
  return value === "1" ? "user" : value === "prepare" ? "prepare" : null;
}

/** This process's runtime, as a prepared cache records it. */
export function currentPreparedRuntime(): PreparedRuntime {
  return {
    electron: process.versions.electron ?? "",
    node: process.version,
    platform: process.platform,
    arch: process.arch,
    v8Tag: cachedDataVersionTag(),
  };
}

/**
 * The name Node 24 gives the portable cache entry of an ES module: CRC32 of the type byte, then of the module's path
 * relative to the cache's runtime subfolder. A prepare run checks it against the files Node wrote before shipping.
 */
export function compileCacheKey(activeDir: string, filename: string): string {
  return crc32(relative(activeDir, filename), crc32(Uint8Array.of(ESM_CACHE_TYPE))).toString(16).padStart(8, "0");
}

/**
 * Whether Node can key a chunk in dir by a path relative to the cache folder activeDir: not across drives on Windows,
 * where it keeps the absolute name (std::filesystem lexically_relative returns nothing).
 */
export function portableKeyReaches(activeDir: string, dir: string, path: Pick<typeof nodePath, "relative" | "isAbsolute"> = nodePath): boolean {
  return !path.isAbsolute(path.relative(activeDir, dir));
}

function enableAt(
  api: CompileCacheApi,
  options: { readonly directory: string; readonly portable: true } | undefined,
  source: CompileCacheOutcome["source"],
  versionDir: string | null,
): CompileCacheOutcome {
  const status = api.constants.compileCacheStatus;
  try {
    const result = options === undefined ? api.enableCompileCache() : api.enableCompileCache(options);
    const directory = result.directory ?? null;
    if (result.status === status.ENABLED) return { source, status: "enabled", directory, versionDir };
    if (result.status === status.ALREADY_ENABLED) return { source, status: "already-enabled", directory, versionDir };
    if (result.status === status.DISABLED) return { source, status: "disabled", directory: null, versionDir };
    const detail = result.message ?? String(result.status);
    return { source, status: "failed", directory: null, versionDir, message: detail };
  } catch (error) {
    return { source, status: "failed", directory: null, versionDir, message: error instanceof Error ? error.message : String(error) };
  }
}

export function enableMainCompileCache(input: {
  readonly api: CompileCacheApi;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly root: string;
  readonly versionKey: string;
}): CompileCacheOutcome {
  const fromEnv = (input.env["NODE_COMPILE_CACHE"] ?? "") !== "";
  const source = fromEnv ? "env" : "app";
  const versionDir = fromEnv ? null : join(input.root, input.versionKey);
  // An AppImage runs from a new /tmp/.mount_* path at each launch: every launch would add a full set of entries.
  if (!fromEnv && (input.env[APPIMAGE_ENV] ?? "") !== "") {
    return { source, status: "skipped", directory: null, versionDir, message: APPIMAGE_ENV };
  }
  return enableAt(input.api, versionDir === null ? undefined : { directory: versionDir, portable: true }, source, versionDir);
}

/**
 * A packaging run (GOAT2_WARM_COMPILE_CACHE=prepare): the cache goes to <resources>/node-compile-cache (on macOS,
 * packaging runs this between Stage 1 pre-sign and Stage 3 final re-sign). Refused outside a packaged app, when a
 * notarization ticket (Contents/CodeResources) is stapled, and when the prepared folder already exists: the packager
 * removes it first, so an existing one means an installed app whose shipped entries users' caches link to.
 */
export function enablePreparingCompileCache(input: {
  readonly api: CompileCacheApi;
  readonly resourcesDir: string | null;
  readonly exists: (path: string) => boolean;
}): CompileCacheOutcome {
  const refuse = (message: string): CompileCacheOutcome => ({ source: "prepare", status: "failed", directory: null, versionDir: null, message });
  if (input.resourcesDir === null) return refuse(PREPARE_NEEDS_PACKAGED_APP);
  if (input.exists(join(dirname(input.resourcesDir), "CodeResources"))) return refuse(PREPARE_STAPLED_APP);
  if (input.exists(join(input.resourcesDir, COMPILE_CACHE_DIR_NAME))) return refuse(PREPARE_ALREADY_PREPARED);
  return enableAt(input.api, { directory: join(input.resourcesDir, COMPILE_CACHE_DIR_NAME), portable: true }, "prepare", null);
}

/** The manifest, or why it cannot be used. */
export function parsePreparedManifest(text: string): PreparedManifest | string {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return "manifest.json is not JSON";
  }
  if (typeof value !== "object" || value === null) return "manifest.json is not an object";
  const record = value as Record<string, unknown>;
  if (record["format"] !== 1) return "unknown manifest format";
  const versionKey = record["versionKey"];
  if (typeof versionKey !== "string" || !SAFE_KEY.test(versionKey)) return "bad versionKey";
  const runtime = record["runtime"];
  if (typeof runtime !== "object" || runtime === null) return "no runtime";
  const r = runtime as Record<string, unknown>;
  const text4 = [r["electron"], r["node"], r["platform"], r["arch"]];
  if (!text4.every((part) => typeof part === "string" && part !== "") || typeof r["v8Tag"] !== "number") return "bad runtime";
  const entries = record["entries"];
  if (!Array.isArray(entries) || entries.length === 0) return "no entries";
  const modules = new Set<string>();
  const files = new Set<string>();
  const parsed: PreparedEntry[] = [];
  for (const entry of entries as unknown[]) {
    if (typeof entry !== "object" || entry === null) return "bad entry";
    const { module, file } = entry as Record<string, unknown>;
    if (typeof module !== "string" || !PREPARED_MODULE.test(module)) return "bad entry module";
    if (typeof file !== "string" || !CACHE_FILE.test(file)) return "bad entry file";
    if (modules.has(module) || files.has(file)) return "duplicate entry";
    modules.add(module);
    files.add(file);
    parsed.push({ module, file });
  }
  return {
    format: 1,
    versionKey,
    runtime: { electron: r["electron"] as string, node: r["node"] as string, platform: r["platform"] as string, arch: r["arch"] as string, v8Tag: r["v8Tag"] as number },
    entries: parsed,
  };
}

function sameRuntime(a: PreparedRuntime, b: PreparedRuntime): boolean {
  return a.electron === b.electron && a.node === b.node && a.platform === b.platform && a.arch === b.arch && a.v8Tag === b.v8Tag;
}

function describeRuntime(r: PreparedRuntime): string {
  return "Electron " + r.electron + ", Node " + r.node + ", " + r.platform + "-" + r.arch + ", V8 tag " + r.v8Tag;
}

export interface SeedFs {
  /** Throws when the file is missing. */
  readFile(path: string): string;
  exists(path: string): boolean;
  /** True only for a regular file (not a link or folder). */
  isRegularFile(path: string): boolean;
  /** A link at path to target: a symbolic link, a hard link on Windows. */
  link(target: string, path: string): void;
  /** Copies source to a new path (fails when path exists). */
  copy(source: string, path: string): void;
}

export interface SeedOutcome {
  readonly linked: number;
  readonly copied: number;
  /** Entries the per-user cache already had. */
  readonly present: number;
  readonly failed: number;
  /** Why nothing was seeded. */
  readonly skipped?: string;
}

/**
 * Puts each prepared entry the per-user cache (activeDir, Node's runtime subfolder) lacks there: a link to the shipped
 * file, or a copy. Nothing when the manifest is missing, unreadable, or was made by another runtime or build.
 */
export function seedPreparedCompileCache(input: {
  readonly preparedDir: string;
  readonly activeDir: string;
  readonly distDir: string;
  readonly runtime: PreparedRuntime;
  readonly versionKey: string;
  readonly fs: SeedFs;
}): SeedOutcome {
  const none = (skipped: string): SeedOutcome => ({ linked: 0, copied: 0, present: 0, failed: 0, skipped });
  let text: string;
  try {
    text = input.fs.readFile(join(input.preparedDir, PREPARED_MANIFEST_FILE));
  } catch {
    return none("none shipped");
  }
  const manifest = parsePreparedManifest(text);
  if (typeof manifest === "string") return none(manifest);
  if (!sameRuntime(manifest.runtime, input.runtime)) return none("made for " + describeRuntime(manifest.runtime));
  if (manifest.versionKey !== input.versionKey) return none("made for " + manifest.versionKey);
  // Node keys an entry by a relative path only when it can make one; across drives (Windows) it keeps the absolute
  // name, so a seeded entry would never be read.
  if (!portableKeyReaches(input.activeDir, input.distDir)) return none(PREPARED_OTHER_VOLUME);
  let linked = 0;
  let copied = 0;
  let present = 0;
  let failed = 0;
  for (const entry of manifest.entries) {
    const chunk = join(input.distDir, entry.module.slice(PREPARED_DIST_PREFIX.length));
    const target = join(input.activeDir, compileCacheKey(input.activeDir, chunk));
    if (input.fs.exists(target)) {
      present += 1;
      continue;
    }
    const source = join(input.preparedDir, entry.file);
    // Only a plain shipped file is linked or copied: never a link or folder put at its name.
    if (!input.fs.isRegularFile(source)) {
      failed += 1;
      continue;
    }
    try {
      input.fs.link(source, target);
      linked += 1;
    } catch {
      try {
        input.fs.copy(source, target);
        copied += 1;
      } catch {
        failed += 1;
      }
    }
  }
  return { linked, copied, present, failed };
}

export interface PreparedFs {
  exists(path: string): Promise<boolean>;
  copyFile(source: string, destination: string): Promise<void>;
  writeFile(path: string, text: string): Promise<void>;
  removeTree(path: string): Promise<void>;
}

/**
 * After a prepare run loaded every chunk and flushed: copies each chunk's entry from Node's runtime subfolder
 * (activeDir) up into the prepared folder, removes the subfolder, then writes manifest.json (last, so a manifest means
 * a complete cache). Refuses when a chunk has no entry under the name compileCacheKey computes (Node's key format
 * changed) or the chunks were not loaded from <resources>/app.asar/dist.
 */
export async function finishPreparedCompileCache(input: {
  readonly activeDir: string;
  readonly resourcesDir: string;
  readonly distDir: string;
  readonly chunks: readonly string[];
  readonly runtime: PreparedRuntime;
  readonly versionKey: string;
  readonly fs: PreparedFs;
}): Promise<{ readonly ok: true; readonly entries: number } | { readonly ok: false; readonly reason: string }> {
  const preparedDir = join(input.resourcesDir, COMPILE_CACHE_DIR_NAME);
  // Node's runtime folder is removed below: only ever the one directly inside the prepared folder.
  if (dirname(resolve(input.activeDir)) !== resolve(preparedDir)) return { ok: false, reason: "the cache folder is not inside " + preparedDir };
  const distRelative = relative(input.resourcesDir, input.distDir).split(sep).join("/") + "/";
  if (distRelative !== PREPARED_DIST_PREFIX) return { ok: false, reason: "the chunks are not loaded from " + PREPARED_DIST_PREFIX };
  if (input.chunks.length === 0) return { ok: false, reason: "no chunk was loaded" };
  const entries: PreparedEntry[] = [];
  for (const name of [...input.chunks].sort()) {
    const file = compileCacheKey(input.activeDir, join(input.distDir, name));
    if (!(await input.fs.exists(join(input.activeDir, file)))) {
      return { ok: false, reason: "no cache entry " + file + " for " + name + ": Node's cache key is not the one this build computes" };
    }
    await input.fs.copyFile(join(input.activeDir, file), join(preparedDir, file));
    entries.push({ module: PREPARED_DIST_PREFIX + name, file });
  }
  await input.fs.removeTree(input.activeDir);
  const manifest: PreparedManifest = { format: 1, versionKey: input.versionKey, runtime: input.runtime, entries };
  await input.fs.writeFile(join(preparedDir, PREPARED_MANIFEST_FILE), JSON.stringify(manifest, null, 2) + "\n");
  return { ok: true, entries: entries.length };
}

export interface PruneFs {
  readdir(path: string, options: { readonly withFileTypes: true }): Promise<ReadonlyArray<{ readonly name: string; isDirectory(): boolean; isSymbolicLink(): boolean }>>;
  stat(path: string): Promise<{ readonly mtimeMs: number }>;
  rm(path: string, options: { readonly recursive: true; readonly force: true }): Promise<void>;
  utimes(path: string, atime: Date, mtime: Date): Promise<void>;
}

/**
 * Marks the current version folder as used now, then removes every other version folder under root whose last use is
 * more than maxAgeMs ago. Only plain folders with a version-key name are touched; links and files are left alone.
 */
export async function pruneStaleCompileCaches(input: {
  readonly root: string;
  readonly keep: string;
  readonly nowMs: number;
  readonly maxAgeMs?: number;
  readonly fs: PruneFs;
}): Promise<{ readonly removed: readonly string[] }> {
  const maxAgeMs = input.maxAgeMs ?? COMPILE_CACHE_MAX_AGE_MS;
  const now = new Date(input.nowMs);
  await input.fs.utimes(join(input.root, input.keep), now, now).catch(() => undefined);
  let entries: Awaited<ReturnType<PruneFs["readdir"]>>;
  try {
    entries = await input.fs.readdir(input.root, { withFileTypes: true });
  } catch {
    return { removed: [] };
  }
  const removed: string[] = [];
  for (const entry of [...entries].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
    if (entry.name === input.keep || !SAFE_KEY.test(entry.name) || entry.name === "." || entry.name === "..") continue;
    if (entry.isSymbolicLink() || !entry.isDirectory()) continue;
    const path = join(input.root, entry.name);
    const info = await input.fs.stat(path).catch(() => null);
    if (info === null || input.nowMs - info.mtimeMs <= maxAgeMs) continue;
    await input.fs.rm(path, { recursive: true, force: true });
    removed.push(entry.name);
  }
  return { removed };
}

export interface WarmClock {
  now(): number;
  setTimer(run: () => void, ms: number): unknown;
  clearTimer(handle: unknown): void;
}

export interface WarmOutcome {
  readonly ready: boolean;
  readonly timedOut: boolean;
  readonly loaded: readonly string[];
  readonly failed: readonly string[];
  readonly directory: string | null;
}

/**
 * Loads every lazy chunk next to the entry and flushes the cache; .ready is written only when every chunk loaded, the
 * flush went through and the cap did not pass first. An older .ready is removed first.
 */
export async function warmCompileCache(input: {
  readonly api: CompileCacheApi;
  readonly distDir: string;
  readonly entryFile: string;
  readonly bootFiles?: readonly string[];
  readonly listDir: (dir: string) => Promise<readonly string[]>;
  readonly importChunk: (path: string) => Promise<unknown>;
  readonly writeFile: (path: string, text: string) => Promise<void>;
  readonly removeFile: (path: string) => Promise<void>;
  readonly clock: WarmClock;
  readonly capMs: number;
}): Promise<WarmOutcome> {
  const directory = input.api.getCompileCacheDir() ?? null;
  if (directory === null) return { ready: false, timedOut: false, loaded: [], failed: [], directory };
  const readyFile = join(directory, COMPILE_CACHE_READY_FILE);
  // A marker from an earlier run must not vouch for this one.
  await input.removeFile(readyFile).catch(() => undefined);
  const startedAt = input.clock.now();
  const loaded: string[] = [];
  const failed: string[] = [];
  let capTimer: unknown = null;
  const capped = new Promise<"cap">((resolve) => {
    capTimer = input.clock.setTimer(() => resolve("cap"), input.capMs);
  });
  const work = (async (): Promise<"done"> => {
    const skip = new Set([input.entryFile, ...(input.bootFiles ?? [])]);
    const names = (await input.listDir(input.distDir)).filter((name) => name.endsWith(".js") && !skip.has(name));
    for (const name of [...names].sort()) {
      try {
        await input.importChunk(join(input.distDir, name));
        loaded.push(name);
      } catch {
        // A chunk that throws while it evaluates (one that needs the ready event) was still compiled and cached.
        failed.push(name);
      }
    }
    return "done";
  })();
  const finished = await Promise.race([work, capped]);
  input.clock.clearTimer(capTimer);
  let flushed = true;
  try {
    input.api.flushCompileCache();
  } catch {
    flushed = false;
  }
  if (finished === "cap") return { ready: false, timedOut: true, loaded: [...loaded], failed: [...failed], directory };
  // .ready vouches for a complete cache: every chunk loaded and the flush went through.
  if (!flushed || failed.length > 0) return { ready: false, timedOut: false, loaded, failed, directory };
  const marker = { loaded, durationMs: Math.round(input.clock.now() - startedAt) };
  try {
    await input.writeFile(readyFile, JSON.stringify(marker) + "\n");
  } catch {
    return { ready: false, timedOut: false, loaded, failed, directory };
  }
  return { ready: true, timedOut: false, loaded, failed, directory };
}

export interface MainCompileCache {
  readonly outcome: CompileCacheOutcome;
  /** What seeding from the prepared cache did (null: not tried). */
  readonly seed: SeedOutcome | null;
  /** One desktop.log line. */
  readonly summary: string;
  readonly warmMode: CompileCacheWarmMode | null;
  /** Prunes other versions' folders in the background (call after the first window painted). */
  prune(log: (line: string) => void): void;
  /** The warm run; resolves the process exit code (0 once .ready, or the prepared cache, is written). */
  warm(distDir: string, log: (line: string) => void): Promise<number>;
}

/** The compile cache of a run that will not boot (#5639: the data folder cannot be used): nothing is enabled or written. */
export function skippedMainCompileCache(message: string): MainCompileCache {
  const outcome: CompileCacheOutcome = { source: "app", status: "skipped", directory: null, versionDir: null, message };
  return {
    outcome,
    seed: null,
    summary: "compile cache: skipped: " + message,
    warmMode: null,
    prune() {},
    async warm() {
      return 1;
    },
  };
}

const realFs: PruneFs = {
  readdir: (path) => readdir(path, { withFileTypes: true }),
  stat: (path) => stat(path),
  rm: (path, options) => rm(path, options),
  utimes: (path, atime, mtime) => utimes(path, atime, mtime),
};

/** The real file system for seedPreparedCompileCache. */
export const nodeSeedFs = (platform: NodeJS.Platform): SeedFs => ({
  readFile: (path) => readFileSync(path, "utf8"),
  exists: (path) => existsSync(path),
  isRegularFile: (path) => lstatSync(path, { throwIfNoEntry: false })?.isFile() === true,
  // A hard link needs no symlink privilege on Windows; elsewhere a symbolic link also crosses volumes.
  link: (target, path) => (platform === "win32" ? linkSync(target, path) : symlinkSync(target, path)),
  copy: (source, path) => copyFileSync(source, path, fsConstants.COPYFILE_EXCL),
});

/** The real file system for finishPreparedCompileCache. */
export const nodePreparedFs: PreparedFs = {
  exists: (path) => stat(path).then(() => true, () => false),
  copyFile: async (source, destination) => {
    await copyFile(source, destination);
    // Node creates its entries 0600; shipped app resources must be readable by every account (0644).
    await chmod(destination, 0o644);
  },
  writeFile: async (path, text) => {
    await writeFile(path, text);
    // The manifest goes last, into the prepared folder: neither may follow a strict packager umask.
    await chmod(path, 0o644);
    await chmod(dirname(path), 0o755);
  },
  removeTree: (path) => rm(path, { recursive: true, force: true }),
};

function seedSummary(seed: SeedOutcome | null): string {
  if (seed === null) return "";
  if (seed.skipped !== undefined) return "; prepared: none (" + seed.skipped + ")";
  return "; prepared: " + seed.linked + " linked, " + seed.copied + " copied, " + seed.present + " present" + (seed.failed > 0 ? ", " + seed.failed + " failed" : "");
}

/** main.ts's one call: enables the cache, seeds it from a prepared cache, and hands back pruning and the warm run. */
export function startMainCompileCache(input: {
  readonly platform: NodeJS.Platform;
  readonly homeDir: string;
  readonly bundleId: string;
  readonly userDataDir: string;
  readonly version: string;
  readonly commit: string;
  readonly env: Readonly<Record<string, string | undefined>>;
  /** process.resourcesPath of a packaged app, else null. */
  readonly resourcesDir: string | null;
  /** The folder main.js and its chunks load from. */
  readonly distDir: string;
  /** Why this run turns the cache off (#5639: a data folder GOAT cannot use); nothing is enabled or written then. */
  readonly skip?: string | null;
}): MainCompileCache {
  if (input.skip) return skippedMainCompileCache(input.skip);
  const root = compileCacheRoot(input);
  const versionKey = compileCacheVersionKey(input.version, input.commit);
  const warmMode = compileCacheWarmMode(input.env);
  // Canonicalize resourcesDir in prepare mode (as GOAT 1 server-compile-cache.ts): on macOS /var -> /private/var
  // would otherwise disagree with the realpath Electron gives distDir (HERE) and Node gives getCompileCacheDir().
  let prepareResourcesDir = input.resourcesDir;
  if (warmMode === "prepare" && prepareResourcesDir !== null) {
    try {
      prepareResourcesDir = realpathSync(prepareResourcesDir);
    } catch {
      // Leave unresolved so enablePreparingCompileCache or finishPreparedCompileCache reports the path error cleanly.
    }
  }
  const outcome =
    warmMode === "prepare"
      ? enablePreparingCompileCache({ api: nodeModule, resourcesDir: prepareResourcesDir, exists: existsSync })
      : enableMainCompileCache({ api: nodeModule, env: input.env, root, versionKey });
  const activeDir = nodeModule.getCompileCacheDir();
  const seed =
    outcome.source === "app" && outcome.status === "enabled" && input.resourcesDir !== null && activeDir !== undefined
      ? seedPreparedCompileCache({
          preparedDir: join(input.resourcesDir, COMPILE_CACHE_DIR_NAME),
          activeDir,
          distDir: input.distDir,
          runtime: currentPreparedRuntime(),
          versionKey,
          fs: nodeSeedFs(input.platform),
        })
      : null;
  const summary =
    "compile cache: " + outcome.status + (outcome.source === "env" ? " (NODE_COMPILE_CACHE)" : outcome.source === "prepare" ? " (prepare)" : "") +
    (outcome.directory === null ? "" : " at " + outcome.directory) + (outcome.message === undefined ? "" : ": " + outcome.message) + seedSummary(seed);
  return {
    outcome,
    seed,
    summary,
    warmMode,
    prune(log) {
      if (outcome.versionDir === null || outcome.directory === null) return;
      void pruneStaleCompileCaches({ root, keep: versionKey, nowMs: Date.now(), fs: realFs }).then(
        ({ removed }) => {
          if (removed.length > 0) log("compile cache: removed " + removed.length + " old version folder(s): " + removed.join(", "));
        },
        (error: unknown) => log("compile cache: prune failed: " + String(error)),
      );
    },
    async warm(distDir, log) {
      const bootText = await readFile(join(distDir, BOOT_CHUNKS_FILE), "utf8").catch(() => null);
      const bootFiles = bootText === null ? [] : parseBootChunks(bootText);
      if (bootFiles === null) {
        log("compile cache not prepared: invalid " + BOOT_CHUNKS_FILE);
        return 1;
      }
      const result = await warmCompileCache({
        api: nodeModule,
        distDir,
        entryFile: "main.js",
        bootFiles,
        listDir: (dir) => readdir(dir),
        importChunk: (path) => import(pathToFileURL(path).href),
        writeFile: (path, text) => writeFile(path, text),
        removeFile: (path) => rm(path, { force: true }),
        clock: {
          now: () => performance.now(),
          setTimer: (run, ms) => setTimeout(run, ms),
          clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
        },
        capMs: COMPILE_CACHE_WARM_CAP_MS,
      });
      log(
        "compile cache warm: " + (result.ready ? "ready" : result.timedOut ? "stopped at the cap" : "not ready") +
          ", " + result.loaded.length + " chunk(s) loaded" + (result.failed.length > 0 ? ", failed: " + result.failed.join(", ") : ""),
      );
      if (!result.ready) return 1;
      if (warmMode !== "prepare") return 0;
      if (prepareResourcesDir === null || result.directory === null) return 1;
      const prepared = await finishPreparedCompileCache({
        activeDir: result.directory,
        resourcesDir: prepareResourcesDir,
        distDir,
        chunks: result.loaded,
        runtime: currentPreparedRuntime(),
        versionKey,
        fs: nodePreparedFs,
      }).catch((error: unknown) => ({ ok: false as const, reason: error instanceof Error ? error.message : String(error) }));
      log(prepared.ok ? "compile cache prepared: " + prepared.entries + " entries" : "compile cache not prepared: " + prepared.reason);
      return prepared.ok ? 0 : 1;
    },
  };
}
