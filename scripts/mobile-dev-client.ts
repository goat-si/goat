#!/usr/bin/env node
// Fast mobile dev loop (PRD Part 12 section 6): keep one Debug dev client per native fingerprint so .tsx edits reach
// the Simulator or emulator through Metro Fast Refresh in under a second instead of a Release Hermes rebuild.
//
//   node scripts/mobile-dev-client.ts --platform ios                 --check (default): one JSON line, read-only
//   node scripts/mobile-dev-client.ts --platform ios --ensure        bind Pen / build / install only on a miss, start Metro
//   node scripts/mobile-dev-client.ts --platform ios --ensure --dry-run   the steps --ensure would take; runs none
//   node scripts/mobile-dev-client.ts --platform ios --stop          stop the Metro this tool started (and its adb reverse)
//
// Options:
//   --platform ios|android        required
//   --check | --ensure | --stop   mode (default --check)
//   --dry-run                     with --ensure: probe and plan only
//   --device <name> | --udid <id> iOS Simulator (default "GOAT Dev iPhone")
//   --serial <id>                 Android device (default: the only one adb lists)
//   --port <n>                    Metro port (default 8081)
//   --route catalog|<path>        screen for the paired harness to open (catalog = dev/components, Debug builds only)
//   --keep-device                 passed to the paired harness so it leaves the simulator booted
//
// The native fingerprint is Expo's own (@expo/fingerprint with apps/mobile/fingerprint.config.js: every resolved
// autolinked module, config plugins, the evaluated app config, local modules including the bound GoatPen.xcframework),
// computed in the same scrubbed APP_VARIANT=development environment the build uses. Android adds the Pen Go sources
// (its AAR is generated during the lidge build). Builds are cached under ~/.cache/goat2/mobile-dev-client/ and only this
// tool writes entries: iOS from its own xcodebuild, Android only on lidge from scripts/android-build.sh. What is
// installed on a device is read back from the device every time, and Metro counts as ours only when its dev manifest
// names this checkout.
//
// This tool never sends UI input or opens URLs on a device and never shuts a device down. Device runs pair to an
// isolated GOAT Dev host through scripts/mobile-paired-e2e.ts (printed as pairedHarness) and are driven with GOAT Phone
// Use; at the end of a task still run "xcrun simctl shutdown all" / quit the emulator (AGENTS.md section 8). Tier 1 is
// for iterating: PR evidence stays the Tier 4 Release Hermes build (.agents/skills/test-goat-mobile/SKILL.md).
import * as cp from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

// Relative paths: the Node-only CI step runs this with bare Node and no node_modules.
import { MOBILE_APP_IDENTITY } from "../packages/goat2-client/src/shared/mobileAppIdentity.ts";
import { SIMULATOR_SIGNING_SETTINGS } from "./mobile-testflight.ts";

export const STATUS_SCHEMA = "goat.mobile-dev-client.v1";
export const FINGERPRINT_SCHEMA = "goat.mobile-dev-client.fingerprint.v1";
export const CACHE_SCHEMA = "goat.mobile-dev-client.cache.v1";
export const PEN_MARKER_SCHEMA = "goat.mobile-dev-client.pen.v1";
export const PREBUILD_MARKER_SCHEMA = "goat.mobile-dev-client.prebuild.v1";
const STATE_SCHEMA = "goat.mobile-dev-client.state.v1";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const DEV = MOBILE_APP_IDENTITY.development;
export const DEFAULT_PORT = 8081;
export const DEFAULT_DEVICE = "GOAT Dev iPhone";
export const ANDROID_AVD = "goat-dev";
export const KEEP_CACHE_ENTRIES = 3;
const VARIANT = "development";
const PEN_VENDOR = "apps/mobile/modules/goat-pen/ios/Vendor";
const PEN_BIND_SCRIPT = "apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh";
/** What the Pen bind compiles: the pen module (replace ../pen) and the gomobile wrapper module, embeds included. */
export const PEN_SOURCE_PATHS = ["pen", "apps/mobile/modules/goat-pen/go", PEN_BIND_SCRIPT] as const;
/** The AAR the lidge build generates from the Pen sources; hashed through penSourceHash instead, so lidge and a Mac agree. */
export const ANDROID_GENERATED_IGNORES = ["modules/goat-pen/android/libs/**/*", "modules/goat-pen/android/.gomobile-tmp/**/*"];
const HOST_ENV_PREFIXES = ["GOAT2_", "GOAT_", "T3CODE_", "T3_ACP_MCP_"];
const HOST_ENV_KEYS = ["ELECTRON_RUN_AS_NODE"];

export type Platform = "ios" | "android";
export type Mode = "check" | "ensure" | "stop";

export interface Options {
  readonly platform: Platform;
  readonly mode: Mode;
  readonly dryRun: boolean;
  readonly device: string;
  readonly udid: string | undefined;
  readonly serial: string | undefined;
  readonly port: number;
  readonly route: string | undefined;
  readonly keepDevice: boolean;
  readonly home: string;
}

export function parseArgs(argv: ReadonlyArray<string>, home: string = os.homedir()): Options {
  let platform: Platform | undefined;
  const modes: Mode[] = [];
  let dryRun = false;
  let device = DEFAULT_DEVICE;
  let udid: string | undefined;
  let serial: string | undefined;
  let port = DEFAULT_PORT;
  let route: string | undefined;
  let keepDevice = false;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const value = () => {
      const next = argv[++i];
      if (next === undefined || next.startsWith("--")) throw new Error(arg + " needs a value");
      return next;
    };
    switch (arg) {
      case "--platform": {
        const p = value();
        if (p !== "ios" && p !== "android") throw new Error("--platform must be ios or android");
        platform = p;
        break;
      }
      case "--check": modes.push("check"); break;
      case "--ensure": modes.push("ensure"); break;
      case "--stop": modes.push("stop"); break;
      case "--dry-run": dryRun = true; break;
      case "--device": device = value(); break;
      case "--udid": udid = value(); break;
      case "--serial": serial = value(); break;
      case "--port": {
        port = Number(value());
        if (!Number.isInteger(port) || port < 1024 || port > 65535) throw new Error("--port needs a port number from 1024 to 65535");
        break;
      }
      case "--route": route = validateRoute(value()); break;
      case "--keep-device": keepDevice = true; break;
      default: throw new Error("unknown option " + arg);
    }
  }
  if (platform === undefined) throw new Error("--platform ios|android is required");
  if (modes.length > 1) throw new Error("pick one of --check, --ensure, --stop");
  const mode = modes[0] ?? "check";
  if (dryRun && mode !== "ensure") throw new Error("--dry-run goes with --ensure");
  return { platform, mode, dryRun, device, udid, serial, port, route, keepDevice, home };
}

