import type { HostStopResult } from "../hostSupervisorContract.ts";
import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdir, mkdtemp, readdir, realpath, rm, stat, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { createDesktopUpdaterBackend, type CreateDesktopUpdaterBackendOptions, type DesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import { claimStagingDir, sweepUpdateLeftovers } from "./updateLeftovers.ts";
import { makeFakeInPlaceDeps, type FakeInPlaceDeps, type FakeInPlaceOptions } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture } from "../test-fixtures/updaterBackendTestkit.ts";

// One install at a time, and nothing an update attempt left on disk outlives the next start: no disk image still
// attached from the update cache or a staging folder, no orphaned staging folder, no old downloads in the cache.

const tempDirs: string[] = [];
afterEach(async () => {
  while (tempDirs.length > 0) await rm(tempDirs.pop() as string, { recursive: true, force: true });
});

async function makeTempDir(): Promise<string> {
  const dir = await realpath(await mkdtemp(join(tmpdir(), "goat2-updater-leftovers-")));
  tempDirs.push(dir);
  return dir;
}

async function exists(path: string): Promise<boolean> {
  return stat(path).then(
    () => true,
    () => false,
  );
}

async function until(condition: () => boolean, what: string): Promise<void> {
  for (let i = 0; i < 2000; i++) {
    if (condition()) return;
    await new Promise((resolveTick) => setTimeout(resolveTick, 5)); // discipline-allow: test-fixed-sleep bounded poll for a condition (up to 10 s), never a fixed wait before a read
  }
  assert.fail("timed out waiting for " + what);
}

/** Lets every pending promise continuation and I/O callback run once more. */
async function settleEventLoop(turns = 20): Promise<void> {
  for (let i = 0; i < turns; i++) await new Promise((resolveTurn) => setImmediate(resolveTurn));
}

interface Harness {
  readonly dir: string;
  readonly updatesDir: string;
  readonly cacheDir: string;
  readonly backend: DesktopUpdaterBackend;
  readonly inPlace: FakeInPlaceDeps;
  quitCalls(): number;
}

async function macHarness(
  fakeOptions: (paths: { readonly dir: string; readonly updatesDir: string; readonly cacheDir: string }) => FakeInPlaceOptions = () => ({}),
  platform: NodeJS.Platform = "darwin",
  options: Partial<Pick<CreateDesktopUpdaterBackendOptions, "hostHandoff" | "hostCore" | "rendererRestart" | "hostProcessId" | "runningWork" | "autoDownload" | "hasLiveWindow" | "openVerifiedArtifact" | "ipcMain" | "awayRecheckMs" | "quitLimit" | "updateWindowDate">> = {},
  fileName = "goat2-1.2.0-arm64.dmg",
): Promise<Harness> {
  const dir = await makeTempDir();
  const appDir = join(dir, "GOAT 2.app");
  await mkdir(join(appDir, "Contents", "MacOS"), { recursive: true });
  await writeFile(join(appDir, "Contents", "Info.plist"), "<plist>1.0.0</plist>");
  const execPath = join(appDir, "Contents", "MacOS", "GOAT 2");
  await writeFile(execPath, "binary-1.0.0");
  const userDataDir = join(dir, "userData");
  const updatesDir = join(userDataDir, "updates");
  const cacheDir = join(updatesDir, "cache");
  await mkdir(cacheDir, { recursive: true });
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const fixture = makeSignedFixture(Buffer.from("signed-macos-dmg-release-payload"), {
    version: "1.2.0",
    fileName,
    signWith: privateKey,
  });
  const inPlace = makeFakeInPlaceDeps({ appName: "GOAT 2.app", ...fakeOptions({ dir, updatesDir, cacheDir }) });
  let quitCalls = 0;
  const backend = createDesktopUpdaterBackend({
    inPlaceUpdateDeps: inPlace,
    processId: 4242,
    appVersion: "1.0.0",
    isPackaged: false,
    isDevChannel: false,
    userDataDir,
    execPath,
    platform,
    arch: "arm64",
    env: {
      GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
      GOAT2_RELEASE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "pem" }).toString(),
    },
    fetch: fixture.fetch,
    runningWork: makeIdleWork(),
    ipcMain: new FakeIpcMain(),
    isTrustedInvoke: () => true,
    getBroadcastTargets: () => [],
    askInstall: async () => "now",
    openVerifiedArtifact: async () => "",
    quitApp: () => {
      quitCalls += 1;
    },
    autoDownload: false,
    ...options,
  });
  return { dir, updatesDir, cacheDir, backend, inPlace, quitCalls: () => quitCalls };
}

