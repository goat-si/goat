import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdir, mkdtemp, readdir, realpath, rm, stat, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { createDesktopUpdaterBackend, type DesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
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
    fileName: "goat2-1.2.0-arm64.dmg",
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
  });
  return { dir, updatesDir, cacheDir, backend, inPlace, quitCalls: () => quitCalls };
}

const attaches = (inPlace: FakeInPlaceDeps) => inPlace.calls.filter((c) => c.file === "hdiutil" && c.args[0] === "attach").length;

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
      assert.deepEqual(report, { ejected: [], stuck: [], removedStaging: [], recoveredSwaps: [] });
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
