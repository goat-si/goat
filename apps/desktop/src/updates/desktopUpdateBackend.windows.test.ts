import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { makeFakeInPlaceDeps, type FakeInPlaceOptions } from "../test-fixtures/fakeInPlaceUpdateDeps.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture } from "../test-fixtures/updaterBackendTestkit.ts";
import { createDesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import type { UpdaterIpcEvent } from "./DesktopUpdaterIpc.ts";

const tempDirs: string[] = [];
afterEach(async () => {
  while (tempDirs.length > 0) await rm(tempDirs.pop() as string, { recursive: true, force: true });
});

const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };

/** A Windows backend with a signed setup.exe on the feed; records quits, OS opens and the helper count at quit. */
async function windowsBackend(fakeOptions: FakeInPlaceOptions = {}) {
  const dir = await mkdtemp(join(tmpdir(), "goat2-updater-backend-win-"));
  tempDirs.push(dir);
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
  return { backend, inPlace, record, install, setupPath: join(userDataDir, "updates", "cache", "goat2-1.2.0-x64.exe") };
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
});

