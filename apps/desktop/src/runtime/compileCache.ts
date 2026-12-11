// Perf-R1: Node's module compile cache for the Electron main process (docs/design/devlog/2026-12-11-perf-r1-desktop-reclaim-compile-cache.md).
//
// main.ts enables it right after the app's paths are set and before it starts import("./mainSubsystems.ts"), so V8's
// code cache for every lazily loaded main-process chunk (the subsystems, request-time modules) is written once and
// reused by later launches instead of compiling those chunks again. The boot chunk itself (dist/main.js) is already
// compiled when main.ts runs; NODE_COMPILE_CACHE set at launch covers it too.
//
// - Where: ~/Library/Caches/<bundleId>/node-compile-cache/<version> on macOS (a cache the OS may purge), and
//   <userData>/node-compile-cache/<version> elsewhere. Node adds its own subfolder per Node version, arch and V8 flags.
// - NODE_COMPILE_CACHE already set: the person's folder wins; the app calls enableCompileCache() without a folder.
// - After the first window painted, folders of other versions unused for 7 days are removed (asynchronously).
// - GOAT2_WARM_COMPILE_CACHE=1 (packaging hooks): load every lazy chunk in dist, flush the cache, write .ready into
//   the cache folder and exit; capped at 60 s. No window, tray or host starts.
import * as nodeModule from "node:module";
import { readdir, rm, stat, utimes, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

export const COMPILE_CACHE_DIR_NAME = "node-compile-cache";
export const COMPILE_CACHE_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000;
export const COMPILE_CACHE_WARM_CAP_MS = 60_000;
export const COMPILE_CACHE_READY_FILE = ".ready";

/** The part of node:module this uses (Node 22.8+). */
export interface CompileCacheApi {
  enableCompileCache(directory?: string): { readonly status: number; readonly message?: string; readonly directory?: string };
  flushCompileCache(): void;
  getCompileCacheDir(): string | undefined;
  readonly constants: {
    readonly compileCacheStatus: { readonly FAILED: number; readonly ENABLED: number; readonly ALREADY_ENABLED: number; readonly DISABLED: number };
  };
}

export interface CompileCacheOutcome {
  /** app: the app chose the version folder; env: NODE_COMPILE_CACHE chose it. */
  readonly source: "app" | "env";
  /** skipped: an AppImage, whose mount path (part of every cache key) changes at each launch. */
  readonly status: "enabled" | "already-enabled" | "disabled" | "skipped" | "failed";
  /** The folder Node writes to (with its own runtime subfolder), when the cache is on. */
  readonly directory: string | null;
  /** <root>/<version>, the folder pruning keeps; null when NODE_COMPILE_CACHE chose the folder. */
  readonly versionDir: string | null;
  readonly message?: string;
}

const SAFE_KEY = /^[A-Za-z0-9._-]+$/u;
/** Set by the AppImage runtime to the image's path. */
const APPIMAGE_ENV = "APPIMAGE";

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

export function compileCacheWarmRequested(env: Readonly<Record<string, string | undefined>>): boolean {
  return env["GOAT2_WARM_COMPILE_CACHE"] === "1";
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
  const status = input.api.constants.compileCacheStatus;
  // An AppImage runs from a new /tmp/.mount_* path at each launch: every launch would add a full set of entries.
  if (!fromEnv && (input.env[APPIMAGE_ENV] ?? "") !== "") {
    return { source, status: "skipped", directory: null, versionDir, message: APPIMAGE_ENV };
  }
  try {
    const result = versionDir === null ? input.api.enableCompileCache() : input.api.enableCompileCache(versionDir);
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
    const names = (await input.listDir(input.distDir)).filter((name) => name.endsWith(".js") && name !== input.entryFile);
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
  /** One desktop.log line. */
  readonly summary: string;
  readonly warmRequested: boolean;
  /** Prunes other versions' folders in the background (call after the first window painted). */
  prune(log: (line: string) => void): void;
  /** The warm run; resolves the process exit code (0 once .ready is written). */
  warm(distDir: string, log: (line: string) => void): Promise<number>;
}

const realFs: PruneFs = {
  readdir: (path) => readdir(path, { withFileTypes: true }),
  stat: (path) => stat(path),
  rm: (path, options) => rm(path, options),
  utimes: (path, atime, mtime) => utimes(path, atime, mtime),
};

/** main.ts's one call: enables the cache and hands back pruning and the warm run. */
export function startMainCompileCache(input: {
  readonly platform: NodeJS.Platform;
  readonly homeDir: string;
  readonly bundleId: string;
  readonly userDataDir: string;
  readonly version: string;
  readonly commit: string;
  readonly env: Readonly<Record<string, string | undefined>>;
}): MainCompileCache {
  const root = compileCacheRoot(input);
  const versionKey = compileCacheVersionKey(input.version, input.commit);
  const outcome = enableMainCompileCache({ api: nodeModule, env: input.env, root, versionKey });
  const summary =
    "compile cache: " + outcome.status + (outcome.source === "env" ? " (NODE_COMPILE_CACHE)" : "") +
    (outcome.directory === null ? "" : " at " + outcome.directory) + (outcome.message === undefined ? "" : ": " + outcome.message);
  return {
    outcome,
    summary,
    warmRequested: compileCacheWarmRequested(input.env),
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
      const result = await warmCompileCache({
        api: nodeModule,
        distDir,
        entryFile: "main.js",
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
      return result.ready ? 0 : 1;
    },
  };
}