const attaches = (inPlace: FakeInPlaceDeps) => inPlace.calls.filter((c) => c.file === "hdiutil" && c.args[0] === "attach").length;

const host = { pid: 1717, instance: "original" };
const busyWork = { count: () => 2, refresh: async () => 2, subscribe: () => () => {} };
type HostHandoff = NonNullable<CreateDesktopUpdaterBackendOptions["hostHandoff"]>;
const handoff = (over: Partial<HostHandoff> = {}): HostHandoff => ({
  currentPid: () => host.pid,
  compatible: async () => host,
  release: async () => assert.fail("nothing to keep"),
  stop: async () => ({ kind: "stopped" }),
  resume: async () => {},
  ...over,
});

describe("app-only restart across releases", () => {
  for (const scenario of ["compatible", "incompatible", "host-changed", "release-failed"] as const) {
    it(scenario, async () => {
      let probes = 0;
      let releases = 0;
      const h = await macHarness(undefined, "darwin", {
        autoDownload: true,
        hasLiveWindow: () => true,
        runningWork: busyWork,
        hostProcessId: () => host.pid,
        hostHandoff: handoff({
          compatible: async (_path, version) => {
            assert.equal(version, "1.2.0");
            probes++;
            if (scenario === "incompatible") return null;
            return scenario === "host-changed" && probes > 2 ? { ...host, instance: "different" } : host;
          },
          release: async (target) => {
            assert.deepEqual(target, host);
            releases++;
            return scenario !== "release-failed";
          },
          stop: async () => assert.fail("the kept host must never be stopped"),
        }),
      });
      try {
        h.backend.configure();
        await h.backend.updates.check();
        assert.equal(h.backend.updates.getState().installPolicy, "install-on-quit");
        assert.equal(h.backend.updates.getState().status, "ready");
        const asked = await h.backend.updates.install();
        assert.equal(asked.state.status, "restarting_confirm_active");
        assert.equal(asked.state.restart?.uiOnlyAvailable, scenario !== "incompatible");
        assert.equal(h.quitCalls(), 0);
        assert.equal(h.inPlace.spawns.length, 0, "nothing is handed off before the answer");
        const result = await h.backend.updates.install({ mode: "ui-only" });
        assert.equal(result.completed, scenario === "compatible");
        assert.equal(h.quitCalls(), scenario === "compatible" ? 1 : 0);
        assert.equal(h.inPlace.spawns.length, scenario === "compatible" || scenario === "release-failed" ? 1 : 0);
        assert.equal(releases, scenario === "compatible" || scenario === "release-failed" ? 1 : 0);
        if (scenario === "compatible") {
          assert.deepEqual(h.backend.preservedHost(), host);
          assert.equal(h.inPlace.spawns[0]?.args[16], "", "the helper only waits for Electron");
        } else if (scenario === "incompatible") {
          assert.equal(result.state.status, "restarting_confirm_active");
        } else {
          assert.equal(result.state.errorContext, "install");
          assert.equal(h.backend.preservedHost(), null);
          if (scenario === "release-failed") {
            assert.equal(await exists(h.inPlace.spawns[0]!.args[15]!), true, "failed post-handoff release cancels the armed helper");
          }
        }
      } finally { h.backend.dispose(); }
    });
  }
});

