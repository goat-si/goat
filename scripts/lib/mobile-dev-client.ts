// Pure parts of the fast mobile dev loop CLI (scripts/mobile-dev-client.ts): options, fingerprint composition, Pen and
// prebuild markers, cache entries, state and lock, probe parsing, the next-step decision and the command argv it runs.
// Node built-ins and repository-relative imports only: the Node-only CI step runs its tests without node_modules.
import * as cp from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

import { MOBILE_APP_IDENTITY } from "../../packages/goat2-client/src/shared/mobileAppIdentity.ts";
import { SIMULATOR_SIGNING_SETTINGS } from "../mobile-testflight.ts";

export const STATUS_SCHEMA = "goat.mobile-dev-client.v1";
export const FINGERPRINT_SCHEMA = "goat.mobile-dev-client.fingerprint.v1";
export const CACHE_SCHEMA = "goat.mobile-dev-client.cache.v1";
export const PEN_MARKER_SCHEMA = "goat.mobile-dev-client.pen.v1";
export const PREBUILD_MARKER_SCHEMA = "goat.mobile-dev-client.prebuild.v1";
export const STATE_SCHEMA = "goat.mobile-dev-client.state.v1";

export const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const DEV = MOBILE_APP_IDENTITY.development;
export const DEFAULT_PORT = 8081;
export const DEFAULT_DEVICE = "GOAT Dev iPhone";
export const ANDROID_AVD = "goat-dev";
export const KEEP_CACHE_ENTRIES = 3;
export const VARIANT = "development";
export const PEN_VENDOR = "apps/mobile/modules/goat-pen/ios/Vendor";
const PEN_BIND_SCRIPT = "apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh";
/** What the Pen bind compiles: the pen module (replace ../pen) and the gomobile wrapper module, embeds included. */
export const PEN_SOURCE_PATHS = ["pen", "apps/mobile/modules/goat-pen/go", PEN_BIND_SCRIPT] as const;
/** The AAR the lidge build generates from the Pen sources; hashed through penSourceHash instead, so lidge and a Mac agree. */
export const ANDROID_GENERATED_IGNORES = ["modules/goat-pen/android/libs/**/*", "modules/goat-pen/android/.gomobile-tmp/**/*"];
const HOST_ENV_PREFIXES = ["GOAT2_", "GOAT_", "T3CODE_", "T3_ACP_MCP_"];
const HOST_ENV_KEYS = ["ELECTRON_RUN_AS_NODE"];
/** The free-space thresholds disk-preflight.sh reads survive the scrub (as scrub_self_hosting_env keeps them). */
const PREFLIGHT_ENV_KEYS = ["GOAT2_MIN_FREE_GB", "GOAT2_WARN_FREE_GB"];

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
  /** Android: the lidge checkout that builds the dev client when this machine has no entry for its fingerprint. */
  readonly buildHost: BuildHost | undefined;
  readonly home: string;
}

export interface BuildHost {
  readonly host: string;
  readonly path: string;
}

/** <ssh-host>:<worktree path on it>: plain host and path characters only (they reach a remote shell). */
export function parseBuildHost(value: string): BuildHost {
  const m = /^([A-Za-z0-9][A-Za-z0-9._@-]*):((?:~\/)?[A-Za-z0-9_./-]+)$/.exec(value);
  if (!m || m[2].split("/").includes("..")) throw new Error("--build-host must be <ssh-host>:<worktree path>, e.g. lidge:~/goat2_lane");
  return { host: m[1], path: m[2] };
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
  let buildHost: BuildHost | undefined;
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
      case "--build-host": buildHost = parseBuildHost(value()); break;
      default: throw new Error("unknown option " + arg);
    }
  }
  if (platform === undefined) throw new Error("--platform ios|android is required");
  if (modes.length > 1) throw new Error("pick one of --check, --ensure, --stop");
  const mode = modes[0] ?? "check";
  if (dryRun && mode !== "ensure") throw new Error("--dry-run goes with --ensure");
  if (buildHost && platform !== "android") throw new Error("--build-host is for --platform android (iOS builds on this Mac)");
  return { platform, mode, dryRun, device, udid, serial, port, route, keepDevice, buildHost, home };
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
  argv.map((a) => (/^[A-Za-z0-9_./:=@%+~-]+$/.test(a) ? a : "'" + a.replaceAll("'", "'\\''") + "'")).join(" ");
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