/** An app path for the paired harness (apps/mobile/src/Stack.tsx linking): letters, digits, - and _ segments only. */
export function validateRoute(route: string): string {
  if (route === "catalog") return "dev/components";
  const trimmed = route.replace(/^\/+/, "");
  if (trimmed.length === 0 || trimmed.length > 128 || !/^[A-Za-z0-9_-]+(?:\/[A-Za-z0-9_-]+)*$/.test(trimmed)) {
    throw new Error("--route must be catalog or an app path like settings/about (letters, digits, -, _ and /)");
  }
  return trimmed;
}

export const routeLink = (route: string) => DEV.scheme + "://" + route;

/** argv as one line a POSIX shell reads back as the same argv. */
export const shellJoin = (argv: ReadonlyArray<string>) =>
  argv.map((a) => (/^[A-Za-z0-9_./:=@%+-]+$/.test(a) ? a : "'" + a.replaceAll("'", "'\\''") + "'")).join(" ");
export const devClientUrl = (port: number) =>
  DEV.scheme + "://expo-development-client/?url=" + encodeURIComponent("http://localhost:" + port);

/** The paired harness run that pairs the device to an isolated GOAT Dev host and opens the route (AGENTS.md section 8). */
export function pairedHarnessCommand(opts: Pick<Options, "platform" | "device" | "udid" | "serial" | "route" | "keepDevice">): string[] {
  const argv = ["node", "scripts/mobile-paired-e2e.ts", "--platform", opts.platform];
  if (opts.platform === "ios") argv.push(...(opts.udid ? ["--udid", opts.udid] : ["--device", opts.device]));
  if (opts.platform === "android" && opts.serial) argv.push("--serial", opts.serial);
  if (opts.route) argv.push("--route", opts.route);
  if (opts.keepDevice) argv.push("--keep-device");
  return argv;
}

/** A child never inherits the parent GOAT host's identity (AGENTS.md self-hosting isolation). */
export function scrubEnv(parent: NodeJS.ProcessEnv): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(parent)) {
    if (value === undefined) continue;
    if (HOST_ENV_KEYS.includes(key) || HOST_ENV_PREFIXES.some((p) => key.startsWith(p))) continue;
    out[key] = value;
  }
  return out;
}

/** The one environment for the fingerprint, prebuild, xcodebuild and Metro: Xcode build phases read app.config.ts again. */
export function buildEnv(parent: NodeJS.ProcessEnv): Record<string, string> {
  return { ...scrubEnv(parent), APP_VARIANT: VARIANT, EXPO_NO_GIT_STATUS: "1" };
}

export function assertCacheRoot(dir: string, home: string): string {
  const resolved = path.resolve(dir);
  const allowed = path.join(home, ".cache", "goat2") + path.sep;
  if (!resolved.startsWith(allowed)) throw new Error("refusing cache folder outside ~/.cache/goat2: " + resolved);
  return resolved;
}

export const worktreeKey = (repo: string) => sha256(path.resolve(repo)).slice(0, 12);

export function cachePaths(home: string, platform: Platform, fingerprint: string, repo: string = REPO) {
  const root = assertCacheRoot(path.join(home, ".cache", "goat2", "mobile-dev-client"), home);
  const dir = path.join(root, platform + "-" + fingerprint.slice(0, 16));
  const key = worktreeKey(repo);
  return {
    root,
    dir,
    artifact: path.join(dir, platform === "ios" ? DEV.xcodeName + ".app" : "app-debug.apk"),
    meta: path.join(dir, "meta.json"),
    state: path.join(root, "state-" + key + ".json"),
    lock: path.join(root, ".lock"),
    metroLog: path.join(root, "metro-" + key + ".log"),
    emulatorLog: path.join(root, "emulator.log"),
    derivedData: assertCacheRoot(path.join(home, ".cache", "goat2", "derived", "mobile-dev-client-" + key), home),
  };
}

// ---------------------------------------------------------------------------------------------------------------
// Hashing

export function sha256(data: string | Buffer): string {
  return crypto.createHash("sha256").update(data).digest("hex");
}

/** Content hash of a file tree: sorted relative paths, file bytes, symlink targets. null when the path is missing. */
export function treeHash(root: string): string | null {
  if (!fs.existsSync(root)) return null;
  const lines: string[] = [];
  const walk = (dir: string, rel: string) => {
    for (const name of fs.readdirSync(dir).sort()) {
      const abs = path.join(dir, name);
      const r = rel ? rel + "/" + name : name;
      const st = fs.lstatSync(abs);
      if (st.isSymbolicLink()) lines.push("l " + r + " " + fs.readlinkSync(abs));
      else if (st.isDirectory()) walk(abs, r);
      else lines.push("f " + r + " " + sha256(fs.readFileSync(abs)));
    }
  };
  const st = fs.lstatSync(root);
  if (st.isDirectory()) walk(root, "");
  else lines.push("f . " + sha256(fs.readFileSync(root)));
  return sha256(lines.join("\n"));
}

export type Exec = (
  argv: ReadonlyArray<string>,
  opts?: { cwd?: string; env?: NodeJS.ProcessEnv; timeoutMs?: number; stream?: boolean },
) => { status: number | null; stdout: string; stderr: string };

export const realExec: Exec = (argv, opts = {}) => {
  const r = cp.spawnSync(argv[0], argv.slice(1), {
    cwd: opts.cwd,
    env: opts.env,
    encoding: "utf8",
    timeout: opts.timeoutMs,
    maxBuffer: 256 * 1024 * 1024,
    // A streamed build writes to our stderr so stdout stays the one JSON line.
    stdio: opts.stream ? ["ignore", 2, 2] : ["ignore", "pipe", "pipe"],
  });
  return { status: r.error ? null : r.status, stdout: r.stdout ?? "", stderr: r.stderr ?? r.error?.message ?? "" };
};

