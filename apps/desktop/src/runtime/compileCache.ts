// V8 module compile cache maintenance: deferred pruning and warm/prepare runs.
// Boot-time setup lives in compileCacheBoot.ts so these cold paths stay out of dist/main.js.
import * as nodeModule from "node:module";
import { chmod, copyFile, readdir, readFile, rm, stat, utimes, writeFile } from "node:fs/promises";
import { dirname, join, relative, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";
import {
  COMPILE_CACHE_DIR_NAME,
  PREPARED_DIST_PREFIX,
  PREPARED_MANIFEST_FILE,
  SAFE_COMPILE_CACHE_KEY,
  compileCacheKey,
  currentPreparedRuntime,
  type CompileCacheApi,
  type CompileCacheWarmMode,
  type PreparedEntry,
  type PreparedManifest,
  type PreparedRuntime,
} from "./compileCacheBoot.ts";

export {
  COMPILE_CACHE_DIR_NAME,
  PREPARED_DIST_PREFIX,
  PREPARED_MANIFEST_FILE,
  PREPARED_OTHER_VOLUME,
  compileCacheKey,
  compileCacheRoot,
  compileCacheVersionKey,
  compileCacheWarmMode,
  currentPreparedRuntime,
  enableMainCompileCache,
  enablePreparingCompileCache,
  nodeSeedFs,
  parsePreparedManifest,
  portableKeyReaches,
  seedPreparedCompileCache,
  skippedMainCompileCache,
  startMainCompileCache,
  type CompileCacheApi,
  type CompileCacheOutcome,
  type CompileCacheWarmMode,
  type MainCompileCache,
  type PreparedEntry,
  type PreparedManifest,
  type PreparedRuntime,
  type SeedFs,
  type SeedOutcome,
} from "./compileCacheBoot.ts";

export const COMPILE_CACHE_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;
export const COMPILE_CACHE_WARM_CAP_MS = 60_000;
export const BOOT_CHUNKS_FILE = "boot-chunks.json";
export const COMPILE_CACHE_READY_FILE = ".ready";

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

export interface PreparedFs {
  exists(path: string): Promise<boolean>;
  copyFile(source: string, destination: string): Promise<void>;
  writeFile(path: string, text: string): Promise<void>;
  removeTree(path: string): Promise<void>;
}

// Writes manifest.json last so its presence implies a complete prepared cache.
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
    if (entry.name === input.keep || !SAFE_COMPILE_CACHE_KEY.test(entry.name) || entry.name === "." || entry.name === "..") continue;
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
  if (!flushed || failed.length > 0) return { ready: false, timedOut: false, loaded, failed, directory };
  const marker = { loaded, durationMs: Math.round(input.clock.now() - startedAt) };
  try {
    await input.writeFile(readyFile, JSON.stringify(marker) + "\n");
  } catch {
    return { ready: false, timedOut: false, loaded, failed, directory };
  }
  return { ready: true, timedOut: false, loaded, failed, directory };
}

const realFs: PruneFs = {
  readdir: (path) => readdir(path, { withFileTypes: true }),
  stat: (path) => stat(path),
  rm: (path, options) => rm(path, options),
  utimes: (path, atime, mtime) => utimes(path, atime, mtime),
};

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

export function pruneMainCompileCache(input: {
  readonly root: string;
  readonly keep: string;
  readonly log: (line: string) => void;
}): void {
  void pruneStaleCompileCaches({ root: input.root, keep: input.keep, nowMs: Date.now(), fs: realFs }).then(
    ({ removed }) => {
      if (removed.length > 0) input.log("compile cache: removed " + removed.length + " old version folder(s): " + removed.join(", "));
    },
    (error: unknown) => input.log("compile cache: prune failed: " + String(error)),
  );
}

export async function warmMainCompileCache(input: {
  readonly distDir: string;
  readonly log: (line: string) => void;
  readonly warmMode: CompileCacheWarmMode | null;
  readonly prepareResourcesDir: string | null;
  readonly versionKey: string;
}): Promise<number> {
  const bootText = await readFile(join(input.distDir, BOOT_CHUNKS_FILE), "utf8").catch(() => null);
  const bootFiles = bootText === null ? [] : parseBootChunks(bootText);
  if (bootFiles === null) {
    input.log("compile cache not prepared: invalid " + BOOT_CHUNKS_FILE);
    return 1;
  }
  const result = await warmCompileCache({
    api: nodeModule,
    distDir: input.distDir,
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
  input.log(
    "compile cache warm: " + (result.ready ? "ready" : result.timedOut ? "stopped at the cap" : "not ready") +
      ", " + result.loaded.length + " chunk(s) loaded" + (result.failed.length > 0 ? ", failed: " + result.failed.join(", ") : ""),
  );
  if (!result.ready) return 1;
  if (input.warmMode !== "prepare") return 0;
  if (input.prepareResourcesDir === null || result.directory === null) return 1;
  const prepared = await finishPreparedCompileCache({
    activeDir: result.directory,
    resourcesDir: input.prepareResourcesDir,
    distDir: input.distDir,
    chunks: result.loaded,
    runtime: currentPreparedRuntime(),
    versionKey: input.versionKey,
    fs: nodePreparedFs,
  }).catch((error: unknown) => ({ ok: false as const, reason: error instanceof Error ? error.message : String(error) }));
  input.log(prepared.ok ? "compile cache prepared: " + prepared.entries + " entries" : "compile cache not prepared: " + prepared.reason);
  return prepared.ok ? 0 : 1;
}