/** disk-preflight.sh (AGENTS.md section 4) before any build: it refuses below the free-space floor. */
export function preflightCommand(repo: string, parent: NodeJS.ProcessEnv) {
  const env = scrubEnv(parent);
  for (const key of PREFLIGHT_ENV_KEYS) if (parent[key] !== undefined) env[key] = parent[key] as string;
  return { argv: ["bash", path.join(repo, "scripts", "disk-preflight.sh")], env };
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
/** Per worktree: one Metro record per port this tool started, and the adb reverses it added. */
export interface State {
  readonly schema: string;
  readonly metros: ReadonlyArray<MetroRecord>;
  readonly reverses: ReadonlyArray<ReverseRecord>;
}

export function readState(file: string): State {
  const raw = readJson(file);
  if (!raw || raw.schema !== STATE_SCHEMA) return { schema: STATE_SCHEMA, metros: [], reverses: [] };
  return {
    schema: STATE_SCHEMA,
    metros: Array.isArray(raw.metros) ? raw.metros : [],
    reverses: Array.isArray(raw.reverses) ? raw.reverses : [],
  };
}

export const withMetro = (state: State, record: MetroRecord): State =>
  ({ ...state, metros: [...state.metros.filter((m) => m.port !== record.port), record] });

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

/** An owner is gone when its pid is dead or now belongs to a process started at another time. Unreadable = alive. */
export function ownerGone(owner: Owner, live: ProcessInfo): boolean {
  if (!live.alive) return true;
  return owner.lstart !== null && live.lstart !== null && live.lstart !== owner.lstart;
}

/**
 * One mutating run at a time per machine (devices and the cache are shared). Taking over a stale lock happens under a
 * short takeover mutex and checks the owner again inside it, so two runs that both saw the same dead owner cannot both
 * remove a lock: the second finds the first one's live lock and stops.
 */
export function acquireLock(lockDir: string, self: Owner, info: (pid: number) => ProcessInfo, now: () => number = Date.now): () => void {
  fs.mkdirSync(path.dirname(lockDir), { recursive: true });
  const ownerFile = path.join(lockDir, "owner.json");
  const take = () => {
    fs.mkdirSync(lockDir);
    fs.writeFileSync(ownerFile, JSON.stringify(self) + "\n");
    return () => fs.rmSync(lockDir, { recursive: true, force: true });
  };
  try {
    return take();
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
  }
  const takeover = lockDir + ".takeover";
  try {
    fs.mkdirSync(takeover);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
    // A takeover lasts milliseconds; one older than a minute was left by a run that died inside it. It is never removed
    // automatically: two runs removing the same stale mutex could each end up holding one.
    if (now() - fs.statSync(takeover).mtimeMs < 60_000) throw new Error("another mobile-dev-client run is taking the lock; try again");
    throw new Error("a mobile-dev-client run died while taking the lock; with no mobile-dev-client running, remove " + takeover);
  }
  try {
    const owner = readJson(ownerFile) as Owner | undefined;
    if (owner && typeof owner.pid === "number") {
      if (!ownerGone(owner, info(owner.pid))) {
        throw new Error("another mobile-dev-client run holds the lock (pid " + owner.pid + "); wait for it to finish");
      }
    } else if (fs.existsSync(lockDir) && now() - fs.statSync(lockDir).mtimeMs < 10_000) {
      throw new Error("another mobile-dev-client run is taking the lock; try again"); // created, owner not written yet
    }
    fs.rmSync(lockDir, { recursive: true, force: true });
    try {
      return take();
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "EEXIST") throw new Error("another mobile-dev-client run took the lock first; try again");
      throw error;
    }
  } finally {
    fs.rmSync(takeover, { recursive: true, force: true });
  }
}