/** Pen Go inputs the bind compiles (tracked and untracked, ignored files excluded); tests and testdata do not count. */
export function penSourceHash(repo: string, exec: Exec = realExec): { hash: string; files: number } {
  const r = exec(["git", "-C", repo, "ls-files", "-z", "-co", "--exclude-standard", "--", ...PEN_SOURCE_PATHS]);
  if (r.status !== 0) throw new Error("git ls-files failed for the Pen sources: " + r.stderr.trim());
  const files = [...new Set(r.stdout.split("\0").filter(Boolean))]
    .filter((f) => !/_test\.go$/.test(f) && !/(^|\/)testdata\//.test(f))
    .filter((f) => fs.existsSync(path.join(repo, f)))
    .sort();
  const lines = files.map((f) => f + " " + sha256(fs.readFileSync(path.join(repo, f))));
  return { hash: sha256(lines.join("\n")), files: files.length };
}

export interface FingerprintInputs {
  readonly platform: Platform;
  readonly expoHash: string;
  readonly penSourceHash: string;
  readonly xcodeVersion: string | null;
}

/**
 * iOS: Expo already hashes the bound GoatPen.xcframework bytes (modules/goat-pen/ios/Vendor), and the Xcode that builds
 * the app is part of the key. Android: the AAR is generated during the lidge build, so the Pen sources stand in for it
 * and no local toolchain is part of the key (a Mac and lidge must agree).
 */
export function composeFingerprint(inputs: FingerprintInputs): string {
  const key = {
    schema: FINGERPRINT_SCHEMA,
    platform: inputs.platform,
    variant: VARIANT,
    expo: inputs.expoHash,
    pen: inputs.platform === "android" ? inputs.penSourceHash : null,
    xcode: inputs.platform === "ios" ? inputs.xcodeVersion : null,
  };
  return sha256(JSON.stringify(key));
}

/** Expo's fingerprint, computed in a child with exactly the build environment (app.config.ts reads env and .env files). */
export function expoFingerprint(repo: string, platform: Platform, parentEnv: NodeJS.ProcessEnv, exec: Exec = realExec): string {
  const r = exec([process.execPath, path.join(repo, "scripts", "mobile-dev-client.ts"), "--internal-expo-fingerprint", platform], {
    cwd: repo,
    env: buildEnv(parentEnv),
    timeoutMs: 180_000,
  });
  if (r.status !== 0) throw new Error("expo fingerprint failed: " + lastLines(r.stderr, 5));
  const parsed = JSON.parse(r.stdout.trim().split("\n").pop() ?? "{}") as { hash?: unknown };
  if (typeof parsed.hash !== "string" || !/^[0-9a-f]{40,64}$/.test(parsed.hash)) throw new Error("expo fingerprint printed no hash");
  return parsed.hash;
}

async function internalExpoFingerprint(platform: Platform): Promise<void> {
  const appRoot = path.join(REPO, "apps", "mobile");
  const appRequire = createRequire(path.join(appRoot, "package.json"));
  let expoPackage: string;
  try {
    expoPackage = appRequire.resolve("expo/package.json");
  } catch {
    throw new Error("expo is not installed in apps/mobile: run pnpm install");
  }
  const fingerprint = createRequire(expoPackage)("@expo/fingerprint") as {
    createFingerprintAsync(root: string, options: Record<string, unknown>): Promise<{ hash: string; sources: unknown[] }>;
  };
  const result = await fingerprint.createFingerprintAsync(appRoot, {
    platforms: [platform],
    silent: true,
    ignorePaths: platform === "android" ? ANDROID_GENERATED_IGNORES : [],
  });
  process.stdout.write(JSON.stringify({ hash: result.hash, sources: result.sources.length }) + "\n");
}

// ---------------------------------------------------------------------------------------------------------------
// Pen framework (iOS) and prebuild markers

export type PenStatus = "ok" | "missing" | "wrong-channel" | "unknown" | "stale";

/**
 * The bound framework counts as current only with this tool's marker: the Pen sources it was bound from, the dev
 * channel, and the framework bytes as written. A framework bound by hand (no marker) or edited since is unknown.
 */
export function penFrameworkState(repo: string, currentPenSourceHash: string): { status: PenStatus; frameworkSha256: string | null } {
  const vendor = path.join(repo, PEN_VENDOR);
  const frameworkSha256 = treeHash(path.join(vendor, "GoatPen.xcframework"));
  if (frameworkSha256 === null) return { status: "missing", frameworkSha256 };
  const channel = readText(path.join(vendor, "GoatPen.channel"))?.trim();
  if (channel !== "dev") return { status: "wrong-channel", frameworkSha256 };
  const marker = readJson(path.join(vendor, "GoatPen.source.json"));
  if (!marker || marker.schema !== PEN_MARKER_SCHEMA || marker.frameworkSha256 !== frameworkSha256 || marker.channel !== "dev") {
    return { status: "unknown", frameworkSha256 };
  }
  return { status: marker.penSourceHash === currentPenSourceHash ? "ok" : "stale", frameworkSha256 };
}

export function penMarker(penSource: string, frameworkSha256: string) {
  return { schema: PEN_MARKER_SCHEMA, penSourceHash: penSource, channel: "dev", frameworkSha256 };
}

/** The worktree's own generated ios/ matches only when its marker names this variant and fingerprint. */
export function prebuildNeeded(repo: string, fingerprint: string): boolean {
  const ios = path.join(repo, "apps", "mobile", "ios");
  if (!fs.existsSync(path.join(ios, DEV.xcodeName + ".xcworkspace"))) return true;
  const marker = readJson(path.join(ios, ".goat-dev-client.json"));
  return !marker || marker.schema !== PREBUILD_MARKER_SCHEMA || marker.variant !== VARIANT || marker.fingerprint !== fingerprint;
}

// ---------------------------------------------------------------------------------------------------------------
// Cache entries

export interface CacheMeta {
  readonly schema: string;
  readonly platform: Platform;
  readonly variant: string;
  readonly fingerprint: string;
  readonly commit: string;
  readonly artifactSha256: string;
  readonly builder: string;
}

/** An entry is usable only when its meta names this platform, variant and fingerprint and the artifact still matches. */
export function verifyCacheEntry(paths: { artifact: string; meta: string }, platform: Platform, fingerprint: string): CacheMeta | null {
  const meta = readJson(paths.meta) as CacheMeta | undefined;
  if (!meta || meta.schema !== CACHE_SCHEMA || meta.platform !== platform || meta.variant !== VARIANT || meta.fingerprint !== fingerprint) {
    return null;
  }
  return treeHash(paths.artifact) === meta.artifactSha256 ? meta : null;
}

/** Write an entry into a temp folder beside it and rename it into place (no half-written entry is ever visible). */
export function storeCacheEntry(dir: string, artifactSource: string, artifactName: string, meta: CacheMeta, exec: Exec = realExec): void {
  const tmp = dir + ".tmp-" + process.pid;
  fs.rmSync(tmp, { recursive: true, force: true });
  fs.mkdirSync(tmp, { recursive: true });
  const target = path.join(tmp, artifactName);
  // APFS clone on macOS (cp -c); a plain recursive copy elsewhere.
  const cloned = process.platform === "darwin" && exec(["cp", "-cR", artifactSource, target]).status === 0;
  if (!cloned) fs.cpSync(artifactSource, target, { recursive: true, verbatimSymlinks: true });
  if (treeHash(target) !== meta.artifactSha256) {
    fs.rmSync(tmp, { recursive: true, force: true });
    throw new Error("the copied artifact does not match the build output; cache entry not stored");
  }
  fs.writeFileSync(path.join(tmp, "meta.json"), JSON.stringify(meta, null, 2) + "\n");
  fs.rmSync(dir, { recursive: true, force: true });
  fs.renameSync(tmp, dir);
}

/** Keep the newest entries per platform (by mtime) and always the one in use. */
export function pruneCache(root: string, platform: Platform, keepDir: string, keep: number = KEEP_CACHE_ENTRIES): string[] {
  if (!fs.existsSync(root)) return [];
  const entries = fs.readdirSync(root)
    .filter((n) => n.startsWith(platform + "-") && !n.includes(".tmp-"))
    .map((n) => path.join(root, n))
    .filter((p) => fs.statSync(p).isDirectory() && p !== keepDir)
    .sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
  const removed = entries.slice(Math.max(0, keep - 1));
  for (const p of removed) fs.rmSync(p, { recursive: true, force: true });
  return removed;
}

// ---------------------------------------------------------------------------------------------------------------
// State, lock, process identity

export interface MetroRecord {
  readonly pid: number;
  readonly lstart: string;
  readonly port: number;
  readonly projectRoot: string;
}
export interface ReverseRecord {
  readonly serial: string;
  readonly port: number;
}
export interface State {
  readonly schema: string;
  readonly metro?: MetroRecord;
  readonly reverses: ReadonlyArray<ReverseRecord>;
}

export function readState(file: string): State {
  const raw = readJson(file);
  if (!raw || raw.schema !== STATE_SCHEMA) return { schema: STATE_SCHEMA, reverses: [] };
  return { schema: STATE_SCHEMA, metro: raw.metro, reverses: Array.isArray(raw.reverses) ? raw.reverses : [] };
}

export function writeJsonAtomic(file: string, value: unknown): void {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const tmp = file + ".tmp-" + process.pid;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n");
  fs.renameSync(tmp, file);
}

export interface ProcessInfo {
  readonly alive: boolean;
  readonly lstart: string | null;
  readonly comm: string | null;
}

/** Liveness, start time and executable name of a pid (never its arguments or environment). */
export function processInfo(pid: number, exec: Exec = realExec): ProcessInfo {
  const r = exec(["ps", "-o", "lstart=,comm=", "-p", String(pid)]);
  const line = r.stdout.trim();
  if (r.status !== 0 || line === "") return { alive: false, lstart: null, comm: null };
  // lstart is a fixed 24-character date ("Sat Dec 12 17:37:11 2026"); comm follows.
  const m = /^(\w{3}\s+\w{3}\s+\d+\s+[\d:]+\s+\d{4})\s+(.*)$/.exec(line);
  if (!m) return { alive: true, lstart: null, comm: null };
  return { alive: true, lstart: m[1].replace(/\s+/g, " "), comm: path.basename(m[2].trim()) };
}

export type Owner = { readonly pid: number; readonly lstart: string | null };

/**
 * One mutating run at a time per machine (devices and the cache are shared). A lock is taken over only when its owner
 * is gone: the pid is dead, or it now belongs to a process started at another time.
 */
export function acquireLock(lockDir: string, self: Owner, info: (pid: number) => ProcessInfo): () => void {
  fs.mkdirSync(path.dirname(lockDir), { recursive: true });
  const ownerFile = path.join(lockDir, "owner.json");
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      fs.mkdirSync(lockDir);
      fs.writeFileSync(ownerFile, JSON.stringify(self) + "\n");
      return () => fs.rmSync(lockDir, { recursive: true, force: true });
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
      const owner = readJson(ownerFile) as Owner | undefined;
      if (owner && typeof owner.pid === "number") {
        const live = info(owner.pid);
        if (live.alive && (owner.lstart === null || live.lstart === owner.lstart)) {
          throw new Error("another mobile-dev-client run holds the lock (pid " + owner.pid + "); wait for it to finish");
        }
      } else if (Date.now() - fs.statSync(lockDir).mtimeMs < 10_000) {
        throw new Error("another mobile-dev-client run is taking the lock; try again");
      }
      fs.rmSync(lockDir, { recursive: true, force: true });
    }
  }
  throw new Error("could not take the mobile-dev-client lock");
}