describe("full update of app and host", () => {
  it("stops the host with force only after the person agreed, and keeps none", async () => {
    const stops: unknown[] = [];
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true, hasLiveWindow: () => true, runningWork: busyWork,
      hostHandoff: handoff({ stop: async (version, force) => { stops.push([version, force]); return { kind: "stopped" }; } }),
    });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      await h.backend.updates.install();
      assert.deepEqual(stops, []);
      assert.equal((await h.backend.updates.install({ mode: "force" })).completed, true);
      assert.deepEqual(stops, [["1.2.0", true]]);
      assert.equal(h.backend.preservedHost(), null);
      assert.equal(h.quitCalls(), 1);
    } finally { h.backend.dispose(); }
  });

  it("an idle update stops a compatible host instead of keeping it", async () => {
    const stops: unknown[] = [];
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true,
      hostHandoff: handoff({
        compatible: async () => assert.fail("an idle update never asks to keep the host"),
        stop: async (version, force) => { stops.push([version, force]); return { kind: "stopped" }; },
      }),
    });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      assert.equal((await h.backend.updates.install()).completed, true);
      assert.deepEqual(stops, [["1.2.0", false]]);
      assert.equal(h.backend.preservedHost(), null);
    } finally { h.backend.dispose(); }
  });

  it("a host that cannot be stopped keeps the app open and says why", async () => {
    let resumed = 0;
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true, hasLiveWindow: () => true, runningWork: busyWork,
      hostHandoff: handoff({
        stop: async () => ({ kind: "refused", reason: "another GOAT 2 app started it." }),
        resume: async () => { resumed += 1; },
      }),
    });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      await h.backend.updates.install();
      const { state } = await h.backend.updates.install({ mode: "force" });
      assert.equal(h.quitCalls(), 0);
      assert.equal(h.backend.isQuittingForUpdate(), false);
      assert.match(state.message ?? "", /another GOAT 2 app started it/);
      assert.equal(await exists(h.inPlace.spawns[0]!.args[15]!), true, "the armed helper is told to give up");
      assert.ok(resumed > 0);
    } finally { h.backend.dispose(); }
  });

  it("a chosen wait survives a host that refuses once, and installs when it agrees", async () => {
    let running = 1;
    const listeners = new Set<() => void>();
    const results: HostStopResult[] = [{ kind: "refused", reason: "the host did not accept the stop." }, { kind: "stopped" }];
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true, hasLiveWindow: () => true, awayRecheckMs: 10,
      runningWork: { count: () => running, refresh: async () => running, subscribe: (l) => { listeners.add(l); return () => listeners.delete(l); } },
      hostHandoff: handoff({ stop: async () => results.shift() ?? assert.fail("asked too often") }),
    });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      await h.backend.updates.install();
      await h.backend.updates.install({ mode: "when-work-finishes" });
      running = 0;
      for (const listener of [...listeners]) listener();
      await until(() => h.quitCalls() === 1, "the second look to install");
      assert.equal(h.backend.updates.getState().errorContext, null);
      assert.equal(results.length, 0);
    } finally { h.backend.dispose(); }
  });

  it("a chosen wait the host keeps refusing ends with the reason", async () => {
    let asked = 0;
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true, hasLiveWindow: () => true, awayRecheckMs: 5,
      hostHandoff: handoff({ stop: async () => { asked += 1; return { kind: "refused", reason: "the host did not accept the stop." }; } }),
    });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      await h.backend.updates.install({ mode: "when-work-finishes" });
      await until(() => h.backend.updates.getState().errorContext === "install", "the refusal to be shown");
      assert.match(h.backend.updates.getState().message ?? "", /did not accept the stop/);
      assert.equal(asked, 5);
      assert.equal(h.quitCalls(), 0);
    } finally { h.backend.dispose(); }
  });

  it("an installer that does not open brings the stopped host back", async () => {
    const events: string[] = [];
    const h = await macHarness(undefined, "linux", {
      openVerifiedArtifact: async () => { events.push("open"); return "no handler"; },
      hostHandoff: handoff({
        stop: async () => { events.push("stop"); return { kind: "stopped" }; },
        resume: async () => { events.push("resume"); },
      }),
    }, "goat2-1.2.0-arm64.deb");
    try {
      await h.backend.adapter.checkForUpdates();
      await h.backend.adapter.downloadUpdate();
      await assert.rejects(async () => { await h.backend.adapter.quitAndInstall(); }, /no handler/);
      assert.equal(h.quitCalls(), 0);
      assert.deepEqual(events.slice(0, 3), ["stop", "open", "resume"]);
    } finally { h.backend.dispose(); }
  });

  it("cancels the armed helper and asks when new work wins the host idle-stop race", async () => {
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true, hasLiveWindow: () => true,
      hostHandoff: handoff({ stop: async () => ({ kind: "busy", busyThreads: 1 }) }),
    });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      const result = await h.backend.updates.install();
      assert.equal(result.completed, false);
      assert.equal(result.state.status, "restarting_confirm_active");
      assert.equal(result.state.restart?.activeWorkCount, 1);
      assert.equal(h.quitCalls(), 0);
      assert.equal(h.inPlace.spawns.length, 1);
      assert.equal(await exists(h.inPlace.spawns[0]!.args[15]!), true);
    } finally { h.backend.dispose(); }
  });

  it("Restart host now asks the host and is refused while an update restarts", async () => {
    const ipcMain = new FakeIpcMain();
    const forces: boolean[] = [];
    let release!: () => void;
    const held = new Promise<void>((resolve) => { release = resolve; });
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true, ipcMain,
      hostHandoff: handoff({ stop: async () => { await held; return { kind: "stopped" }; } }),
      hostCore: {
        stale: () => ({ running: "goat2-v0.9.0", shipped: "goat2-v1.0.0", replaceQueued: true }),
        restart: async (force) => { forces.push(force); return force ? { kind: "replaced", previousPid: 1 } : { kind: "busy", busyThreads: 2, record: {} as never }; },
      },
    });
    try {
      assert.equal(h.backend.updates.getState().hostCore?.runningVersion, "v0.9.0");
      const restart = (payload?: unknown) => ipcMain.invoke("goat2:update-restart-host", { sender: {}, senderFrame: {} }, payload);
      assert.deepEqual(await restart(), { kind: "busy", busyThreads: 2 });
      assert.deepEqual(await restart({ force: "yes" }), { kind: "busy", busyThreads: 2 });
      assert.deepEqual(await restart({ force: true }), { kind: "replaced" });
      assert.deepEqual(forces, [false, false, true]);
      h.backend.configure();
      await h.backend.updates.check();
      const install = h.backend.updates.install();
      await until(() => h.backend.updates.getState().status === "restarting_swapping", "the swap to start");
      assert.equal((await restart({ force: true }) as { kind: string }).kind, "refused");
      assert.equal(forces.length, 3);
      release();
      await install;
    } finally { h.backend.dispose(); }
  });

  it("keeps the app open if a newly opened window has a volatile draft during handoff", async () => {
    let checks = 0;
    let cancelled = false;
    const h = await macHarness(undefined, "darwin", {
      autoDownload: true,
      rendererRestart: {
        prepare: async () => ++checks === 1,
        cancel: async () => { cancelled = true; },
      },
      hostHandoff: handoff({ stop: async () => assert.fail("unconfirmed window must keep its host") }),
    });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      const result = await h.backend.updates.install();
      assert.equal(result.completed, false);
      assert.match(result.state.message ?? "", /draft or attachment/);
      assert.equal(cancelled, true);
      assert.equal(h.quitCalls(), 0);
      assert.equal(await exists(h.inPlace.spawns[0]!.args[15]!), true);
      assert.equal(h.backend.isQuittingForUpdate(), false);
    } finally { h.backend.dispose(); }
  });

  it("install on ordinary quit leaves the desktop closed", async () => {
    const h = await macHarness(undefined, "darwin", { autoDownload: true });
    try {
      h.backend.configure();
      await h.backend.updates.check();
      assert.equal(await h.backend.installOnQuit(), true);
      assert.equal(h.inPlace.spawns[0]?.args[14], "none");
      assert.equal(h.quitCalls(), 0);
    } finally { h.backend.dispose(); }
  });
});