export type MetroStopDecision = "signal" | "gone" | "refuse";

/** Signal the recorded Metro only while the pid is still that process: same start time, still node. */
export function metroStopDecision(record: MetroRecord, live: ProcessInfo): MetroStopDecision {
  if (!live.alive) return "gone";
  if (live.lstart === null) return "refuse"; // alive but unreadable: never assume it is someone else's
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

export const reverseListed = (listOutput: string, port: number) => reverseState(listOutput, port) === "present";

export type ReverseState = "present" | "absent" | "conflict";

/** --no-rebind: adb refuses instead of replacing a mapping another client made after we listed (no check-then-write race). */
export const reverseAddCommand = (serial: string, port: number) =>
  ["adb", "-s", serial, "reverse", "--no-rebind", "tcp:" + port, "tcp:" + port];

/**
 * After the no-rebind add: added (ours, recorded for --stop), present (another client made the same mapping first: used,
 * never removed by us), conflict (the device port forwards elsewhere) or failed.
 */
export function reverseOutcome(addStatus: number | null, listAfter: string, port: number): "added" | "present" | "conflict" | "failed" {
  if (addStatus === 0) return "added";
  const state = reverseState(listAfter, port);
  return state === "absent" ? "failed" : state;
}

/** adb reverse --list lines are "<transport> tcp:<device port> tcp:<host port>"; the device port taken elsewhere is a conflict. */
export function reverseState(listOutput: string, port: number): ReverseState {
  for (const line of listOutput.split("\n")) {
    const cols = line.trim().split(/\s+/);
    const device = cols.findIndex((c) => c === "tcp:" + port);
    if (device === -1 || device === cols.length - 1) continue;
    return cols[device + 1] === "tcp:" + port ? "present" : "conflict";
  }
  return "absent";
}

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
  readonly reverse: ReverseState | null;
  /** Android: a --build-host to build and fetch from on a miss. */
  readonly remoteBuild: boolean;
}

export type Next =
  | "ready" | "tool-missing" | "bind-pen" | "build" | "fetch" | "build-on-lidge" | "boot-device"
  | "install" | "start-metro" | "port-busy" | "reverse-port";

/** The first thing between this machine and Fast Refresh. */
export function decideNext(p: Probe): { next: Next; tier1Ready: boolean } {
  const next = ((): Next => {
    if (p.missingTools.length > 0) return "tool-missing";
    if (p.platform === "ios" && p.pen !== "ok") return "bind-pen";
    if (!p.cachePresent) return p.platform === "ios" || p.buildHost ? "build" : p.remoteBuild ? "fetch" : "build-on-lidge";
    if (!p.deviceId || !p.deviceBooted) return "boot-device";
    if (p.installed !== "match") return "install";
    if (p.metro === "foreign" || p.metro === "unknown") return "port-busy";
    if (p.metro === "absent") return "start-metro";
    if (p.platform === "android" && p.reverse === "conflict") return "port-busy";
    if (p.platform === "android" && p.reverse === "absent") return "reverse-port";
    return "ready";
  })();
  return { next, tier1Ready: next === "ready" };
}

export type Step =
  | "preflight" | "bind-pen" | "prebuild" | "build" | "cache" | "fetch" | "build-on-lidge" | "boot-device" | "install"
  | "reverse-port" | "start-metro" | "port-busy" | "tool-missing";

