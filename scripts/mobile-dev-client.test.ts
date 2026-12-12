// Tests for scripts/mobile-dev-client.ts (PRD Part 12 section 6, fast mobile dev loop). Node built-ins only:
//   node --test scripts/mobile-dev-client.test.ts
// The last test runs the real @expo/fingerprint against apps/mobile and needs pnpm install; the Node-only CI step has
// no node_modules, so it reports that test as skipped there.
import assert from "node:assert/strict";
import * as cp from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  acquireLock,
  adoptFetchedEntry,
  ANDROID_GENERATED_IGNORES,
  androidBuildCommand,
  assertCacheRoot,
  buildEnv,
  CACHE_SCHEMA,
  cachePaths,
  classifyMetro,
  composeFingerprint,
  decideNext,
  devClientUrl,
  type Exec,
  expoFingerprint,
  fetchEntryCommand,
  iosBuildCommand,
  isBuildHost,
  manifestProjectRoot,
  metroCommand,
  metroStopDecision,
  ownerGone,
  PEN_MARKER_SCHEMA,
  pairedHarnessCommand,
  parseArgs,
  parseBuildHost,
  parsePmPath,
  penBindCommand,
  penFrameworkState,
  penMarker,
  penSourceHash,
  pickAdbSerial,
  pickSimulator,
  planEnsure,
  prebuildCommand,
  preflightCommand,
  prebuildNeeded,
  PREBUILD_MARKER_SCHEMA,
  type Probe,
  processInfo,
  pruneCache,
  readState,
  remoteEnsureCommand,
  remoteEntryDir,
  reverseAddCommand,
  reverseListed,
  reverseOutcome,
  reverseState,
  routeLink,
  scrubEnv,
  shellJoin,
  storeCacheEntry,
  treeHash,
  treeHashOfFileDigest,
  validateRoute,
  verifyCacheEntry,
  withMetro,
  writeJsonAtomic,
} from "./mobile-dev-client.ts";
import { SIMULATOR_SIGNING_SETTINGS } from "./mobile-testflight.ts";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const HOME = "/Users/dev";
const temps: string[] = [];
afterEach(() => {
  for (const dir of temps.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

function tempDir(prefix = "mobile-dev-client-"): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  temps.push(dir);
  return dir;
}

function write(root: string, rel: string, text: string | Buffer) {
  const file = path.join(root, rel);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
}

const git = (cwd: string, ...args: string[]) => cp.execFileSync("git", args, { cwd, stdio: "pipe" });

/** A git repo with the Pen paths the bind compiles: Go, an embedded asset, tests, testdata, an ignored file. */
function penRepo(): string {
  const root = tempDir();
  git(root, "init", "-q");
  write(root, ".gitignore", "pen/bin/\n");
  write(root, "pen/go.mod", "module pen\n");
  write(root, "pen/main.go", "package main\n");
  write(root, "pen/main_test.go", "package main\n");
  write(root, "pen/internal/relays/relays.json", "[]\n");
  write(root, "pen/internal/ident/testdata/key.pem", "fixture\n");
  write(root, "pen/bin/pen", "binary\n");
  write(root, "apps/mobile/modules/goat-pen/go/open.go", "package gopen\n");
  write(root, "apps/mobile/modules/goat-pen/go/open_test.go", "package gopen\n");
  write(root, "apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh", "#!/bin/sh\n");
  write(root, "apps/mobile/src/App.tsx", "export const App = () => null;\n");
  git(root, "add", "-A");
  return root;
}

test("parseArgs reads the documented flags and refuses the rest", () => {
  const o = parseArgs(["--platform", "ios"], HOME);
  assert.deepEqual([o.mode, o.port, o.device, o.dryRun, o.keepDevice, o.route], ["check", 8081, "GOAT Dev iPhone", false, false, undefined]);
  const e = parseArgs(["--platform", "android", "--ensure", "--dry-run", "--port", "8082", "--route", "catalog", "--keep-device", "--serial", "emulator-5554"], HOME);
  assert.deepEqual([e.mode, e.dryRun, e.port, e.route, e.keepDevice, e.serial], ["ensure", true, 8082, "dev/components", true, "emulator-5554"]);
  assert.equal(parseArgs(["--platform", "ios", "--stop"], HOME).mode, "stop");
  assert.throws(() => parseArgs([], HOME), /--platform/);
  assert.throws(() => parseArgs(["--platform", "web"], HOME), /--platform/);
  assert.throws(() => parseArgs(["--platform", "ios", "--check", "--ensure"], HOME), /one of/);
  assert.throws(() => parseArgs(["--platform", "ios", "--dry-run"], HOME), /--dry-run goes with --ensure/);
  assert.throws(() => parseArgs(["--platform", "ios", "--port", "99999"], HOME), /port/);
  assert.throws(() => parseArgs(["--platform", "ios", "--port", "80"], HOME), /port/);
  assert.throws(() => parseArgs(["--platform", "ios", "--udid"], HOME), /needs a value/);
  assert.throws(() => parseArgs(["--platform", "ios", "--bogus"], HOME), /unknown option/);
  assert.deepEqual(parseArgs(["--platform", "android", "--build-host", "lidge:~/goat2_lane"], HOME).buildHost, { host: "lidge", path: "~/goat2_lane" });
  assert.throws(() => parseArgs(["--platform", "ios", "--build-host", "lidge:~/x"], HOME), /--build-host is for --platform android/);
});

test("a build host is a plain ssh host and worktree path, and runs this tool itself", () => {
  assert.deepEqual(parseBuildHost("dev@lidge.local:/home/dev/goat2_lane"), { host: "dev@lidge.local", path: "/home/dev/goat2_lane" });
  for (const bad of ["lidge", "lidge:", ":~/x", "-oProxyCommand=x:~/x", "lidge:~/x;rm -rf ~", "lidge:~/x y", "lidge:~/a/../b", "lidge:$(id)"]) {
    assert.throws(() => parseBuildHost(bad), /--build-host/, bad);
  }
  const build = parseBuildHost("lidge:~/goat2_lane");
  assert.deepEqual(remoteEnsureCommand(build), ["ssh", "-o", "BatchMode=yes", "lidge", "cd ~/goat2_lane && node scripts/mobile-dev-client.ts --platform android --ensure"]);
  assert.deepEqual(fetchEntryCommand(build, "/home/dev/.cache/goat2/mobile-dev-client/android-0123456789abcdef", "/local/tmp"), ["scp", "-q", "-r", "-o", "BatchMode=yes", "lidge:/home/dev/.cache/goat2/mobile-dev-client/android-0123456789abcdef", "/local/tmp"]);
});

test("a fetched Android entry is accepted only for this machine's fingerprint and an APK that matches its meta", () => {
  const fingerprint = "0123456789abcdef" + "a".repeat(48);
  const dir = "/home/dev/.cache/goat2/mobile-dev-client/android-0123456789abcdef";
  const report = (over: Record<string, unknown>) => JSON.stringify({ ok: true, fingerprint, cache: { dir, present: true }, ...over });
  assert.equal(remoteEntryDir("building...\n" + report({}), fingerprint), dir);
  assert.throws(() => remoteEntryDir(report({ fingerprint: "f".repeat(64) }), fingerprint), /fingerprint differs/);
  assert.throws(() => remoteEntryDir(report({ ok: false }), fingerprint), /did not report/);
  assert.throws(() => remoteEntryDir(report({ cache: { dir, present: false } }), fingerprint), /did not report/);
  assert.throws(() => remoteEntryDir(report({ cache: { dir: "/etc", present: true } }), fingerprint), /did not report/);
  assert.throws(() => remoteEntryDir(report({ cache: { dir: dir + "; rm -rf ~", present: true } }), fingerprint), /did not report/);
  assert.throws(() => remoteEntryDir("not json", fingerprint), /no mobile-dev-client report/);

  const root = tempDir();
  const final = path.join(root, "android-0123456789abcdef");
  const fetched = (apk: string, meta: Record<string, unknown> = {}) => {
    const tmp = path.join(root, "fetched-" + Math.random().toString(16).slice(2));
    write(tmp, "app-debug.apk", apk);
    write(tmp, "meta.json", JSON.stringify({ schema: CACHE_SCHEMA, platform: "android", variant: "development", fingerprint, commit: "abc", artifactSha256: treeHash(path.join(tmp, "app-debug.apk")), builder: "scripts/android-build.sh assembleDebug", ...meta }));
    return tmp;
  };
  const relabeled = fetched("apk");
  write(relabeled, "app-debug.apk", "another apk"); // bytes no longer match the meta's checksum
  assert.throws(() => adoptFetchedEntry(relabeled, final, "android", fingerprint, "app-debug.apk"), /not stored/);
  assert.equal(fs.existsSync(relabeled), false);
  assert.throws(() => adoptFetchedEntry(fetched("apk", { fingerprint: "f".repeat(64) }), final, "android", fingerprint, "app-debug.apk"), /not stored/);
  assert.throws(() => adoptFetchedEntry(fetched("apk", { variant: "production" }), final, "android", fingerprint, "app-debug.apk"), /not stored/);
  assert.equal(fs.existsSync(final), false);
  const meta = adoptFetchedEntry(fetched("apk"), final, "android", fingerprint, "app-debug.apk");
  assert.equal(meta.fingerprint, fingerprint);
  assert.equal(fs.readFileSync(path.join(final, "app-debug.apk"), "utf8"), "apk");
});

test("routes are plain app paths, never shell text or traversal", () => {
  assert.equal(validateRoute("catalog"), "dev/components");
  assert.equal(validateRoute("/settings/about"), "settings/about");
  for (const bad of ["settings; rm -rf ~", "../etc", "a/../b", "a b", "x`id`", "$(id)", "a|b", "http://evil", "", "a//b", "x".repeat(129)]) {
    assert.throws(() => validateRoute(bad), /--route/, bad);
  }
  assert.equal(routeLink("settings/about"), "goat2-dev://settings/about");
  assert.equal(devClientUrl(8081), "goat2-dev://expo-development-client/?url=" + encodeURIComponent("http://localhost:8081"));
});

test("device runs go through the paired harness with the same device, route and --keep-device", () => {
  const ios = parseArgs(["--platform", "ios", "--route", "catalog", "--keep-device"], HOME);
  assert.deepEqual(pairedHarnessCommand(ios), ["node", "scripts/mobile-paired-e2e.ts", "--platform", "ios", "--device", "GOAT Dev iPhone", "--route", "dev/components", "--keep-device"]);
  assert.deepEqual(pairedHarnessCommand(parseArgs(["--platform", "ios", "--udid", "U-1"], HOME)), ["node", "scripts/mobile-paired-e2e.ts", "--platform", "ios", "--udid", "U-1"]);
  assert.deepEqual(pairedHarnessCommand(parseArgs(["--platform", "android", "--serial", "emulator-5554"], HOME)), ["node", "scripts/mobile-paired-e2e.ts", "--platform", "android", "--serial", "emulator-5554"]);
  assert.equal(shellJoin(pairedHarnessCommand(ios)), "node scripts/mobile-paired-e2e.ts --platform ios --device 'GOAT Dev iPhone' --route dev/components --keep-device");
  assert.equal(shellJoin(["it's"]), "'it'\\''s'");
});

test("spawned tools never inherit the GOAT host's identity, and all build steps share one variant", () => {
  const parent = { PATH: "/bin", HOME, LANG: "en_US.UTF-8", GOAT2_DATA_DIR: HOME + "/.goat2", GOAT2_HOST_TOKEN: "t", GOAT_X: "1", T3CODE_Y: "1", T3_ACP_MCP_Z: "1", ELECTRON_RUN_AS_NODE: "1", APP_VARIANT: "production" };
  assert.deepEqual(Object.keys(scrubEnv(parent)).sort(), ["APP_VARIANT", "HOME", "LANG", "PATH"]);
  const env = buildEnv(parent);
  assert.equal(env.APP_VARIANT, "development");
  assert.equal(env.EXPO_NO_GIT_STATUS, "1");
  assert.equal(env.GOAT2_HOST_TOKEN, undefined);
  assert.equal(env.CI, undefined); // CI=1 turns Metro's watcher (Fast Refresh) off
  const preflight = preflightCommand("/repo", { ...parent, GOAT2_MIN_FREE_GB: "60" });
  assert.deepEqual(preflight.argv, ["bash", "/repo/scripts/disk-preflight.sh"]);
  assert.equal(preflight.env.GOAT2_MIN_FREE_GB, "60");
  assert.equal(preflight.env.GOAT2_HOST_TOKEN, undefined);
  assert.equal(preflight.env.GOAT2_DATA_DIR, undefined);
});

test("cache, state and DerivedData live under ~/.cache/goat2; live data homes are refused", () => {
  const paths = cachePaths(HOME, "ios", "ab".repeat(32), "/repo/a");
  assert.equal(paths.root, HOME + "/.cache/goat2/mobile-dev-client");
  assert.equal(paths.dir, paths.root + "/ios-" + "ab".repeat(8));
  assert.equal(paths.artifact, paths.dir + "/GOAT2Dev.app");
  assert.match(paths.derivedData, /^\/Users\/dev\/\.cache\/goat2\/derived\/mobile-dev-client-[0-9a-f]{12}$/);
  assert.ok(cachePaths(HOME, "android", "cd".repeat(32)).artifact.endsWith("/app-debug.apk"));
  // Per worktree: two checkouts never share Metro state or DerivedData.
  const other = cachePaths(HOME, "ios", "ab".repeat(32), "/repo/b");
  assert.notEqual(other.state, paths.state);
  assert.notEqual(other.derivedData, paths.derivedData);
  assert.equal(other.dir, paths.dir);
  for (const bad of [HOME + "/.goat2", HOME + "/.goat2-dev/x", HOME + "/.goat2-release", "/tmp/x", HOME + "/.cache/other", HOME + "/.cache/goat2"]) {
    assert.throws(() => assertCacheRoot(bad, HOME), /refusing/, bad);
  }
});

test("treeHash covers every byte, name and symlink of an app bundle", () => {
  const root = tempDir();
  write(root, "GOAT2Dev.app/GOAT2Dev", Buffer.from([0, 1, 2]));
  write(root, "GOAT2Dev.app/main.jsbundle", "bundle");
  fs.symlinkSync("GOAT2Dev", path.join(root, "GOAT2Dev.app/link"));
  const app = path.join(root, "GOAT2Dev.app");
  const before = treeHash(app);
  assert.match(before ?? "", /^[0-9a-f]{64}$/);
  assert.equal(treeHash(app), before);
  write(root, "GOAT2Dev.app/main.jsbundle", "bundlE");
  assert.notEqual(treeHash(app), before);
  write(root, "GOAT2Dev.app/main.jsbundle", "bundle");
  fs.renameSync(path.join(app, "main.jsbundle"), path.join(app, "main2.jsbundle"));
  assert.notEqual(treeHash(app), before);
  assert.equal(treeHash(path.join(root, "missing")), null);
  write(root, "app.apk", "apk bytes");
  // What adb shell sha256sum prints for the installed base.apk.
  const digest = crypto.createHash("sha256").update("apk bytes").digest("hex");
  assert.equal(treeHashOfFileDigest(digest), treeHash(path.join(root, "app.apk")));
});

test("the Pen source hash follows the bind's inputs: Go, embeds and new files, but not tests, testdata or ignored files", () => {
  const root = penRepo();
  const hash = () => penSourceHash(root).hash;
  const base = penSourceHash(root);
  assert.equal(base.files, 5);
  assert.equal(hash(), base.hash);
  for (const [rel, moves] of [
    ["pen/main_test.go", false],
    ["pen/internal/ident/testdata/key.pem", false],
    ["pen/bin/pen", false],
    ["apps/mobile/modules/goat-pen/go/open_test.go", false],
    ["apps/mobile/src/App.tsx", false],
    ["pen/main.go", true],
    ["pen/internal/relays/relays.json", true],
    ["apps/mobile/modules/goat-pen/go/open.go", true],
    ["apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh", true],
  ] as const) {
    const before = hash();
    fs.appendFileSync(path.join(root, rel), "// changed\n");
    assert.equal(hash() !== before, moves, rel);
  }
  const before = hash();
  write(root, "pen/internal/new.go", "package internal\n"); // untracked, not ignored
  assert.notEqual(hash(), before);
});

test("the fingerprint moves with every native input and keeps the platform-specific parts apart", () => {
  const base = { platform: "ios" as const, expoHash: "a".repeat(40), penSourceHash: "p".repeat(64), xcodeVersion: "Xcode 27.1 Build version 27A1" };
  const ios = composeFingerprint(base);
  assert.match(ios, /^[0-9a-f]{64}$/);
  assert.equal(composeFingerprint({ ...base }), ios);
  assert.notEqual(composeFingerprint({ ...base, expoHash: "b".repeat(40) }), ios);
  assert.notEqual(composeFingerprint({ ...base, xcodeVersion: "Xcode 27.2" }), ios);
  // iOS: Expo already hashes the bound framework bytes; the Pen sources only decide whether to bind again.
  assert.equal(composeFingerprint({ ...base, penSourceHash: "q".repeat(64) }), ios);
  const android = { ...base, platform: "android" as const };
  assert.notEqual(composeFingerprint(android), ios);
  assert.notEqual(composeFingerprint({ ...android, penSourceHash: "q".repeat(64) }), composeFingerprint(android));
  // Android: lidge builds and a Mac installs, so no local toolchain is part of the key.
  assert.equal(composeFingerprint({ ...android, xcodeVersion: null }), composeFingerprint(android));
  assert.deepEqual(ANDROID_GENERATED_IGNORES, ["modules/goat-pen/android/libs/**/*", "modules/goat-pen/android/.gomobile-tmp/**/*"]);
});

test("the bound Pen framework counts only with this tool's marker for its bytes, the dev channel and the current sources", () => {
  const root = tempDir();
  const vendor = "apps/mobile/modules/goat-pen/ios/Vendor";
  assert.equal(penFrameworkState(root, "src1").status, "missing");
  write(root, vendor + "/GoatPen.xcframework/Info.plist", "plist");
  write(root, vendor + "/GoatPen.xcframework/ios-arm64/GoatPen.framework/GoatPen", Buffer.from([7, 7]));
  write(root, vendor + "/GoatPen.channel", "release\n");
  assert.equal(penFrameworkState(root, "src1").status, "wrong-channel");
  write(root, vendor + "/GoatPen.channel", "dev\n");
  const state = penFrameworkState(root, "src1");
  assert.equal(state.status, "unknown"); // bound by hand: no marker
  const marker = penMarker("src1", state.frameworkSha256 ?? "");
  assert.equal(marker.schema, PEN_MARKER_SCHEMA);
  writeJsonAtomic(path.join(root, vendor, "GoatPen.source.json"), marker);
  assert.equal(penFrameworkState(root, "src1").status, "ok");
  assert.equal(penFrameworkState(root, "src2").status, "stale");
  write(root, vendor + "/GoatPen.xcframework/ios-arm64/GoatPen.framework/GoatPen", Buffer.from([7, 8]));
  assert.equal(penFrameworkState(root, "src1").status, "unknown"); // bytes changed since the marker
});

test("the worktree's generated ios/ is reused only for this variant and fingerprint", () => {
  const root = tempDir();
  assert.equal(prebuildNeeded(root, "f1"), true);
  fs.mkdirSync(path.join(root, "apps/mobile/ios/GOAT2Dev.xcworkspace"), { recursive: true });
  assert.equal(prebuildNeeded(root, "f1"), true); // no marker: another tool or variant made it
  const marker = path.join(root, "apps/mobile/ios/.goat-dev-client.json");
  writeJsonAtomic(marker, { schema: PREBUILD_MARKER_SCHEMA, variant: "preview", fingerprint: "f1" });
  assert.equal(prebuildNeeded(root, "f1"), true);
  writeJsonAtomic(marker, { schema: PREBUILD_MARKER_SCHEMA, variant: "development", fingerprint: "f1" });
  assert.equal(prebuildNeeded(root, "f1"), false);
  assert.equal(prebuildNeeded(root, "f2"), true);
  assert.ok(prebuildCommand("/repo", "/cli").argv.includes("--clean"));
});

test("a cache entry is used only when its meta and artifact match this fingerprint", () => {
  const home = tempDir();
  const fingerprint = "f".repeat(64);
  const paths = cachePaths(home, "ios", fingerprint, "/repo");
  const build = tempDir();
  write(build, "GOAT2Dev.app/GOAT2Dev", "exe");
  const product = path.join(build, "GOAT2Dev.app");
  const meta = { schema: CACHE_SCHEMA, platform: "ios" as const, variant: "development", fingerprint, commit: "abc", artifactSha256: treeHash(product) ?? "", builder: "xcodebuild" };
  storeCacheEntry(paths.dir, product, "GOAT2Dev.app", meta);
  assert.deepEqual(fs.readdirSync(paths.root).filter((n) => n.includes(".tmp-")), []);
  assert.deepEqual(verifyCacheEntry(paths, "ios", fingerprint), meta);
  assert.equal(verifyCacheEntry(paths, "ios", "e".repeat(64)), null);
  assert.equal(verifyCacheEntry(paths, "android", fingerprint), null);
  writeJsonAtomic(paths.meta, { ...meta, variant: "production" });
  assert.equal(verifyCacheEntry(paths, "ios", fingerprint), null);
  writeJsonAtomic(paths.meta, meta);
  write(paths.dir, "GOAT2Dev.app/GOAT2Dev", "tampered");
  assert.equal(verifyCacheEntry(paths, "ios", fingerprint), null);
  assert.throws(() => storeCacheEntry(paths.dir, product, "GOAT2Dev.app", { ...meta, artifactSha256: "0".repeat(64) }), /does not match/);
});

test("pruning keeps the newest entries per platform and the one in use", () => {
  const root = tempDir();
  const names = ["ios-1", "ios-2", "ios-3", "ios-4", "android-1"];
  names.forEach((n, i) => {
    fs.mkdirSync(path.join(root, n));
    fs.utimesSync(path.join(root, n), 1000 + i, 1000 + i);
  });
  const removed = pruneCache(root, "ios", path.join(root, "ios-1"), 3).map((p) => path.basename(p));
  assert.deepEqual(removed, ["ios-2"]);
  assert.deepEqual(fs.readdirSync(root).sort(), ["android-1", "ios-1", "ios-3", "ios-4"]);
});

test("one mutating run at a time; a lock is taken over only from an owner that is gone", () => {
  const lock = path.join(tempDir(), ".lock");
  const alive = { alive: true, lstart: "Sat Dec 12 10:00:00 2026", comm: "node" };
  const dead = { alive: false, lstart: null, comm: null };
  const owner = () => JSON.parse(fs.readFileSync(path.join(lock, "owner.json"), "utf8")).pid;
  acquireLock(lock, { pid: 11, lstart: alive.lstart }, () => alive);
  assert.equal(owner(), 11);
  assert.throws(() => acquireLock(lock, { pid: 12, lstart: "x" }, () => alive), /holds the lock \(pid 11\)/);
  // The owner's pid now belongs to a process started at another time: the owner is gone.
  acquireLock(lock, { pid: 13, lstart: alive.lstart }, () => ({ ...alive, lstart: "Sun Dec 13 09:00:00 2026" }));
  assert.equal(owner(), 13);
  // A second run that also saw pid 11 dead reads the owner again under the takeover mutex and finds 13 alive.
  assert.throws(() => acquireLock(lock, { pid: 14, lstart: "z" }, (pid) => (pid === 11 ? dead : alive)), /holds the lock \(pid 13\)/);
  assert.equal(owner(), 13);
  // While another run holds the takeover mutex, nobody removes the lock. A mutex left by a run that died is never removed
  // automatically (two runs clearing it at once could both take over); the error names it for a person to remove.
  fs.mkdirSync(lock + ".takeover");
  assert.throws(() => acquireLock(lock, { pid: 15, lstart: "w" }, () => dead), /taking the lock/);
  assert.equal(owner(), 13);
  const twoMinutesLater = fs.statSync(lock + ".takeover").mtimeMs + 120_000;
  assert.throws(() => acquireLock(lock, { pid: 15, lstart: "w" }, () => dead, () => twoMinutesLater), /died while taking the lock; .*remove .*\.lock\.takeover/);
  assert.equal(owner(), 13);
  assert.equal(fs.existsSync(lock + ".takeover"), true);
  fs.rmdirSync(lock + ".takeover");
  const release = acquireLock(lock, { pid: 15, lstart: "w" }, () => dead);
  assert.equal(owner(), 15);
  assert.equal(fs.existsSync(lock + ".takeover"), false);
  release();
  assert.equal(fs.existsSync(lock), false);
});

test("an owner is gone only when provably gone: a live pid whose start time cannot be read stays an owner", () => {
  const owner = { pid: 11, lstart: "Sat Dec 12 10:00:00 2026" };
  assert.equal(ownerGone(owner, { alive: false, lstart: null, comm: null }), true);
  assert.equal(ownerGone(owner, { alive: true, lstart: "Sun Dec 13 09:00:00 2026", comm: "node" }), true);
  assert.equal(ownerGone(owner, { alive: true, lstart: owner.lstart, comm: "node" }), false);
  assert.equal(ownerGone(owner, { alive: true, lstart: null, comm: null }), false);
  assert.equal(ownerGone({ pid: 11, lstart: null }, { alive: true, lstart: "x", comm: "node" }), false);
});

test("--stop signals Metro only while the recorded pid is still that node process", () => {
  const record = { pid: 42, lstart: "Sat Dec 12 17:46:32 2026", port: 8081, projectRoot: "/repo/apps/mobile" };
  assert.equal(metroStopDecision(record, { alive: true, lstart: record.lstart, comm: "node" }), "signal");
  assert.equal(metroStopDecision(record, { alive: false, lstart: null, comm: null }), "gone");
  assert.equal(metroStopDecision(record, { alive: true, lstart: "Sun Dec 13 01:00:00 2026", comm: "node" }), "gone");
  assert.equal(metroStopDecision(record, { alive: true, lstart: record.lstart, comm: "Xcode" }), "refuse");
  assert.equal(metroStopDecision(record, { alive: true, lstart: null, comm: null }), "refuse");
});

test("processInfo reads start time and executable name, never arguments", () => {
  const seen: string[][] = [];
  const exec: Exec = (argv) => {
    seen.push([...argv]);
    return { status: 0, stdout: "Sat Dec 12 17:46:32 2026     /usr/local/bin/node\n", stderr: "" };
  };
  assert.deepEqual(processInfo(42, exec), { alive: true, lstart: "Sat Dec 12 17:46:32 2026", comm: "node" });
  assert.deepEqual(seen, [["ps", "-o", "lstart=,comm=", "-p", "42"]]);
  assert.deepEqual(processInfo(42, () => ({ status: 1, stdout: "", stderr: "" })), { alive: false, lstart: null, comm: null });
});

test("Metro counts as ours only when its dev manifest names this checkout", () => {
  const manifest = JSON.stringify({ extra: { expoClient: { _internal: { projectRoot: "/repo/a/apps/mobile" } } } });
  assert.equal(manifestProjectRoot(manifest), "/repo/a/apps/mobile");
  assert.equal(manifestProjectRoot("not json"), null);
  assert.equal(manifestProjectRoot(JSON.stringify({ extra: {} })), null);
  const running = "packager-status:running";
  assert.equal(classifyMetro({ statusText: running, portInUse: true, projectRoot: "/repo/a/apps/mobile", expectedRoot: "/repo/a/apps/mobile" }), "ours");
  assert.equal(classifyMetro({ statusText: running, portInUse: true, projectRoot: "/repo/b/apps/mobile", expectedRoot: "/repo/a/apps/mobile" }), "foreign");
  assert.equal(classifyMetro({ statusText: running, portInUse: true, projectRoot: null, expectedRoot: "/repo/a/apps/mobile" }), "unknown");
  assert.equal(classifyMetro({ statusText: "hello", portInUse: true, projectRoot: null, expectedRoot: "/x" }), "foreign");
  assert.equal(classifyMetro({ statusText: null, portInUse: true, projectRoot: null, expectedRoot: "/x" }), "foreign");
  assert.equal(classifyMetro({ statusText: null, portInUse: false, projectRoot: null, expectedRoot: "/x" }), "absent");
});

test("device output parsing picks the shared device and reads the installed app back from it", () => {
  const sims = JSON.stringify({ devices: {
    "com.apple.CoreSimulator.SimRuntime.iOS-27-0": [
      { udid: "U-OLD", name: "GOAT Dev iPhone", state: "Shutdown", isAvailable: false },
      { udid: "U-1", name: "GOAT Dev iPhone", state: "Shutdown", isAvailable: true },
      { udid: "U-2", name: "iPhone 17e", state: "Booted", isAvailable: true },
    ],
  } });
  assert.equal(pickSimulator(sims, { device: "GOAT Dev iPhone" })?.udid, "U-1");
  assert.equal(pickSimulator(sims, { device: "x", udid: "U-2" })?.state, "Booted");
  assert.equal(pickSimulator(sims, { device: "Missing" }), null);
  const adb = "List of devices attached\nemulator-5554\tdevice\nemulator-5556\toffline\n";
  assert.deepEqual(pickAdbSerial(adb, undefined), { serial: "emulator-5554" });
  assert.deepEqual(pickAdbSerial(adb, "emulator-5556"), { serial: null });
  assert.match(pickAdbSerial(adb + "R5CT\tdevice\n", undefined).error ?? "", /--serial/);
  assert.equal(parsePmPath("package:/data/app/~~x/si.goat.goat2.mobile.dev-1/base.apk\n"), "/data/app/~~x/si.goat.goat2.mobile.dev-1/base.apk");
  assert.equal(parsePmPath("package:/a/base.apk\npackage:/a/split_config.arm64_v8a.apk\n"), null);
  assert.equal(parsePmPath(""), null);
  assert.equal(reverseListed("UsbFfs tcp:8081 tcp:8081\n", 8081), true);
  assert.equal(reverseListed("UsbFfs tcp:18081 tcp:18081\n", 8081), false);
  assert.equal(reverseState("UsbFfs tcp:8081 tcp:8081\n", 8081), "present");
  assert.equal(reverseState("UsbFfs tcp:18081 tcp:8081\n", 8081), "absent"); // another device port to our host port
  assert.equal(reverseState("UsbFfs tcp:8081 tcp:9090\n", 8081), "conflict"); // our device port taken by another session
  assert.equal(reverseState("", 8081), "absent");
  // Adding never replaces a mapping: adb --no-rebind refuses, and the list read afterwards says why.
  assert.deepEqual(reverseAddCommand("emulator-5554", 8081), ["adb", "-s", "emulator-5554", "reverse", "--no-rebind", "tcp:8081", "tcp:8081"]);
  assert.equal(reverseOutcome(0, "", 8081), "added");
  assert.equal(reverseOutcome(1, "UsbFfs tcp:8081 tcp:8081\n", 8081), "present");
  assert.equal(reverseOutcome(1, "UsbFfs tcp:8081 tcp:9090\n", 8081), "conflict");
  assert.equal(reverseOutcome(1, "", 8081), "failed");
  assert.equal(reverseOutcome(null, "", 8081), "failed");
});

const ready: Probe = {
  platform: "ios",
  missingTools: [],
  pen: "ok",
  cachePresent: true,
  buildHost: false,
  deviceId: "U-1",
  deviceBooted: true,
  installed: "match",
  metro: "ours",
  reverse: null,
  remoteBuild: false,
};

test("decideNext names the first thing between this machine and Fast Refresh", () => {
  assert.deepEqual(decideNext(ready), { next: "ready", tier1Ready: true });
  const table: Array<[Partial<Probe>, string]> = [
    [{ missingTools: ["Xcode (xcodebuild)"] }, "tool-missing"],
    [{ pen: "stale" }, "bind-pen"],
    [{ pen: "unknown" }, "bind-pen"],
    [{ pen: "wrong-channel" }, "bind-pen"],
    [{ cachePresent: false }, "build"],
    [{ deviceId: null, deviceBooted: false }, "boot-device"],
    [{ deviceBooted: false }, "boot-device"],
    [{ installed: "mismatch" }, "install"],
    [{ installed: "unknown" }, "install"],
    [{ installed: "absent" }, "install"],
    [{ metro: "foreign" }, "port-busy"],
    [{ metro: "unknown" }, "port-busy"],
    [{ metro: "absent" }, "start-metro"],
    [{ platform: "android", pen: null, cachePresent: false }, "build-on-lidge"],
    [{ platform: "android", pen: null, cachePresent: false, remoteBuild: true }, "fetch"],
    [{ platform: "android", pen: null, cachePresent: false, buildHost: true }, "build"],
    [{ platform: "android", pen: null, reverse: "absent" }, "reverse-port"],
    [{ platform: "android", pen: null, reverse: "conflict" }, "port-busy"],
  ];
  for (const [change, next] of table) {
    const d = decideNext({ ...ready, ...change });
    assert.equal(d.next, next, JSON.stringify(change));
    assert.equal(d.tier1Ready, false);
  }
});

test("planEnsure builds only on a miss, preflights every build and never passes a step this machine cannot take", () => {
  assert.deepEqual(planEnsure(ready, false), []);
  const cold: Probe = { ...ready, pen: "missing", cachePresent: false, deviceBooted: false, installed: "unknown", metro: "absent" };
  assert.deepEqual(planEnsure(cold, true), ["preflight", "bind-pen", "prebuild", "build", "cache", "boot-device", "install", "start-metro"]);
  // A Swift edit: new fingerprint, same generated project marker check decides about prebuild.
  assert.deepEqual(planEnsure({ ...ready, cachePresent: false, installed: "unknown" }, false), ["preflight", "build", "cache", "install"]);
  assert.deepEqual(planEnsure({ ...ready, installed: "mismatch" }, false), ["install"]);
  assert.deepEqual(planEnsure({ ...ready, metro: "foreign" }, false), ["port-busy"]);
  assert.deepEqual(planEnsure({ ...ready, missingTools: ["simctl"], cachePresent: false }, true), ["tool-missing"]);
  const android: Probe = { ...ready, platform: "android", pen: null, reverse: "absent" };
  assert.deepEqual(planEnsure({ ...android, cachePresent: false }, false), ["build-on-lidge"]);
  assert.deepEqual(planEnsure({ ...android, cachePresent: false, remoteBuild: true, installed: "unknown", metro: "absent" }, false), ["fetch", "install", "reverse-port", "start-metro"]);
  assert.deepEqual(planEnsure({ ...android, cachePresent: false, buildHost: true, deviceId: null, deviceBooted: false }, false), ["preflight", "build", "cache"]);
  assert.deepEqual(planEnsure({ ...android, installed: "absent", metro: "absent" }, false), ["install", "reverse-port", "start-metro"]);
  assert.deepEqual(planEnsure({ ...android, reverse: "conflict", metro: "absent" }, false), ["port-busy"]);
  for (const plan of [planEnsure(cold, true), planEnsure({ ...android, cachePresent: false, buildHost: true, deviceId: null }, false)]) {
    const firstBuild = plan.findIndex((s) => s === "bind-pen" || s === "prebuild" || s === "build");
    assert.ok(firstBuild > plan.indexOf("preflight") && plan.indexOf("preflight") >= 0, plan.join(","));
  }
});

test("build, bind and Metro commands: Debug simulator build with ad hoc signing, dev Pen channel, no shell, watcher on", () => {
  const ios = iosBuildCommand("/repo", HOME + "/.cache/goat2/derived/mobile-dev-client-abc", "arm64");
  assert.equal(ios.argv[0], "xcodebuild");
  for (const [flag, value] of [["-configuration", "Debug"], ["-sdk", "iphonesimulator"], ["-workspace", "ios/GOAT2Dev.xcworkspace"], ["-scheme", "GOAT2Dev"], ["-derivedDataPath", HOME + "/.cache/goat2/derived/mobile-dev-client-abc"]]) {
    assert.equal(ios.argv[ios.argv.indexOf(flag) + 1], value, flag);
  }
  for (const setting of SIMULATOR_SIGNING_SETTINGS) assert.ok(ios.argv.includes(setting), setting);
  assert.ok(ios.argv.includes("ARCHS=arm64"));
  assert.ok(!ios.argv.includes("clean"));
  assert.equal(ios.cwd, "/repo/apps/mobile");
  assert.equal(ios.product, HOME + "/.cache/goat2/derived/mobile-dev-client-abc/Build/Products/Debug-iphonesimulator/GOAT2Dev.app");
  assert.deepEqual(penBindCommand("/repo"), { argv: ["sh", "/repo/apps/mobile/modules/goat-pen/scripts/build-pen-mobile.sh", "ios"], env: { PEN_CHANNEL: "dev" } });
  assert.deepEqual(androidBuildCommand("/repo").env, { PEN_CHANNEL: "dev", APP_VARIANT: "development" });
  const metro = metroCommand("/repo", "/cli", 8082);
  assert.deepEqual(metro.argv.slice(1), ["/cli", "start", "--dev-client", "--port", "8082"]);
  assert.equal(metro.cwd, "/repo/apps/mobile");
  for (const [host, ok] of [["lidge", true], ["lidge.local", true], ["lidge-2", true], ["lidgeai3", true], ["macbookair", false], ["notlidge", false]] as const) {
    assert.equal(isBuildHost(host), ok, host);
  }
});

test("state keeps one Metro per port and is written atomically; an unreadable state starts empty", () => {
  const dir = tempDir();
  const file = path.join(dir, "state.json");
  assert.deepEqual(readState(file), { schema: "goat.mobile-dev-client.state.v1", metros: [], reverses: [] });
  const m8081 = { pid: 1, lstart: "a", port: 8081, projectRoot: "/r" };
  const m8082 = { pid: 2, lstart: "b", port: 8082, projectRoot: "/r" };
  let state = withMetro(withMetro(readState(file), m8081), m8082);
  state = withMetro(state, { ...m8081, pid: 3 });
  assert.deepEqual(state.metros.map((m) => [m.port, m.pid]), [[8082, 2], [8081, 3]]);
  writeJsonAtomic(file, { ...state, reverses: [{ serial: "emulator-5554", port: 8081 }] });
  assert.deepEqual(fs.readdirSync(dir), ["state.json"]);
  assert.deepEqual(readState(file).metros.length, 2);
  assert.deepEqual(readState(file).reverses, [{ serial: "emulator-5554", port: 8081 }]);
  fs.writeFileSync(file, "{");
  assert.deepEqual(readState(file), { schema: "goat.mobile-dev-client.state.v1", metros: [], reverses: [] });
});

const expoResolvable = (() => {
  try {
    createRequire(path.join(REPO, "apps", "mobile", "package.json")).resolve("expo/package.json");
    return true;
  } catch {
    return false;
  }
})();

test(
  "the real Expo fingerprint of apps/mobile is stable, covers native code and leaves app .tsx to Fast Refresh",
  { skip: expoResolvable ? false : "needs pnpm install (apps/mobile node_modules); the Node-only CI step has none", timeout: 300_000 },
  async () => {
    const first = expoFingerprint(REPO, "ios", process.env);
    assert.match(first, /^[0-9a-f]{40}$/);
    assert.equal(expoFingerprint(REPO, "ios", process.env), first);
    assert.notEqual(expoFingerprint(REPO, "android", process.env), first);
    // What Expo hashes, from its own debug sources, under the same environment the CLI uses.
    const appRoot = path.join(REPO, "apps", "mobile");
    const fingerprint = createRequire(createRequire(path.join(appRoot, "package.json")).resolve("expo/package.json"))("@expo/fingerprint");
    const saved = process.env.APP_VARIANT;
    process.env.APP_VARIANT = "development";
    try {
      const result = await fingerprint.createFingerprintAsync(appRoot, { platforms: ["ios"], debug: true, silent: true });
      const sources: Array<{ type: string; filePath?: string; id?: string }> = result.sources;
      const covered = sources.filter((s) => s.filePath).map((s) => s.filePath as string);
      assert.ok(covered.includes("modules/goat-pen"), "local Pen module (and its bound Vendor framework)");
      assert.ok(covered.some((p) => p.startsWith("plugins/")), "config plugins");
      assert.ok(covered.some((p) => p.includes("node_modules/expo-dev-client")), "resolved native dependencies");
      assert.ok(sources.some((s) => s.id === "expoConfig"), "the evaluated app config");
      const tsx = cp.execFileSync("git", ["-C", REPO, "ls-files", "apps/mobile/src/*.tsx"], { encoding: "utf8" }).split("\n").filter(Boolean).map((f) => f.slice("apps/mobile/".length));
      assert.ok(tsx.length > 100);
      const hashed = (file: string) => covered.some((p) => file === p || file.startsWith(p + "/"));
      assert.deepEqual(tsx.filter(hashed), []);
    } finally {
      if (saved === undefined) delete process.env.APP_VARIANT;
      else process.env.APP_VARIANT = saved;
    }
  },
);