export type MetroStopDecision = "signal" | "gone" | "refuse";

/** Signal the recorded Metro only while the pid is still that process: same start time, still node. */
export function metroStopDecision(record: MetroRecord, live: ProcessInfo): MetroStopDecision {
  if (!live.alive) return "gone";
  if (live.lstart !== record.lstart) return "gone"; // the pid was reused: our Metro already exited
  return live.comm === "node" ? "signal" : "refuse";
}

// ---------------------------------------------------------------------------------------------------------------
// Probes

export type MetroState = "ours" | "absent" | "foreign" | "unknown";

export function classifyMetro(p: { statusText: string | null; portInUse: boolean; projectRoot: string | null; expectedRoot: string }): MetroState {
  if (p.statusText === null) return p.portInUse ? "foreign" : "absent";
  if (!p.statusText.includes("packager-status:running")) return "foreign";
  if (p.projectRoot === null) return "unknown";
  return samePath(p.projectRoot, p.expectedRoot) ? "ours" : "foreign";
}

export async function probeMetro(port: number, expectedRoot: string): Promise<{ state: MetroState; projectRoot: string | null }> {
  const base = "http://127.0.0.1:" + port;
  const statusText = await fetchText(base + "/status", {}, 2_000);
  let projectRoot: string | null = null;
  if (statusText?.includes("packager-status:running")) {
    const manifest = await fetchText(base + "/", { "expo-platform": "ios", accept: "application/expo+json,application/json" }, 60_000);
    projectRoot = manifestProjectRoot(manifest);
  }
  const portInUse = statusText === null ? await isPortInUse(port) : true;
  return { state: classifyMetro({ statusText, portInUse, projectRoot, expectedRoot }), projectRoot };
}

/** The checkout an Expo dev server serves: extra.expoClient._internal.projectRoot of its dev manifest. */
export function manifestProjectRoot(manifest: string | null): string | null {
  if (!manifest) return null;
  try {
    const root = (JSON.parse(manifest) as { extra?: { expoClient?: { _internal?: { projectRoot?: unknown } } } }).extra?.expoClient?._internal?.projectRoot;
    return typeof root === "string" ? root : null;
  } catch {
    return null;
  }
}

export interface SimDevice {
  readonly udid: string;
  readonly name: string;
  readonly state: string;
}

/** The named (or given) Simulator from simctl list devices --json; an unavailable one does not count. */
export function pickSimulator(json: string, opts: { udid?: string; device: string }): SimDevice | null {
  const parsed = JSON.parse(json) as { devices?: Record<string, Array<SimDevice & { isAvailable?: boolean }>> };
  const all = Object.values(parsed.devices ?? {}).flat().filter((d) => d.isAvailable !== false);
  const match = all.filter((d) => (opts.udid ? d.udid === opts.udid : d.name === opts.device));
  return match.find((d) => d.state === "Booted") ?? match[0] ?? null;
}

/** Serials adb lists as ready ("device"); the chosen one must be unambiguous. */
export function pickAdbSerial(devicesOutput: string, serial: string | undefined): { serial: string | null; error?: string } {
  const ready = devicesOutput.split("\n").slice(1).map((l) => l.trim().split(/\s+/)).filter((c) => c[1] === "device").map((c) => c[0]);
  if (serial) return ready.includes(serial) ? { serial } : { serial: null };
  if (ready.length > 1) return { serial: null, error: "adb lists " + ready.length + " devices: pass --serial" };
  return { serial: ready[0] ?? null };
}

/** pm path output to the single base APK path (a split install or none is not comparable). */
export function parsePmPath(output: string): string | null {
  const paths = output.split("\n").map((l) => l.trim()).filter((l) => l.startsWith("package:")).map((l) => l.slice(8));
  return paths.length === 1 && paths[0].endsWith(".apk") ? paths[0] : null;
}

