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
//   --build-host <host>:<path>  Android: build on lidge (that worktree, same commit) over ssh and fetch the entry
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
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { GOAT_PEN_RS_BUILD, goatPenRsLinkState } from "./lib/mobile-goat-pen-rs.ts";

// Relative path: the Node-only CI step runs this with bare Node and no node_modules.
import {
  STATUS_SCHEMA,
  CACHE_SCHEMA,
  PREBUILD_MARKER_SCHEMA,
  STATE_SCHEMA,
  REPO,
  DEV,
  DEFAULT_PORT,
  ANDROID_AVD,
  VARIANT,
  PEN_VENDOR,
  ANDROID_GENERATED_IGNORES,
  type Platform,
  type Options,
  parseArgs,
  routeLink,
  shellJoin,
  devClientUrl,
  pairedHarnessCommand,
  scrubEnv,
  buildEnv,
  preflightCommand,
  cachePaths,
  treeHash,
  type Exec,
  realExec,
  penSourceHash,
  type FingerprintInputs,
  composeFingerprint,
  penFrameworkState,
  penMarker,
  prebuildNeeded,
  type CacheMeta,
  verifyCacheEntry,
  storeCacheEntry,
  pruneCache,
  type MetroRecord,
  type ReverseRecord,
  readState,
  withMetro,
  writeJsonAtomic,
  processInfo,
  acquireLock,
  metroStopDecision,
  type MetroState,
  classifyMetro,
  manifestProjectRoot,
  pickSimulator,
  pickAdbSerial,
  parsePmPath,
  reverseListed,
  reverseAddCommand,
  reverseOutcome,
  type ReverseState,
  reverseState,
  type Installed,
  type Probe,
  type Next,
  decideNext,
  type Step,
  planEnsure,
  expoCli,
  prebuildCommand,
  iosBuildCommand,
  penBindCommand,
  androidBuildCommand,
  isBuildHost,
  remoteEnsureCommand,
  remoteEntryDir,
  fetchEntryCommand,
  adoptFetchedEntry,
  metroCommand,
  lastLines,
  treeHashOfFileDigest,
} from "./lib/mobile-dev-client.ts";