describe("one update install at a time", () => {
  it("a second install after the handoff joins it: one staging, one helper, and the app is asked to quit again", async () => {
    const h = await macHarness();
    try {
      await h.backend.adapter.checkForUpdates();
      await h.backend.adapter.downloadUpdate();
      assert.equal(await h.backend.adapter.quitAndInstall(), undefined);
      assert.equal(attaches(h.inPlace), 1);
      assert.equal(h.inPlace.spawns.length, 1);
      assert.equal(h.quitCalls(), 1);
      // The app is still quitting (host stop, browser tabs) when the idle timer, a person or install-on-quit asks
      // again: nothing is staged a second time and no second helper starts.
      assert.equal(await h.backend.adapter.quitAndInstall(), undefined);
      assert.equal(await h.backend.installOnQuit(), true);
      assert.equal(attaches(h.inPlace), 1, "staged once");
      assert.equal(h.inPlace.spawns.length, 1, "one helper");
      assert.equal(h.quitCalls(), 2, "the joined request asks the app to quit again; install-on-quit does not");
    } finally {
      h.backend.dispose();
    }
  });

  it("quitting waits for a staging in flight instead of exiting with its disk image attached", async () => {
    let release: () => void = () => undefined;
    const dittoGate = new Promise<void>((resolveGate) => {
      release = resolveGate;
    });
    const h = await macHarness(() => ({ dittoGate }));
    try {
      await h.backend.adapter.checkForUpdates();
      await h.backend.adapter.downloadUpdate();
      const person = h.backend.adapter.quitAndInstall();
      // ditto holds on the gate: the staging cannot finish until the test releases it.
      await until(() => h.inPlace.calls.some((c) => c.file === "ditto"), "the staging to copy the app out of the image");
      // The person quits while the update is being copied out of its disk image.
      let quitSettled = false;
      const onQuit = h.backend.installOnQuit().then((value) => {
        quitSettled = true;
        return value;
      });
      await settleEventLoop();
      assert.equal(quitSettled, false, "the quit waits for the staging");
      assert.equal(h.inPlace.attached.length, 1, "the update image is still attached");
      release();
      assert.equal(await person, undefined);
      assert.equal(await onQuit, true, "the quit finishes the install that was in flight");
      assert.equal(h.inPlace.attached.length, 0, "the image was detached before the app could exit");
      assert.equal(attaches(h.inPlace), 1);
      assert.equal(h.inPlace.spawns.length, 1);
      assert.equal(h.quitCalls(), 0, "the app was already quitting");
    } finally {
      release();
      h.backend.dispose();
    }
  });
});