export const reverseListed = (listOutput: string, port: number) =>
  listOutput.split("\n").some((l) => l.includes("tcp:" + port + " tcp:" + port));

export type Installed = "match" | "mismatch" | "absent" | "unknown";

export interface Probe {
  readonly platform: Platform;
  readonly missingTools: ReadonlyArray<string>;
  readonly pen: PenStatus | null;
  readonly cachePresent: boolean;
  readonly buildHost: boolean;
  readonly deviceId: string | null;
  readonly deviceBooted: boolean;
  readonly installed: Installed;
  readonly metro: MetroState;
  readonly reverse: boolean | null;
}

export type Next =
  | "ready" | "tool-missing" | "bind-pen" | "build" | "build-on-lidge" | "boot-device"
  | "install" | "start-metro" | "port-busy" | "reverse-port";

/** The first thing between this machine and Fast Refresh. */
export function decideNext(p: Probe): { next: Next; tier1Ready: boolean } {
  const next = ((): Next => {
    if (p.missingTools.length > 0) return "tool-missing";
    if (p.platform === "ios" && p.pen !== "ok") return "bind-pen";
    if (!p.cachePresent) return p.platform === "ios" || p.buildHost ? "build" : "build-on-lidge";
    if (!p.deviceId || !p.deviceBooted) return "boot-device";
    if (p.installed !== "match") return "install";
    if (p.metro === "foreign" || p.metro === "unknown") return "port-busy";
    if (p.metro === "absent") return "start-metro";
    if (p.platform === "android" && p.reverse === false) return "reverse-port";
    return "ready";
  })();
  return { next, tier1Ready: next === "ready" };
}

export type Step =
  | "bind-pen" | "prebuild" | "build" | "cache" | "build-on-lidge" | "boot-device" | "install"
  | "reverse-port" | "start-metro" | "port-busy" | "tool-missing";

/** What --ensure does from a probe, in order. A step that cannot run here ends the plan. */
export function planEnsure(p: Probe, prebuild: boolean): Step[] {
  if (p.missingTools.length > 0) return ["tool-missing"];
  const steps: Step[] = [];
  if (p.platform === "ios" && p.pen !== "ok") steps.push("bind-pen");
  const rebuild = !p.cachePresent || steps.includes("bind-pen");
  if (rebuild) {
    if (p.platform === "android" && !p.buildHost) return [...steps, "build-on-lidge"];
    if (p.platform === "ios" && (prebuild || steps.includes("bind-pen"))) steps.push("prebuild");
    steps.push("build", "cache");
  }
  if (p.platform === "android" && p.buildHost && p.deviceId === null) return steps; // lidge builds; devices live on Macs
  if (!p.deviceId || !p.deviceBooted) steps.push("boot-device");
  if (rebuild || p.installed !== "match") steps.push("install");
  if (p.platform === "android" && p.reverse !== true) steps.push("reverse-port");
  if (p.metro === "foreign" || p.metro === "unknown") steps.push("port-busy");
  else if (p.metro === "absent") steps.push("start-metro");
  return steps;
}

// ---------------------------------------------------------------------------------------------------------------
// Commands (argv arrays, never a shell)

export function expoCli(repo: string): string {
  return createRequire(path.join(repo, "apps", "mobile", "package.json")).resolve("expo/bin/cli");
}

export function prebuildCommand(repo: string, cli: string) {
  return { argv: [process.execPath, cli, "prebuild", "--clean", "--platform", "ios"], cwd: path.join(repo, "apps", "mobile") };
}

export function iosBuildCommand(repo: string, derivedData: string, arch: string = os.arch()) {
  return {
    argv: [
      "xcodebuild", "-workspace", "ios/" + DEV.xcodeName + ".xcworkspace", "-scheme", DEV.xcodeName,
      "-configuration", "Debug", "-sdk", "iphonesimulator", "-destination", "generic/platform=iOS Simulator",
      "-derivedDataPath", derivedData, "ARCHS=" + (arch === "arm64" ? "arm64" : "x86_64"),
      // Ad hoc simulator signing so Keychain pairing works (#4772).
      ...SIMULATOR_SIGNING_SETTINGS, "build",
    ],
    cwd: path.join(repo, "apps", "mobile"),
    product: path.join(derivedData, "Build", "Products", "Debug-iphonesimulator", DEV.xcodeName + ".app"),
  };
}

export function penBindCommand(repo: string) {
  return { argv: ["sh", path.join(repo, PEN_BIND_SCRIPT), "ios"], env: { PEN_CHANNEL: "dev" } };
}

/** lidge only (scripts/android-build.sh refuses elsewhere): the Dev APK on the dev Pen channel. */
export function androidBuildCommand(repo: string) {
  return { argv: ["bash", path.join(repo, "scripts", "android-build.sh"), "assembleDebug"], env: { PEN_CHANNEL: "dev", APP_VARIANT: VARIANT } };
}

export const isBuildHost = (hostname: string) => /^(lidge|lidgeai.*|lidge-.*)$/.test(hostname.split(".")[0]);

export function metroCommand(repo: string, cli: string, port: number) {
  return { argv: [process.execPath, cli, "start", "--dev-client", "--port", String(port)], cwd: path.join(repo, "apps", "mobile") };
}

// ---------------------------------------------------------------------------------------------------------------
// Small helpers

function readText(file: string): string | undefined {
  try {
    return fs.readFileSync(file, "utf8");
  } catch {
    return undefined;
  }
}

function readJson(file: string): Record<string, any> | undefined {
  const text = readText(file);
  if (text === undefined) return undefined;
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

function samePath(a: string, b: string): boolean {
  const real = (p: string) => {
    try {
      return fs.realpathSync(p);
    } catch {
      return path.resolve(p);
    }
  };
  return real(a) === real(b);
}

function lastLines(text: string, n: number): string {
  return text.trim().split("\n").slice(-n).join(" | ");
}

async function fetchText(url: string, headers: Record<string, string>, timeoutMs: number): Promise<string | null> {
  try {
    const res = await fetch(url, { headers, signal: AbortSignal.timeout(timeoutMs) });
    return res.ok ? await res.text() : null;
  } catch {
    return null;
  }
}

function isPortInUse(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const server = net.createServer();
    server.once("error", () => resolve(true));
    server.listen(port, "127.0.0.1", () => server.close(() => resolve(false)));
  });
}

const log = (message: string) => process.stderr.write("mobile-dev-client: " + message + "\n");

function toolPresent(exec: Exec, argv: string[]): boolean {
  return exec(argv, { timeoutMs: 20_000 }).status === 0;
}

// ---------------------------------------------------------------------------------------------------------------
// Runtime

export interface Context {
  readonly opts: Options;
  readonly exec: Exec;
  readonly repo: string;
  readonly env: NodeJS.ProcessEnv;
}