export * from "./lib/mobile-dev-client.ts";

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
  let reverse: ReverseState | null = null;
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
        reverse = reverseState(exec(["adb", "-s", picked.serial, "reverse", "--list"]).stdout, opts.port);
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
    remoteBuild: opts.buildHost !== undefined,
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
      pid: state.metros.find((m) => m.port === opts.port)?.pid ?? null,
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
      return "Android builds run only on lidge: pass --build-host <ssh-host>:<worktree> (a checkout of this commit there) and --ensure builds it there and fetches it.";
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
  let preflighted = false;
  for (const step of plan) {
    switch (step) {
      case "tool-missing":
        return fail("missing tools: " + snap.probe.missingTools.join(", "));
      case "port-busy":
        return fail("port " + opts.port + " is held by another process or another checkout's Metro");
      case "build-on-lidge":
        return fail("no cached Android dev client for this fingerprint; Android builds run only on lidge (pass --build-host)");
      case "preflight": {
        const cmd = preflightCommand(repo, ctx.env);
        const r = exec(cmd.argv, { cwd: repo, env: cmd.env, stream: true });
        if (r.status !== 0) return fail("disk-preflight.sh refused the build (free space below the floor); see its message above");
        preflighted = true;
        break;
      }
      case "fetch": {
        const build = opts.buildHost;
        if (!build) return fail("no --build-host to fetch from");
        log("building on " + build.host + " (it preflights and builds only on a miss) ...");
        const remote = exec(remoteEnsureCommand(build), { cwd: repo, env: scrubEnv(ctx.env), timeoutMs: 3_600_000 });
        if (remote.status !== 0) return fail("the build host's --ensure failed (exit " + remote.status + "): " + lastLines(remote.stderr, 3));
        const remoteDir = remoteEntryDir(remote.stdout, snap.fingerprint);
        const fetched = snap.paths.dir + ".tmp-" + process.pid;
        fs.rmSync(fetched, { recursive: true, force: true });
        fs.mkdirSync(path.dirname(fetched), { recursive: true });
        const copy = exec(fetchEntryCommand(build, remoteDir, fetched), { cwd: repo, env: scrubEnv(ctx.env), timeoutMs: 1_800_000 });
        if (copy.status !== 0) {
          fs.rmSync(fetched, { recursive: true, force: true });
          return fail("copying the entry from the build host failed: " + lastLines(copy.stderr, 3));
        }
        adoptFetchedEntry(fetched, snap.paths.dir, "android", snap.fingerprint, path.basename(snap.paths.artifact));
        pruneCache(snap.paths.root, opts.platform, snap.paths.dir);
        snap = await snapshot(ctx);
        break;
      }
      case "bind-pen": {
        if (!preflighted) return fail("a build step was planned without the disk preflight");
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
        if (!preflighted) return fail("a build step was planned without the disk preflight");
        // Every build links goat-pen-rs (mobile Pen L3-A): artifacts that do not match the sources are built first, and
        // the prebuild fails when this Mac cannot build them. They are local module files, so they feed the fingerprint.
        if (!goatPenRsLinkState.artifactState("ios").ready) {
          run([GOAT_PEN_RS_BUILD, "ios"], { timeoutMs: 3_600_000 });
          snap = await snapshot(ctx);
        }
        if (!prebuildNeeded(repo, snap.fingerprint)) break;
        const cmd = prebuildCommand(repo, expoCli(repo));
        run(cmd.argv, { cwd: cmd.cwd, timeoutMs: 1_800_000 });
        writeJsonAtomic(path.join(repo, "apps", "mobile", "ios", ".goat-dev-client.json"), { schema: PREBUILD_MARKER_SCHEMA, variant: VARIANT, fingerprint: snap.fingerprint });
        break;
      }
      case "build": {
        if (!preflighted) return fail("a build step was planned without the disk preflight");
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
        const current = reverseState(exec(["adb", "-s", snap.device.id, "reverse", "--list"]).stdout, opts.port);
        if (current === "conflict") return fail("device port " + opts.port + " already forwards to another host port; pass --port");
        if (current === "absent") {
          const add = exec(reverseAddCommand(snap.device.id, opts.port));
          const outcome = reverseOutcome(add.status, exec(["adb", "-s", snap.device.id, "reverse", "--list"]).stdout, opts.port);
          if (outcome === "conflict") return fail("device port " + opts.port + " was just taken by another adb client; pass --port");
          if (outcome === "failed") return fail("adb reverse failed: " + lastLines(add.stderr, 2));
          if (outcome === "added") {
            const state = readState(snap.paths.state);
            writeJsonAtomic(snap.paths.state, { ...state, reverses: [...state.reverses, { serial: snap.device.id, port: opts.port }] });
          }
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
  writeJsonAtomic(paths.state, withMetro(readState(paths.state), record));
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
  const keptMetros: MetroRecord[] = [];
  const metros: Array<{ pid: number; port: number; decision: string }> = [];
  for (const metro of state.metros) {
    const decision = metroStopDecision(metro, processInfo(metro.pid, exec));
    metros.push({ pid: metro.pid, port: metro.port, decision });
    if (decision === "refuse") {
      keptMetros.push(metro);
      continue;
    }
    if (decision === "signal") {
      process.kill(-metro.pid, "SIGTERM");
      for (let i = 0; i < 20 && processInfo(metro.pid, exec).alive; i++) await delay(500);
      if (processInfo(metro.pid, exec).alive) process.kill(-metro.pid, "SIGKILL");
    }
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
  writeJsonAtomic(paths.state, { schema: STATE_SCHEMA, metros: keptMetros, reverses: kept });
  return {
    schema: STATUS_SCHEMA,
    platform: opts.platform,
    mode: "stop",
    metros,
    reversesRemoved: removed,
    devices: "left running: at the end of the task run xcrun simctl shutdown all / quit the emulator (AGENTS.md section 8)",
    ok: keptMetros.length === 0,
  };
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