/** What --ensure does from a probe, in order. A step that cannot run here ends the plan; any build is preflighted. */
export function planEnsure(p: Probe, prebuild: boolean): Step[] {
  if (p.missingTools.length > 0) return ["tool-missing"];
  const steps: Step[] = [];
  const bind = p.platform === "ios" && p.pen !== "ok";
  const rebuild = !p.cachePresent || bind;
  if (rebuild) {
    if (p.platform === "android" && !p.buildHost) steps.push(p.remoteBuild ? "fetch" : "build-on-lidge");
    else {
      steps.push("preflight");
      if (bind) steps.push("bind-pen");
      if (p.platform === "ios" && (prebuild || bind)) steps.push("prebuild");
      steps.push("build", "cache");
    }
    if (steps.includes("build-on-lidge")) return steps;
  }
  if (p.platform === "android" && p.buildHost && p.deviceId === null) return steps; // lidge builds; devices live on Macs
  if (!p.deviceId || !p.deviceBooted) steps.push("boot-device");
  if (rebuild || p.installed !== "match") steps.push("install");
  if (p.platform === "android" && p.reverse === "conflict") return [...steps, "port-busy"];
  if (p.platform === "android" && p.reverse !== "present") steps.push("reverse-port");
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

/** The build host runs this tool itself (its --ensure builds only, preflight included); the remote shell gets quoted argv. */
export function remoteEnsureCommand(build: BuildHost): string[] {
  const remote = shellJoin(["cd", build.path]) + " && " + shellJoin(["node", "scripts/mobile-dev-client.ts", "--platform", "android", "--ensure"]);
  return ["ssh", "-o", "BatchMode=yes", build.host, remote];
}

/**
 * The build host's --ensure report, accepted only when it built this machine's fingerprint and names its own cache entry
 * for it; returns that entry's folder on the build host.
 */
export function remoteEntryDir(stdout: string, fingerprint: string): string {
  const line = stdout.trim().split("\n").pop() ?? "";
  let report: { ok?: unknown; fingerprint?: unknown; cache?: { dir?: unknown; present?: unknown } };
  try {
    report = JSON.parse(line);
  } catch {
    throw new Error("the build host printed no mobile-dev-client report");
  }
  if (report.fingerprint !== fingerprint) {
    throw new Error("the build host's fingerprint differs from this machine's: check out the same commit there (and pnpm install)");
  }
  const dir = report.cache?.dir;
  const name = "android-" + fingerprint.slice(0, 16);
  if (report.ok !== true || report.cache?.present !== true || typeof dir !== "string" || !/^[A-Za-z0-9_./-]+$/.test(dir) || !dir.endsWith("/.cache/goat2/mobile-dev-client/" + name)) {
    throw new Error("the build host did not report a cache entry for this fingerprint");
  }
  return dir;
}

export function fetchEntryCommand(build: BuildHost, remoteDir: string, localDir: string): string[] {
  return ["scp", "-q", "-r", "-o", "BatchMode=yes", build.host + ":" + remoteDir, localDir];
}

/** A fetched entry goes into the cache only when its meta and APK check out against this machine's fingerprint. */
export function adoptFetchedEntry(fetched: string, finalDir: string, platform: Platform, fingerprint: string, artifactName: string): CacheMeta {
  const meta = verifyCacheEntry({ artifact: path.join(fetched, artifactName), meta: path.join(fetched, "meta.json") }, platform, fingerprint);
  if (!meta) {
    fs.rmSync(fetched, { recursive: true, force: true });
    throw new Error("the fetched entry does not match this fingerprint or its APK checksum; not stored");
  }
  fs.rmSync(finalDir, { recursive: true, force: true });
  fs.renameSync(fetched, finalDir);
  return meta;
}

export function metroCommand(repo: string, cli: string, port: number) {
  return { argv: [process.execPath, cli, "start", "--dev-client", "--port", String(port)], cwd: path.join(repo, "apps", "mobile") };
}

// ---------------------------------------------------------------------------------------------------------------
// Small helpers

export function readText(file: string): string | undefined {
  try {
    return fs.readFileSync(file, "utf8");
  } catch {
    return undefined;
  }
}

export function readJson(file: string): Record<string, any> | undefined {
  const text = readText(file);
  if (text === undefined) return undefined;
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

export function samePath(a: string, b: string): boolean {
  const real = (p: string) => {
    try {
      return fs.realpathSync(p);
    } catch {
      return path.resolve(p);
    }
  };
  return real(a) === real(b);
}

export function lastLines(text: string, n: number): string {
  return text.trim().split("\n").slice(-n).join(" | ");
}

/** treeHash() of a single file, from its sha256 (what adb can report without pulling the APK). */
export const treeHashOfFileDigest = (fileSha256: string) => sha256("f . " + fileSha256);