interface Snapshot {
  readonly probe: Probe;
  readonly fingerprint: string;
  readonly inputs: FingerprintInputs;
  readonly paths: ReturnType<typeof cachePaths>;
  readonly meta: CacheMeta | null;
  readonly device: { id: string | null; name: string | null };
  readonly metroRoot: string | null;
  readonly frameworkSha256: string | null;
  readonly prebuild: boolean;
  readonly error?: string;
}

function missingTools(ctx: Context): string[] {
  const { exec } = ctx;
  if (ctx.opts.platform === "ios") {
    const missing: string[] = [];
    if (!toolPresent(exec, ["xcodebuild", "-version"])) missing.push("Xcode (xcodebuild)");
    if (!toolPresent(exec, ["xcrun", "simctl", "help"])) missing.push("simctl");
    return missing;
  }
  if (isBuildHost(os.hostname())) return [];
  return toolPresent(exec, ["adb", "version"]) ? [] : ["adb"];
}

async function snapshot(ctx: Context): Promise<Snapshot> {
  const { opts, exec, repo } = ctx;
  const tools = missingTools(ctx);
  const pen = penSourceHash(repo, exec);
  const xcodeVersion = opts.platform === "ios" ? (exec(["xcodebuild", "-version"]).stdout.trim().replace(/\s+/g, " ") || null) : null;
  const inputs: FingerprintInputs = { platform: opts.platform, expoHash: expoFingerprint(repo, opts.platform, ctx.env, exec), penSourceHash: pen.hash, xcodeVersion };
  const fingerprint = composeFingerprint(inputs);
  const paths = cachePaths(opts.home, opts.platform, fingerprint, repo);
  const meta = verifyCacheEntry(paths, opts.platform, fingerprint);
  const penState = opts.platform === "ios" ? penFrameworkState(repo, pen.hash) : { status: null, frameworkSha256: null };
  const buildHost = opts.platform === "android" && isBuildHost(os.hostname());
  let device: { id: string | null; name: string | null } = { id: null, name: null };
  let booted = false;
  let installed: Installed = "unknown";
  let reverse: boolean | null = null;
  let error: string | undefined;
  if (tools.length === 0 && opts.platform === "ios") {
    const sim = pickSimulator(exec(["xcrun", "simctl", "list", "devices", "--json"]).stdout || "{}", { udid: opts.udid, device: opts.device });
    if (sim) {
      device = { id: sim.udid, name: sim.name };
      booted = sim.state === "Booted";
      if (booted) installed = iosInstalled(exec, sim.udid, meta);
    }
  } else if (tools.length === 0 && opts.platform === "android" && !buildHost) {
    const picked = pickAdbSerial(exec(["adb", "devices"]).stdout, opts.serial);
    error = picked.error;
    if (picked.serial) {
      device = { id: picked.serial, name: picked.serial };
      booted = exec(["adb", "-s", picked.serial, "shell", "getprop", "sys.boot_completed"]).stdout.trim() === "1";
      if (booted) {
        installed = androidInstalled(exec, picked.serial, meta);
        reverse = reverseListed(exec(["adb", "-s", picked.serial, "reverse", "--list"]).stdout, opts.port);
      }
    }
  }
  const metro = await probeMetro(opts.port, path.join(repo, "apps", "mobile"));
  const probe: Probe = {
    platform: opts.platform,
    missingTools: tools,
    pen: penState.status,
    cachePresent: meta !== null,
    buildHost,
    deviceId: device.id,
    deviceBooted: booted,
    installed,
    metro: metro.state,
    reverse,
  };
  return {
    probe, fingerprint, inputs, paths, meta, device, metroRoot: metro.projectRoot, frameworkSha256: penState.frameworkSha256,
    prebuild: opts.platform === "ios" ? prebuildNeeded(repo, fingerprint) : false, error,
  };
}

function iosInstalled(exec: Exec, udid: string, meta: CacheMeta | null): Installed {
  const r = exec(["xcrun", "simctl", "get_app_container", udid, DEV.iosBundleIdentifier, "app"]);
  if (r.status !== 0) return "absent";
  if (!meta) return "unknown";
  const container = r.stdout.trim();
  return treeHash(container) === meta.artifactSha256 ? "match" : "mismatch";
}

function androidInstalled(exec: Exec, serial: string, meta: CacheMeta | null): Installed {
  const listed = exec(["adb", "-s", serial, "shell", "pm", "path", DEV.androidPackage]).stdout;
  const apk = parsePmPath(listed);
  if (apk === null) return listed.trim() === "" ? "absent" : "unknown";
  if (!meta) return "unknown";
  const sum = exec(["adb", "-s", serial, "shell", "sha256sum", apk]).stdout.trim().split(/\s+/)[0];
  if (!/^[0-9a-f]{64}$/.test(sum ?? "")) return "unknown";
  // An APK is one file, so its tree hash is the hash of the line for that file.
  return treeHashOfFileDigest(sum) === meta.artifactSha256 ? "match" : "mismatch";
}

/** treeHash() of a single file, from its sha256 (what adb can report without pulling the APK). */
export const treeHashOfFileDigest = (fileSha256: string) => sha256("f . " + fileSha256);

function report(ctx: Context, snap: Snapshot, extra: Record<string, unknown> = {}) {
  const { opts } = ctx;
  const decision = decideNext(snap.probe);
  const state = readState(snap.paths.state);
  const harness = pairedHarnessCommand(opts);
  return {
    schema: STATUS_SCHEMA,
    platform: opts.platform,
    fingerprint: snap.fingerprint,
    inputs: { expo: snap.inputs.expoHash, pen: snap.inputs.penSourceHash, xcode: snap.inputs.xcodeVersion },
    tools: { missing: snap.probe.missingTools },
    pen: opts.platform === "ios" ? { status: snap.probe.pen, channel: "dev" } : null,
    cache: { dir: snap.paths.dir, present: snap.probe.cachePresent, commit: snap.meta?.commit ?? null },
    device: { id: snap.device.id, name: snap.device.name ?? (opts.platform === "ios" ? opts.device : null), booted: snap.probe.deviceBooted, app: snap.probe.installed },
    metro: {
      port: opts.port,
      state: snap.probe.metro,
      pid: state.metro && state.metro.port === opts.port ? state.metro.pid : null,
      log: snap.paths.metroLog,
    },
    reverse: snap.probe.reverse,
    next: decision.next,
    tier1Ready: decision.tier1Ready,
    command: shellJoin(["node", "scripts/mobile-dev-client.ts", "--platform", opts.platform, "--ensure", ...(opts.port !== DEFAULT_PORT ? ["--port", String(opts.port)] : [])]),
    devClientUrl: devClientUrl(opts.port),
    route: opts.route ? { path: opts.route, link: routeLink(opts.route) } : null,
    pairedHarness: shellJoin(harness),
    howTo: hint(decision.next, opts),
    ...(snap.error ? { error: snap.error } : {}),
    ...extra,
  };
}

