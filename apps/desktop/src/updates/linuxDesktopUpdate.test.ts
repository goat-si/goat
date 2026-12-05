import assert from "node:assert/strict";
import { generateKeyPairSync, sign } from "node:crypto";
import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { createDesktopUpdaterBackend } from "./desktopUpdateBackend.ts";
import { linuxPackageHelper } from "./linuxPackageInstall.ts";
import { FakeIpcMain, makeIdleWork, makeSignedFixture, makeTempDir } from "../test-fixtures/desktopUpdateBackend.test.fixtures.ts";
import type { DesktopUpdateState } from "./updateMachine.ts";
import type { UpdaterIpcEvent } from "./DesktopUpdaterIpc.ts";

const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };

it("selects only the matching installed Debian helper", () => {
  assert.equal(linuxPackageHelper("/opt/goat2-desktop/goat2-desktop", "si.goat.goat2"), "/opt/goat2-desktop/install-update");
  assert.equal(linuxPackageHelper("/opt/goat2-desktop-nightly/goat2-desktop-nightly", "si.goat.goat2.nightly"), "/opt/goat2-desktop-nightly/install-update");
  assert.equal(linuxPackageHelper("/tmp/goat2-desktop", "si.goat.goat2"), null);
  assert.equal(linuxPackageHelper("/opt/goat2-desktop/goat2-desktop", "si.goat.goat2.nightly"), null);
});

  for (const extension of ["tar.gz", "deb"]) it(`rejects a signed Linux ${extension} through the normal install entry`, async () => {
    const dir = await makeTempDir();
    const execPath = join(dir, "goat2-desktop");
    await writeFile(execPath, "binary");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const fixture = makeSignedFixture(Buffer.from("signed archive"), {
      fileName: `goat2-1.2.0-linux-x64.${extension}`, signWith: privateKey,
    });
    const ipcMain = new FakeIpcMain();
    let opened = false;
    let quit = false;
    const backend = createDesktopUpdaterBackend({
      appVersion: "1.0.0", isPackaged: false, isDevChannel: false,
      userDataDir: join(dir, "user"), execPath, platform: "linux", arch: "x64",
      env: { GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop", GOAT2_RELEASE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "pem" }).toString() },
      fetch: fixture.fetch, runningWork: makeIdleWork(), ipcMain,
      isTrustedInvoke: (event) => event === trustedEvent, getBroadcastTargets: () => [],
      askInstall: async () => "now", openVerifiedArtifact: async () => { opened = true; return ""; },
      quitApp: () => { quit = true; }, autoDownload: false,
    });
    backend.configure();
    try {
      await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
      const download = await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent) as { completed: boolean };
      assert.equal(download.completed, true);
      const install = await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent) as { completed: boolean; state: DesktopUpdateState };
      assert.equal(install.completed, false);
      assert.equal(install.state.errorContext, "install");
      assert.match(install.state.message ?? "", /github\.com\/goat-si\/goat2-releases\/releases/);
      assert.match(install.state.message ?? "", /tarball/);
      assert.equal(opened, false);
      assert.equal(quit, false);
    } finally { backend.dispose(); }
  });

  for (const outcome of ["success", "failure", "cancel", "quit-success", "quit-cancel"]) it(`handles Debian helper ${outcome} through install IPC`, async () => {
    const dir = await makeTempDir();
    const execPath = join(dir, "goat2-desktop");
    await writeFile(execPath, "binary");
    const { publicKey, privateKey } = generateKeyPairSync("ed25519");
    const payload = Buffer.from("signed Debian package");
    const fixture = makeSignedFixture(payload, { fileName: "goat2.deb", signWith: privateKey });
    const ipcMain = new FakeIpcMain();
    let calls = 0, quits = 0, restarts = 0;
    const backend = createDesktopUpdaterBackend({
      appVersion: "1.0.0", isPackaged: false, isDevChannel: false,
      userDataDir: join(dir, "user"), execPath, platform: "linux", arch: "x64",
      env: { GOAT2_UPDATE_FEED_URL: "https://updates.example.com/desktop", GOAT2_RELEASE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "pem" }).toString() },
      fetch: fixture.fetch, runningWork: makeIdleWork(), ipcMain,
      isTrustedInvoke: (event) => event === trustedEvent, getBroadcastTargets: () => [], askInstall: async () => "now",
      resolveLinuxPackageHelper: () => "/opt/goat2-desktop/install-update",
      installLinuxPackage: async (helper, file, signature) => {
        calls++;
        assert.equal(helper, "/opt/goat2-desktop/install-update");
        assert.equal(file, join(dir, "user", "updates", "cache", "goat2.deb"));
        assert.deepEqual(signature, sign(null, payload, privateKey));
        if (outcome === "failure" || outcome.includes("cancel")) throw new Error(outcome);
      },
      openVerifiedArtifact: async () => { throw new Error("unexpected association"); },
      quitApp: () => { quits++; }, relaunchApp: () => { restarts++; }, autoDownload: false,
    });
    backend.configure();
    try {
      await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
      const download = await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent) as { completed: boolean };
      assert.equal(download.completed, true);
      const quitting = outcome.startsWith("quit-");
      if (quitting) await ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY, trustedEvent, "install-on-quit");
      const completed = quitting ? await backend.installOnQuit() : (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent) as { completed: boolean }).completed;
      assert.equal(completed, outcome === "success" || outcome === "quit-success");
      assert.equal(calls, 1);
      assert.equal(quits, outcome === "success" ? 1 : 0);
      assert.equal(restarts, outcome === "success" ? 1 : 0);
      assert.equal(backend.isQuittingForUpdate(), outcome === "success" || outcome === "quit-success");
    } finally { backend.dispose(); }
  });