describe("update cache", () => {
  it("a finished download leaves only its own artifact in the cache", async () => {
    const h = await macHarness();
    const old = new Date(Date.now() - 60_000);
    await writeFile(join(h.cacheDir, "goat2-1.1.0-arm64.dmg"), "older release");
    await writeFile(join(h.cacheDir, ".goat2-1.1.0-arm64.dmg.0123456789abcdef.part"), "half");
    await writeFile(join(h.cacheDir, ".goat2-1.1.0-arm64.dmg.0123456789abcdef.part.meta.json"), "{}");
    for (const name of await readdir(h.cacheDir)) await utimes(join(h.cacheDir, name), old, old);
    await mkdir(join(h.cacheDir, "folder-left-alone"));
    await writeFile(join(h.cacheDir, ".metadata_never_index"), "");
    try {
      await h.backend.adapter.checkForUpdates();
      await h.backend.adapter.downloadUpdate();
      assert.deepEqual((await readdir(h.cacheDir)).sort(), [".metadata_never_index", "folder-left-alone", "goat2-1.2.0-arm64.dmg"]);
    } finally {
      h.backend.dispose();
    }
  });
});

describe("startup sweep of update leftovers", () => {
  it("never detaches an image inside a staging folder being filled, whatever form of its path hdiutil reports", async () => {
    // Unresolved on purpose: on macOS tmpdir() is /var/..., and hdiutil reports the /private/var/... real path.
    const dir = await mkdtemp(join(tmpdir(), "goat2-updater-claim-"));
    tempDirs.push(dir);
    const updatesDir = join(dir, "updates");
    const staging = join(updatesDir, "staging-filling");
    await mkdir(join(staging, "mnt"), { recursive: true });
    const release = await claimStagingDir(staging);
    const inPlace = makeFakeInPlaceDeps({
      attached: [{ imagePath: join(await realpath(updatesDir), "cache", "u.dmg"), mountPoint: join(await realpath(staging), "mnt") }],
    });
    try {
      const report = await sweepUpdateLeftovers({ platform: "darwin", updatesDir, cacheDir: join(updatesDir, "cache"), deps: inPlace });
      assert.deepEqual(report, { ejected: [], stuck: [], removedStaging: [] });
      assert.equal(inPlace.attached.length, 1);
      assert.equal(await exists(staging), true);
    } finally {
      release();
    }
  });

  it("macOS: ejects cache images (also from /Volumes), leaves a person's own image, removes orphaned staging and old downloads", async () => {
    let paths = { dir: "", updatesDir: "", cacheDir: "" };
    const h = await macHarness((p) => {
      paths = p;
      return {
        attached: [
          // Opened through Finder by builds before the in-place updater: browsable in /Volumes, never ejected.
          { imagePath: join(p.cacheDir, "GOAT-2-nightly-0.1.0-nightly.20261206.3-darwin-arm64.dmg"), mountPoint: join(p.dir, "Volumes", "GOAT 2 (Nightly)") },
          { imagePath: join(p.cacheDir, "GOAT-2-nightly-0.1.0-nightly.20261206.3-darwin-arm64.dmg"), mountPoint: join(p.dir, "Volumes", "GOAT 2 (Nightly) 1") },
          // A person's own disk image.
          { imagePath: join(p.dir, "Downloads", "Mine.dmg"), mountPoint: join(p.dir, "Volumes", "Mine") },
          // A staging attempt the app exited in the middle of, minutes ago.
          { imagePath: join(p.cacheDir, "GOAT-2-nightly-0.1.0-nightly.20261207.3-darwin-arm64.dmg"), mountPoint: join(p.updatesDir, "staging-fkDPc8", "mnt") },
        ],
      };
    });
    const orphan = join(paths.updatesDir, "staging-fkDPc8");
    await mkdir(join(orphan, "mnt"), { recursive: true });
    await mkdir(join(orphan, "x", "GOAT 2 (Nightly).app", "Contents"), { recursive: true });
    for (const name of ["GOAT 2 (Nightly)", "GOAT 2 (Nightly) 1", "Mine"]) await mkdir(join(paths.dir, "Volumes", name), { recursive: true });
    await writeFile(join(paths.dir, "Volumes", "Mine", "keep.txt"), "mine");
    const stale = new Date(Date.now() - 3 * 24 * 60 * 60 * 1000);
    await writeFile(join(h.cacheDir, "GOAT-2-nightly-0.1.0-nightly.20261207.5-darwin-arm64.dmg"), "installed already");
    await writeFile(join(h.cacheDir, ".GOAT-2-old.dmg.aaaaaaaaaaaaaaaa.part"), "stale half");
    await writeFile(join(h.cacheDir, ".GOAT-2-old.dmg.aaaaaaaaaaaaaaaa.part.meta.json"), "{}");
    for (const name of await readdir(h.cacheDir)) await utimes(join(h.cacheDir, name), stale, stale);
    await writeFile(join(h.cacheDir, ".GOAT-2-new.dmg.bbbbbbbbbbbbbbbb.part"), "resumable half");
    await writeFile(join(h.cacheDir, ".GOAT-2-new.dmg.bbbbbbbbbbbbbbbb.part.meta.json"), "{}");
    try {
      h.backend.configure();
      const report = await h.backend.sweepLeftovers();
      assert.deepEqual(h.inPlace.attached.map((image) => image.imagePath), [join(paths.dir, "Downloads", "Mine.dmg")]);
      assert.equal(report.ejected.length, 3);
      assert.deepEqual(report.stuck, []);
      assert.equal(await exists(join(paths.dir, "Volumes", "Mine", "keep.txt")), true);
      assert.equal(await exists(orphan), false, "the orphaned staging folder is gone");
      assert.deepEqual((await readdir(h.cacheDir)).sort(), [".GOAT-2-new.dmg.bbbbbbbbbbbbbbbb.part", ".GOAT-2-new.dmg.bbbbbbbbbbbbbbbb.part.meta.json"]);
    } finally {
      h.backend.dispose();
    }
  });

  it("macOS: an image that will not eject stays reported, and its staging folder stays", async () => {
    let orphan = "";
    const h = await macHarness((p) => {
      orphan = join(p.updatesDir, "staging-busy");
      return { attached: [{ imagePath: join(p.cacheDir, "busy.dmg"), mountPoint: join(orphan, "mnt"), stuck: true }] };
    });
    await mkdir(join(orphan, "mnt"), { recursive: true });
    await writeFile(join(orphan, "mnt", "on-the-volume"), "x");
    try {
      const report = await h.backend.sweepLeftovers();
      assert.deepEqual(report.ejected, []);
      assert.deepEqual(report.stuck, [join(h.cacheDir, "busy.dmg")]);
      assert.equal(await exists(join(orphan, "mnt", "on-the-volume")), true);
    } finally {
      h.backend.dispose();
    }
  });

  it("Linux: removes orphaned staging without running hdiutil", async () => {
    const h = await macHarness(() => ({}), "linux");
    const orphan = join(h.updatesDir, "staging-linux");
    await mkdir(join(orphan, "x"), { recursive: true });
    try {
      const report = await h.backend.sweepLeftovers();
      assert.deepEqual(report.removedStaging, ["staging-linux"]);
      assert.equal(h.inPlace.calls.length, 0);
    } finally {
      h.backend.dispose();
    }
  });
});

