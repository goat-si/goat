import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import { mkdir, mkdtemp, readdir, realpath, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { makeFakeInPlaceDeps, type FakeInPlaceOptions } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture } from "../test-fixtures/updaterBackendTestkit.ts";
import { createDesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import type { UpdaterIpcEvent } from "./DesktopUpdaterIpc.ts";
import { writeHandoffRecord } from "./updateCache.ts";

const tempDirs: string[] = [];
afterEach(async () => {
  while (tempDirs.length > 0) await rm(tempDirs.pop() as string, { recursive: true, force: true });
});

const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };

/** A Windows backend with a signed setup.exe on the feed; records quits, OS opens and the helper count at quit. */
async function windowsBackend(fakeOptions: FakeInPlaceOptions = {}, sameDir?: string) {
  // The install-folder check resolves the running folder on the real disk but cannot resolve the backslash-joined
  // default folder on a POSIX host; macOS's tmpdir sits behind the /var -> /private/var link, so use the real path.
  const dir = sameDir ?? (await realpath(await mkdtemp(join(tmpdir(), "goat2-updater-backend-win-"))));
  if (sameDir === undefined) tempDirs.push(dir);
  const userDataDir = join(dir, "userData");
  const localAppData = join(dir, "Local");
  const execPath = join(localAppData, "Programs", "GOAT 2", "GOAT 2.exe");
  await mkdir(join(localAppData, "Programs", "GOAT 2"), { recursive: true });
  await writeFile(execPath, "win-binary-1.0.0");
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const fixture = makeSignedFixture(Buffer.from("signed-windows-installer"), {
    version: "1.2.0",
    fileName: "goat2-1.2.0-x64.exe",
    signWith: privateKey,
  });
  const ipcMain = new FakeIpcMain();
  const inPlace = makeFakeInPlaceDeps(fakeOptions);
  const record = { opened: [] as string[], helpersAtQuit: [] as number[] };
  const backend = createDesktopUpdaterBackend({
    inPlaceUpdateDeps: inPlace,
    appVersion: "1.0.0",
    isPackaged: false,
    isDevChannel: false,
    userDataDir,
    execPath,
    platform: "win32",
    arch: "x64",
    env: {
      GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop",
      LOCALAPPDATA: localAppData,
      GOAT2_RELEASE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "pem" }).toString(),
    },
    fetch: fixture.fetch,
    runningWork: makeIdleWork(),
    ipcMain,
    isTrustedInvoke: (event) => event === trustedEvent,
    getBroadcastTargets: () => [],
    askInstall: async () => "now",
    openVerifiedArtifact: async (filePath) => {
      record.opened.push(filePath);
      return "";
    },
    // The helper must already run (it wrote its ready marker) when the app quits.
    quitApp: () => record.helpersAtQuit.push(inPlace.spawns.length),
    hostProcessId: () => 5150,
    processId: 5100,
    autoDownload: false,
  });
  backend.configure();
  const install = async () => {
    await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
    await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent);
    return (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent)) as { completed: boolean };
  };
  return { dir, backend, inPlace, record, install, setupPath: join(userDataDir, "updates", "cache", "goat2-1.2.0-x64.exe") };
}

describe("createDesktopUpdaterBackend on Windows", () => {
  it("installs through the detached helper and quits only after it started", async () => {
    const w = await windowsBackend();
    try {
      assert.equal((await w.install()).completed, true);
      assert.deepEqual(w.record.opened, [], "the setup UI is never opened");
      assert.deepEqual(w.record.helpersAtQuit, [1]);
      const args = w.inPlace.spawns[0]!.args;
      assert.equal(args[args.indexOf("-SetupPath") + 1], w.setupPath);
      assert.equal(args[args.indexOf("-WaitPids") + 1], "5100,5150");
      assert.equal(args[args.indexOf("-ExeName") + 1], "GOAT 2.exe");
      assert.equal(w.backend.isQuittingForUpdate(), true);
    } finally {
      w.backend.dispose();
    }
  });

  it("does not quit when the helper cannot start", async () => {
    const w = await windowsBackend({ spawnFails: true });
    try {
      assert.equal((await w.install()).completed, false);
      assert.deepEqual(w.record.helpersAtQuit, []);
      assert.deepEqual(w.record.opened, []);
      assert.equal(w.backend.isQuittingForUpdate(), false);
    } finally {
      w.backend.dispose();
    }
  });

  it("a GOAT started while the helper still waits keeps the setup.exe the helper will run", async () => {
    // The helper waits for the old app, its host and anything else running from the install folder; a person can
    // start GOAT again meanwhile. That new process never saw the handoff.
    const w = await windowsBackend({ windowsHelperPid: process.pid });
    try {
      assert.equal((await w.install()).completed, true);
    } finally {
      w.backend.dispose();
    }
    const next = await windowsBackend({}, w.dir);
    try {
      const swept = await next.backend.sweepLeftovers();
      assert.deepEqual(swept.prunedCache, []);
      assert.equal((await stat(w.setupPath)).isFile(), true, "the waiting helper still finds its setup.exe");
    } finally {
      next.backend.dispose();
    }
  });

  it("once the helper has ended, the next start prunes its setup.exe and forgets the handoff", async () => {
    const ended = spawnSync(process.execPath, ["-e", ""]).pid;
    const w = await windowsBackend({ windowsHelperPid: ended });
    try {
      assert.equal((await w.install()).completed, true);
    } finally {
      w.backend.dispose();
    }
    const next = await windowsBackend({}, w.dir);
    try {
      const swept = await next.backend.sweepLeftovers();
      assert.deepEqual(swept.prunedCache, ["goat2-1.2.0-x64.exe"]);
      assert.equal((await readdir(join(w.dir, "userData", "updates"))).includes("handed-off-update.json"), false);
    } finally {
      next.backend.dispose();
    }
  });

  it("overlapping handoffs: every setup.exe a live helper still waits to run stays", async () => {
    // A helper waits for a host; a GOAT started meanwhile hands a newer setup.exe to a second helper (which waits on
    // the first one's lock); a third start must still keep both files.
    const w = await windowsBackend();
    // configure() started this scaffold's own leftover sweep and dispose() does not stop it: let it finish before
    // seeding the cache, or it can list a setup.exe written below before its handoff record exists and prune it.
    await w.backend.sweepLeftovers();
    w.backend.dispose();
    const updatesDir = join(w.dir, "userData", "updates");
    const cache = join(updatesDir, "cache");
    await mkdir(cache, { recursive: true });
    const first = join(cache, "goat2-1.2.0-x64.exe");
    const second = join(cache, "goat2-1.3.0-x64.exe");
    const ended = spawnSync(process.execPath, ["-e", ""]).pid;
    const finished = join(cache, "goat2-1.1.0-x64.exe");
    for (const file of [first, second, finished]) await writeFile(file, "setup");
    await writeHandoffRecord(updatesDir, { file: finished, helperPid: ended, at: Date.now() });
    await writeHandoffRecord(updatesDir, { file: first, helperPid: process.pid, at: Date.now() });
    await writeHandoffRecord(updatesDir, { file: second, helperPid: process.pid, at: Date.now() });
    const next = await windowsBackend({}, w.dir);
    try {
      const swept = await next.backend.sweepLeftovers();
      assert.deepEqual(swept.prunedCache, ["goat2-1.1.0-x64.exe"], "only the finished helper's setup.exe goes");
      assert.deepEqual((await readdir(cache)).sort(), ["goat2-1.2.0-x64.exe", "goat2-1.3.0-x64.exe"]);
    } finally {
      next.backend.dispose();
    }
  });
});