function hint(next: Next, opts: Options): string {
  switch (next) {
    case "ready":
      return "Open the Dev app with GOAT Phone Use and pick this Metro server in the dev launcher, or run pairedHarness to pair it to an isolated GOAT Dev host and open the route. Tier 1 is for iterating; PR evidence is a Tier 4 Release Hermes build.";
    case "tool-missing":
      return opts.platform === "ios" ? "Install Xcode and select it (xcode-select); this machine cannot build or run the iOS dev client." : "Install the Android platform tools (adb).";
    case "build-on-lidge":
      return "Android builds run only on lidge: on lidge, in this branch's worktree, run node scripts/mobile-dev-client.ts --platform android --ensure. Use an emulator on a machine that holds the entry.";
    case "port-busy":
      return "Another process (or another checkout's Metro) holds port " + opts.port + ": stop it or pass --port.";
    default:
      return "Run the command to fix it.";
  }
}

async function ensure(ctx: Context): Promise<Record<string, unknown>> {
  const { opts, exec, repo } = ctx;
  let snap = await snapshot(ctx);
  const plan = planEnsure(snap.probe, snap.prebuild);
  if (opts.dryRun) return report(ctx, snap, { dryRun: true, plan });
  const done: Step[] = [];
  const env = buildEnv(ctx.env);
  const run = (argv: ReadonlyArray<string>, o: { cwd?: string; env?: Record<string, string>; timeoutMs?: number } = {}) => {
    log("running " + argv.map((a) => path.basename(a)).slice(0, 3).join(" ") + " ...");
    const r = exec(argv, { cwd: o.cwd ?? repo, env: { ...env, ...o.env }, timeoutMs: o.timeoutMs, stream: true });
    if (r.status !== 0) throw new Error(path.basename(argv[0]) + " " + (argv[1] ? path.basename(argv[1]) : "") + " exited " + r.status);
  };
  const fail = (message: string) => report(ctx, snap, { ok: false, error: message, plan, done });
  for (const step of plan) {
    switch (step) {
      case "tool-missing":
        return fail("missing tools: " + snap.probe.missingTools.join(", "));
      case "port-busy":
        return fail("port " + opts.port + " is held by another process or another checkout's Metro");
      case "build-on-lidge":
        return fail("no cached Android dev client for this fingerprint; Android builds run only on lidge");
      case "bind-pen": {
        if (!toolPresent(exec, ["go", "version"]) || !toolPresent(exec, ["gomobile", "version"])) return fail("binding GoatPen.xcframework needs go and gomobile");
        const bind = penBindCommand(repo);
        run(bind.argv, { env: bind.env, timeoutMs: 1_800_000 });
        const pen = penSourceHash(repo, exec).hash;
        const framework = treeHash(path.join(repo, PEN_VENDOR, "GoatPen.xcframework"));
        if (framework === null) return fail("the Pen bind wrote no GoatPen.xcframework");
        writeJsonAtomic(path.join(repo, PEN_VENDOR, "GoatPen.source.json"), penMarker(pen, framework));
        snap = await snapshot(ctx); // the framework bytes are a fingerprint input
        break;
      }
      case "prebuild": {
        if (!prebuildNeeded(repo, snap.fingerprint)) break;
        const cmd = prebuildCommand(repo, expoCli(repo));
        run(cmd.argv, { cwd: cmd.cwd, timeoutMs: 1_800_000 });
        writeJsonAtomic(path.join(repo, "apps", "mobile", "ios", ".goat-dev-client.json"), { schema: PREBUILD_MARKER_SCHEMA, variant: VARIANT, fingerprint: snap.fingerprint });
        break;
      }
      case "build": {
        if (snap.meta) break; // a rebind can land on an entry that already exists
        if (opts.platform === "ios") {
          const cmd = iosBuildCommand(repo, snap.paths.derivedData);
          run(cmd.argv, { cwd: cmd.cwd, timeoutMs: 3_600_000 });
          storeBuilt(ctx, snap, cmd.product, "xcodebuild Debug iphonesimulator");
        } else {
          const cmd = androidBuildCommand(repo);
          run(cmd.argv, { env: cmd.env, timeoutMs: 3_600_000 });
          const sha = exec(["git", "-C", repo, "rev-parse", "--short=11", "HEAD"]).stdout.trim();
          storeBuilt(ctx, snap, path.join(opts.home, ".cache", "goat2", "android-out", sha, "app-debug.apk"), "scripts/android-build.sh assembleDebug");
        }
        break;
      }
      case "cache": {
        const after = await snapshot(ctx);
        if (after.fingerprint !== snap.fingerprint) {
          fs.rmSync(snap.paths.dir, { recursive: true, force: true });
          return fail("native inputs changed during the build; the entry was dropped, run --ensure again");
        }
        pruneCache(snap.paths.root, opts.platform, snap.paths.dir);
        snap = after;
        break;
      }
      case "boot-device":
        if (opts.platform === "ios") {
          if (!snap.device.id) return fail("no Simulator named " + (opts.udid ?? opts.device) + " (create it once: AGENTS.md section 8)");
          if (!snap.probe.deviceBooted) run(["xcrun", "simctl", "boot", snap.device.id], { timeoutMs: 120_000 });
          run(["xcrun", "simctl", "bootstatus", snap.device.id, "-b"], { timeoutMs: 300_000 });
        } else {
          if (snap.device.id && !snap.probe.deviceBooted) await waitAndroidBoot(exec, snap.device.id);
          else if (!snap.device.id) await startEmulator(ctx, snap.paths.emulatorLog);
        }
        snap = await snapshot(ctx);
        break;
      case "install":
        if (!snap.meta || !snap.device.id) return fail("nothing to install: no cache entry or device");
        if (snap.probe.installed === "match") break;
        if (opts.platform === "ios") run(["xcrun", "simctl", "install", snap.device.id, snap.paths.artifact], { timeoutMs: 600_000 });
        else run(["adb", "-s", snap.device.id, "install", "-r", snap.paths.artifact], { timeoutMs: 600_000 });
        break;
      case "reverse-port": {
        if (!snap.device.id) break;
        const listed = reverseListed(exec(["adb", "-s", snap.device.id, "reverse", "--list"]).stdout, opts.port);
        if (!listed) {
          run(["adb", "-s", snap.device.id, "reverse", "tcp:" + opts.port, "tcp:" + opts.port]);
          const state = readState(snap.paths.state);
          writeJsonAtomic(snap.paths.state, { ...state, reverses: [...state.reverses, { serial: snap.device.id, port: opts.port }] });
        }
        break;
      }
      case "start-metro": {
        const message = await startMetro(ctx, snap.paths);
        if (message) return fail(message);
        break;
      }
    }
    done.push(step);
  }
  snap = await snapshot(ctx);
  const decision = decideNext(snap.probe);
  return report(ctx, snap, { ok: decision.tier1Ready || (opts.platform === "android" && snap.probe.buildHost && snap.probe.cachePresent), plan, done });
}