describe("the quit of an unattended update has an end (#7237)", () => {
  const recorded = () => {
    const calls: string[] = [];
    return { calls, quitLimit: { arm: (version: string) => { calls.push("arm " + version); }, disarm: () => { calls.push("disarm"); } } };
  };
  const ready = async (quitLimit: NonNullable<CreateDesktopUpdaterBackendOptions["quitLimit"]>) => {
    const h = await macHarness(undefined, "darwin", { quitLimit, hostHandoff: handoff() });
    h.backend.updates.configure();
    await h.backend.updates.check();
    await h.backend.updates.download();
    return h;
  };

  it("arms the limit for an automatic install and disarms when the quit is taken back", async () => {
    const { calls, quitLimit } = recorded();
    const h = await ready(quitLimit);
    h.backend.updates.setInstallPolicy("restart-when-idle");
    calls.length = 0;
    await h.backend.adapter.quitAndInstall({ automatic: true });
    assert.equal(h.quitCalls(), 1);
    assert.deepEqual(calls, ["arm 1.2.0"]);
    await h.backend.cancelHandOff();
    assert.deepEqual(calls, ["arm 1.2.0", "disarm"]);
  });

  it("stops the work inside the update window, and neither once the window closed nor once updates are paused", async () => {
    const stops: unknown[][] = [];
    let open: string | null = "2026-12-24";
    const stopping = handoff();
    const h = await macHarness(undefined, "darwin", {
      updateWindowDate: () => open,
      runningWork: { count: () => 2, subscribe: () => () => undefined },
      hostHandoff: { ...stopping, stop: async (...args) => { stops.push(args); return { kind: "stopped" }; } },
    });
    h.backend.updates.configure();
    await h.backend.updates.check();
    await h.backend.updates.download();
    h.backend.updates.setInstallPolicy("paused");
    assert.equal(await h.backend.adapter.quitAndInstall({ automatic: true, force: true }), "deferred");
    h.backend.updates.setInstallPolicy("install-on-quit");
    open = null;
    assert.equal(await h.backend.adapter.quitAndInstall({ automatic: true, force: true }), "deferred");
    assert.deepEqual(stops, []);
    assert.equal(h.quitCalls(), 0);
    open = "2026-12-24";
    await h.backend.adapter.quitAndInstall({ automatic: true, force: true });
    assert.deepEqual(stops, [["1.2.0", true, true]]);
    assert.equal(h.quitCalls(), 1);
  });

  it("arms the limit for an install the person left to run when work finishes", async () => {
    const { calls, quitLimit } = recorded();
    const h = await ready(quitLimit);
    calls.length = 0;
    await h.backend.adapter.quitAndInstall({ waited: true });
    assert.equal(h.quitCalls(), 1);
    assert.deepEqual(calls, ["arm 1.2.0"]);
  });

  it("leaves an update the person started alone", async () => {
    const { calls, quitLimit } = recorded();
    const h = await ready(quitLimit);
    calls.length = 0;
    await h.backend.adapter.quitAndInstall({});
    assert.equal(h.quitCalls(), 1);
    assert.deepEqual(calls, []);
  });
});
