// Boot-time V8 module compile cache setup for the Electron main process.
// Cold prune and warm/prepare routines live in compileCache.ts and load lazily on demand.
import * as nodeModule from "node:module";
import { constants as fsConstants, copyFileSync, existsSync, linkSync, lstatSync, readFileSync, realpathSync, symlinkSync } from "node:fs";
import * as nodePath from "node:path";
import { dirname, join, relative } from "node:path";
import { cachedDataVersionTag } from "node:v8";
import { crc32 } from "node:zlib";

export const COMPILE_CACHE_DIR_NAME = "node-compile-cache";
export const PREPARED_MANIFEST_FILE = "manifest.json";
export const PREPARED_DIST_PREFIX = "app.asar/dist/";
const PREPARED_MODULE = /^app\.asar\/dist\/[^/\\]+\.js$/u;
const CACHE_FILE = /^[0-9a-f]{8}$/u;
// Node CachedCodeType::kESM = 1 (src/compile_cache.h).
const ESM_CACHE_TYPE = 1;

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
  readonly source: "app" | "env" | "prepare";
  readonly status: "enabled" | "already-enabled" | "disabled" | "skipped" | "failed";
  readonly directory: string | null;
  readonly versionDir: string | null;
  readonly message?: string;
}

export type CompileCacheWarmMode = "user" | "prepare";

export interface PreparedRuntime {
  readonly electron: string;
  readonly node: string;
  readonly platform: string;
  readonly arch: string;
  readonly v8Tag: number;
}

export interface PreparedEntry {
  readonly module: string;
  readonly file: string;
}

export interface PreparedManifest {
  readonly format: 1;
  readonly versionKey: string;
  readonly runtime: PreparedRuntime;
  readonly entries: readonly PreparedEntry[];
}

export const SAFE_COMPILE_CACHE_KEY = /^[A-Za-z0-9._-]+$/u;
const APPIMAGE_ENV = "APPIMAGE";
const PREPARE_NEEDS_PACKAGED_APP = "a prepare run needs a packaged app";
const PREPARE_ALREADY_PREPARED = "the app already has a prepared cache (packaging removes it first)";
const PREPARE_STAPLED_APP = "the app carries a notarization ticket (cannot prepare an already-shipped bundle)";
export const PREPARED_OTHER_VOLUME = "the cache and the app are on different drives";

export function compileCacheRoot(input: { readonly platform: NodeJS.Platform; readonly homeDir: string; readonly bundleId: string; readonly userDataDir: string }): string {
  return input.platform === "darwin"
    ? join(input.homeDir, "Library", "Caches", input.bundleId, COMPILE_CACHE_DIR_NAME)
    : join(input.userDataDir, COMPILE_CACHE_DIR_NAME);
}

export function compileCacheVersionKey(version: string, commit: string): string {
  const raw = commit !== "" && commit !== "unknown" ? version + "-" + commit : version;
  const key = raw.replace(/[^A-Za-z0-9._-]+/gu, "_").slice(0, 80);
  return key === "" || key === "." || key === ".." ? "unversioned" : key;
}

export function compileCacheWarmMode(env: Readonly<Record<string, string | undefined>>): CompileCacheWarmMode | null {
  const value = env["GOAT2_WARM_COMPILE_CACHE"];
  return value === "1" ? "user" : value === "prepare" ? "prepare" : null;
}

export function currentPreparedRuntime(): PreparedRuntime {
  return {
    electron: process.versions.electron ?? "",
    node: process.version,
    platform: process.platform,
    arch: process.arch,
    v8Tag: cachedDataVersionTag(),
  };
}

// Node 24 portable cache key: CRC32(ESM_CACHE_TYPE) chained with relative path from activeDir.
export function compileCacheKey(activeDir: string, filename: string): string {
  return crc32(relative(activeDir, filename), crc32(Uint8Array.of(ESM_CACHE_TYPE))).toString(16).padStart(8, "0");
}

// Windows cross-drive paths have no relative path; Node falls back to absolute keys.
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

// Refuses prepare outside a packaged app, on stapled notarized bundles, or if a prepared cache already exists.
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
  if (typeof versionKey !== "string" || !SAFE_COMPILE_CACHE_KEY.test(versionKey)) return "bad versionKey";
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
  readFile(path: string): string;
  exists(path: string): boolean;
  isRegularFile(path: string): boolean;
  link(target: string, path: string): void;
  copy(source: string, path: string): void;
}

export interface SeedOutcome {
  readonly linked: number;
  readonly copied: number;
  readonly present: number;
  readonly failed: number;
  readonly skipped?: string;
}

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
  // Across drives on Windows Node keys by absolute path, so seeded portable entries would never match.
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

export interface MainCompileCache {
  readonly outcome: CompileCacheOutcome;
  readonly seed: SeedOutcome | null;
  readonly summary: string;
  readonly warmMode: CompileCacheWarmMode | null;
  prune(log: (line: string) => void): void;
  warm(distDir: string, log: (line: string) => void): Promise<number>;
}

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

export const nodeSeedFs = (platform: NodeJS.Platform): SeedFs => ({
  readFile: (path) => readFileSync(path, "utf8"),
  exists: (path) => existsSync(path),
  isRegularFile: (path) => lstatSync(path, { throwIfNoEntry: false })?.isFile() === true,
  // A hard link needs no symlink privilege on Windows; elsewhere a symbolic link also crosses volumes.
  link: (target, path) => (platform === "win32" ? linkSync(target, path) : symlinkSync(target, path)),
  copy: (source, path) => copyFileSync(source, path, fsConstants.COPYFILE_EXCL),
});

function seedSummary(seed: SeedOutcome | null): string {
  if (seed === null) return "";
  if (seed.skipped !== undefined) return "; prepared: none (" + seed.skipped + ")";
  return "; prepared: " + seed.linked + " linked, " + seed.copied + " copied, " + seed.present + " present" + (seed.failed > 0 ? ", " + seed.failed + " failed" : "");
}

export function startMainCompileCache(input: {
  readonly platform: NodeJS.Platform;
  readonly homeDir: string;
  readonly bundleId: string;
  readonly userDataDir: string;
  readonly version: string;
  readonly commit: string;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly resourcesDir: string | null;
  readonly distDir: string;
  readonly skip?: string | null;
}): MainCompileCache {
  if (input.skip) return skippedMainCompileCache(input.skip);
  const root = compileCacheRoot(input);
  const versionKey = compileCacheVersionKey(input.version, input.commit);
  const warmMode = compileCacheWarmMode(input.env);
  // Canonicalize resourcesDir on macOS (/var -> /private/var) to match realpath distDir and getCompileCacheDir().
  let prepareResourcesDir = input.resourcesDir;
  if (warmMode === "prepare" && prepareResourcesDir !== null) {
    try {
      prepareResourcesDir = realpathSync(prepareResourcesDir);
    } catch {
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
      void import("./compileCache.ts").then(
        (m) => m.pruneMainCompileCache({ root, keep: versionKey, log }),
        (error: unknown) => log("compile cache: prune failed: " + String(error)),
      );
    },
    async warm(distDir, log) {
      const { warmMainCompileCache } = await import("./compileCache.ts");
      return warmMainCompileCache({ distDir, log, warmMode, prepareResourcesDir, versionKey });
    },
  };
}