function storeBuilt(ctx: Context, snap: Snapshot, product: string, builder: string): void {
  const sha = treeHash(product);
  if (sha === null) throw new Error("the build produced no " + path.basename(product));
  const commit = ctx.exec(["git", "-C", ctx.repo, "rev-parse", "HEAD"]).stdout.trim();
  const dirty = ctx.exec(["git", "-C", ctx.repo, "status", "--porcelain"]).stdout.trim() !== "";
  storeCacheEntry(snap.paths.dir, product, path.basename(snap.paths.artifact), {
    schema: CACHE_SCHEMA, platform: ctx.opts.platform, variant: VARIANT, fingerprint: snap.fingerprint,
    commit: commit + (dirty ? "+dirty" : ""), artifactSha256: sha, builder,
  }, ctx.exec);
}

async function waitAndroidBoot(exec: Exec, serial: string): Promise<void> {
  for (let i = 0; i < 120; i++) {
    if (exec(["adb", "-s", serial, "shell", "getprop", "sys.boot_completed"]).stdout.trim() === "1") return;
    await delay(2_000);
  }
  throw new Error("the emulator did not finish booting in 4 minutes");
}

async function startEmulator(ctx: Context, logFile: string): Promise<void> {
  const sdk = ctx.env.ANDROID_HOME ?? ctx.env.ANDROID_SDK_ROOT;
  const binary = sdk ? path.join(sdk, "emulator", "emulator") : "emulator";
  fs.mkdirSync(path.dirname(logFile), { recursive: true });
  const out = fs.openSync(logFile, "a");
  const child = cp.spawn(binary, ["-avd", ANDROID_AVD, "-no-snapshot-save"], { detached: true, stdio: ["ignore", out, out], env: scrubEnv(ctx.env) });
  child.unref();
  fs.closeSync(out);
  for (let i = 0; i < 60; i++) {
    const picked = pickAdbSerial(ctx.exec(["adb", "devices"]).stdout, undefined);
    if (picked.serial) return waitAndroidBoot(ctx.exec, picked.serial);
    await delay(2_000);
  }
  throw new Error("the " + ANDROID_AVD + " emulator did not appear in adb (log: " + logFile + ")");
}

export async function startMetro(ctx: Context, paths: ReturnType<typeof cachePaths>): Promise<string | null> {
  const { repo, opts } = ctx;
  const cmd = metroCommand(repo, expoCli(repo), opts.port);
  fs.mkdirSync(path.dirname(paths.metroLog), { recursive: true });
  const out = fs.openSync(paths.metroLog, "w");
  // Its own session and process group, so it outlives this command and --stop can signal the whole group.
  const child = cp.spawn(cmd.argv[0], cmd.argv.slice(1), { cwd: cmd.cwd, detached: true, stdio: ["ignore", out, out], env: buildEnv(ctx.env) });
  fs.closeSync(out);
  const pid = child.pid;
  if (pid === undefined) return "Metro did not start";
  let exited = false;
  child.once("exit", () => {
    exited = true;
  });
  child.unref();
  const info = processInfo(pid, ctx.exec);
  const record: MetroRecord = { pid, lstart: info.lstart ?? "", port: opts.port, projectRoot: path.join(repo, "apps", "mobile") };
  const state = readState(paths.state);
  writeJsonAtomic(paths.state, { ...state, metro: record });
  for (let i = 0; i < 90; i++) {
    if (exited) return "Metro exited while starting (log: " + paths.metroLog + ")";
    const probe = await probeMetro(opts.port, record.projectRoot);
    if (probe.state === "ours") return null;
    if (probe.state === "foreign") return "port " + opts.port + " answered for another checkout while Metro started";
    await delay(2_000);
  }
  return "Metro did not answer in 3 minutes (log: " + paths.metroLog + ")";
}

async function stop(ctx: Context): Promise<Record<string, unknown>> {
  const { opts, exec } = ctx;
  const paths = cachePaths(opts.home, opts.platform, "0".repeat(16), ctx.repo);
  const state = readState(paths.state);
  const result: Record<string, unknown> = { schema: STATUS_SCHEMA, platform: opts.platform, mode: "stop" };
  let metro: MetroRecord | undefined = state.metro;
  if (metro) {
    const decision = metroStopDecision(metro, processInfo(metro.pid, exec));
    result.metro = { pid: metro.pid, port: metro.port, decision };
    if (decision === "signal") {
      process.kill(-metro.pid, "SIGTERM");
      for (let i = 0; i < 20 && processInfo(metro.pid, exec).alive; i++) await delay(500);
      if (processInfo(metro.pid, exec).alive) process.kill(-metro.pid, "SIGKILL");
      metro = undefined;
    } else if (decision === "gone") {
      metro = undefined;
    }
  } else {
    result.metro = { decision: "none" };
  }
  const kept: ReverseRecord[] = [];
  const removed: ReverseRecord[] = [];
  for (const rev of state.reverses) {
    const list = exec(["adb", "-s", rev.serial, "reverse", "--list"]);
    if (list.status !== 0) continue; // device gone: its reverses went with it
    if (reverseListed(list.stdout, rev.port)) {
      if (exec(["adb", "-s", rev.serial, "reverse", "--remove", "tcp:" + rev.port]).status === 0) removed.push(rev);
      else kept.push(rev);
    }
  }
  result.reversesRemoved = removed;
  writeJsonAtomic(paths.state, { schema: STATE_SCHEMA, ...(metro ? { metro } : {}), reverses: kept });
  result.devices = "left running: at the end of the task run xcrun simctl shutdown all / quit the emulator (AGENTS.md section 8)";
  result.ok = result.metro && (result.metro as { decision: string }).decision !== "refuse";
  return result;
}

async function main(argv: ReadonlyArray<string>): Promise<number> {
  if (argv[0] === "--internal-expo-fingerprint") {
    const platform = argv[1];
    if (platform !== "ios" && platform !== "android") throw new Error("--internal-expo-fingerprint ios|android");
    await internalExpoFingerprint(platform);
    return 0;
  }
  const opts = parseArgs(argv);
  const ctx: Context = { opts, exec: realExec, repo: REPO, env: process.env };
  if (opts.mode === "check") {
    const snap = await snapshot(ctx);
    process.stdout.write(JSON.stringify(report(ctx, snap)) + "\n");
    return 0;
  }
  const paths = cachePaths(opts.home, opts.platform, "0".repeat(16), REPO);
  const release = opts.dryRun ? () => {} : acquireLock(paths.lock, { pid: process.pid, lstart: processInfo(process.pid).lstart }, (pid) => processInfo(pid));
  try {
    const out = opts.mode === "ensure" ? await ensure(ctx) : await stop(ctx);
    process.stdout.write(JSON.stringify(out) + "\n");
    return out.ok === false ? 1 : 0;
  } finally {
    release();
  }
}

const isMain = process.argv[1] !== undefined && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  main(process.argv.slice(2)).then(
    (code) => {
      process.exitCode = code;
    },
    (error: unknown) => {
      process.stderr.write("mobile-dev-client: " + (error instanceof Error ? error.message : String(error)) + "\n");
      process.exitCode = 1;
    },
  );
}

